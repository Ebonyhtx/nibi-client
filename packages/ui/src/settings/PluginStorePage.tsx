import { withPluginTelemetry } from "@nibi/services";
import { usePlatform } from "@/hooks/usePlatform.js";
import { reportAppTelemetryEvent } from "@/lib/appTelemetry.js";
/* eslint-disable max-lines -- 插件商店容器统一编排列表/详情、市场源对话框、卸载确认、试用跳转与技能刷新收尾，集中维护保证交互一致。 */
import { PluginAddMenu } from "@/conversation-workspace-target/PluginAddMenu.js";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { useStore } from "zustand";
import { useOptionalTabStore } from "@/store/TabStoreProvider.js";
import { isWorkspaceTab } from "@/store/tabStore.js";
import { marketingNavigation, finishMarketingNavigation } from "@/lib/marketingNavigation.js";
import { ArrowLeft, RefreshCw, Store } from "lucide-react";
import { ControlHintTooltip } from "@/ControlHintTooltip.js";
import { Button } from "@/components/ui/button.js";
import { toast, type ToastOptions } from "@/components/ui/toast.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { useServices } from "@/hooks/useServices.js";
import { usePluginStoreOrder } from "@/hooks/usePluginStoreOrder.js";
import { useScopedPluginManagementStore } from "@/store/pluginManagementStore.js";
import { useMarketPluginUi } from "@/plugin-ui/index.js";
import { PluginsSection } from "@/settings/PluginsSection.js";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog.js";
import { resolvePluginUiSurfaceTitle } from "@/plugin-ui/index.js";
import type { CreateTaskRequest } from "@/app-shell/types.js";
import { invalidateDeferredDraftSessionForSkillChange } from "@/lib/nibiDraftSkillInvalidation.js";
import { refreshSharedSkillStoreForWorkspace } from "@/lib/skillStoreRefresh.js";
import {
  PluginDetailRow,
  PluginHookDetails,
  PluginPermissionSummary,
  PluginWarningList,
} from "@/settings/InstalledPluginManagement.js";
import { AddMarketplaceSourceDialog } from "@/settings/AddMarketplaceSourceDialog.js";
import { PluginStoreListView, type PluginStoreSegment } from "@/settings/PluginStoreListView.js";
import {
  PluginStoreAdvancedSection,
  PluginStoreDetailView,
} from "@/settings/PluginStoreDetailView.js";
import { PluginStoreSourcesDialog } from "@/settings/PluginStoreSourcesDialog.js";
import type { PluginStoreActions } from "@/settings/PluginStoreCard.js";
import {
  buildStoreItems,
  canUpdatePluginItem,
  isPluginUpdatePending,
  resolveItemDisplayName,
  resolvePluginDisplayName,
  resolvePluginEnableScope,
  resolvePluginOriginLabelId,
  type StorePluginItem,
} from "@/settings/pluginStoreListing.js";
import {
  NIBI_OFFICIAL_PLUGIN_MARKETPLACE_ID,
} from "@nibi/shared";
import type { NibiPluginScope } from "@nibi/shared";
import {
  PluginConsentDialog,
  PluginUninstallConfirmDialog,
} from "@/settings/PluginUninstallConfirmDialog.js";
import { usePluginUninstall } from "@/settings/usePluginUninstall.js";
import { NibiMembershipDialog } from "@/settings/NibiMembershipDialog.js";
import { resolvePluginErrorMessage } from "@/settings/pluginErrorMessage.js";
import {
  PluginAuditList,
  PluginAuditSectionHeader,
  usePluginAudit,
} from "@/settings/PluginAuditList.js";
import { useNibiMembership } from "@/settings/useNibiMembership.js";
import { claimMarketplaceAutoRefresh } from "@/settings/officialMarketplaceAutoRefresh.js";
import { consumePluginStoreOpenTarget } from "@/lib/pluginStoreNavigation.js";
import { SettingsBreadcrumbReporter } from "@/settings/SettingsHeaderBreadcrumb.js";
import {
  buildPluginStoreTryMention,
  buildPluginStoreTryPrompt,
} from "@/settings/pluginStoreTryPrompt.js";
import { runPluginTryPromptFlow } from "@/settings/pluginTryPromptFlow.js";
import { logger } from "@/logger.js";

interface PluginStorePageProps {
  isDesktop?: boolean;
  isMacDesktop?: boolean;
  isWindowsDesktop?: boolean;
  isWebRemoteControl?: boolean;
  workspacePath?: string | null;
  workspaceIdentity?: string;
  onCreateTask?: (request?: CreateTaskRequest) => void;
  sessionId?: string | null;
  remoteSessionId?: string | null;
  embedded?: boolean;
  onBack?: () => void;
}

type PluginStoreView = "store" | "detail" | "manage";

export function PluginStorePage({
  isDesktop = false,
  isMacDesktop = false,
  isWindowsDesktop = false,
  isWebRemoteControl = false,
  workspacePath,
  workspaceIdentity,
  onCreateTask,
  sessionId,
  remoteSessionId,
  embedded = false,
  onBack,
}: PluginStorePageProps) {
  const platform = usePlatform();
  const { intl, locale } = useNibiIntl();
  const { order: storeOrder, refresh: refreshStoreOrder } = usePluginStoreOrder();
  const { pluginManagementService, skillsService } = useServices();
  // 主导航市场（!embedded）固定 User 层配置视图，避免工作区覆盖让全局开关回弹；
  // 会话右侧市场（embedded）绑定当前会话工作区，必须读生效视图，否则项目暂停的 UI
  // 插件仍会显示「打开」并在 listSurfaces 时静默不可用（与 useRecommendedUiPlugins 一致）。
  const marketConfigScope: NibiPluginScope | undefined = embedded ? undefined : "user";
  const usePluginManagementStore = useScopedPluginManagementStore(pluginManagementService, {
    workspacePath,
    workspaceIdentity,
    configScope: marketConfigScope,
  });
  const pluginUi = useMarketPluginUi({
    workspacePath,
    workspaceIdentity,
    sessionId,
    remoteSessionId,
  });
  const [managementScope, setManagementScope] = useState("user");
  const plugins = usePluginManagementStore((state) => state.plugins);
  const pluginDiagnostics = usePluginManagementStore((state) => state.diagnostics);
  const marketplaces = usePluginManagementStore((state) => state.marketplaces);
  const marketplaceAvailabilityKnown = usePluginManagementStore(
    (state) => state.marketplaceAvailabilityKnown,
  );
  const availablePlugins = usePluginManagementStore((state) => state.availablePlugins);
  const installedPlugins = usePluginManagementStore((state) => state.installedPlugins);
  const restorableBuiltins = usePluginManagementStore((state) => state.restorableBuiltins);
  const loading = usePluginManagementStore((state) => state.loading);
  const loadedWorkspacePath = usePluginManagementStore((state) => state.workspacePath);
  const loadedWorkspaceIdentity = usePluginManagementStore((state) => state.workspaceIdentity);
  const error = usePluginManagementStore((state) => state.error);
  const errorCode = usePluginManagementStore((state) => state.errorCode);
  const activeOperations = usePluginManagementStore((state) => state.activeOperations);
  const describeCache = usePluginManagementStore((state) => state.describeCache);
  const initialize = usePluginManagementStore((state) => state.initialize);
  const updateMarketplace = usePluginManagementStore((state) => state.updateMarketplace);
  const addMarketplace = usePluginManagementStore((state) => state.addMarketplace);
  const removeMarketplace = usePluginManagementStore((state) => state.removeMarketplace);
  const installPlugin = usePluginManagementStore((state) => state.installPlugin);
  const describePlugin = usePluginManagementStore((state) => state.describePlugin);
  const updatePlugin = usePluginManagementStore((state) => state.updatePlugin);
  const restoreBuiltin = usePluginManagementStore((state) => state.restoreBuiltin);
  const setEnabled = usePluginManagementStore((state) => state.setEnabled);
  // 主导航市场固定写 User 层；会话右侧市场默认写 User 层（避免草稿目录一次性的覆盖），
  // 只有当前禁用来自项目级 override（enabledSource === "workspace"）时写 Workspace 层以解除覆盖。
  const storeConfigScope = usePluginManagementStore((state) => state.configScope);
  const resolveMarketEnableScope = useCallback(
    (item?: StorePluginItem): NibiPluginScope =>
      marketConfigScope === "user" || storeConfigScope === "user"
        ? "user"
        : resolvePluginEnableScope(item),
    [marketConfigScope, storeConfigScope],
  );
  const togglingPluginId = usePluginManagementStore((state) => state.togglingPluginId);
  const consentPrompt = usePluginManagementStore((state) => state.consentPrompt);
  const grantConsent = usePluginManagementStore((state) => state.grantConsent);
  const revokeConsent = usePluginManagementStore((state) => state.revokeConsent);
  const dismissConsent = usePluginManagementStore((state) => state.dismissConsent);

  const [view, setView] = useState<PluginStoreView>("store");
  const operationService = useMemo(() => {
    const telemetry = {
      entry: embedded
        ? ("side_pane_market" as const)
        : view === "detail"
          ? ("store_detail" as const)
          : ("store_list" as const),
      client_kind: isWebRemoteControl ? ("mobile" as const) : ("desktop" as const),
    };
    return withPluginTelemetry(pluginManagementService, telemetry);
  }, [pluginManagementService, embedded, isWebRemoteControl, view]);

  const [detailPluginId, setDetailPluginId] = useState<string | null>(null);
  const [segment, setSegment] = useState<PluginStoreSegment>("public");
  const [query, setQuery] = useState("");
  const [refreshing, setRefreshing] = useState(false);
  const [sourcesOpen, setSourcesOpen] = useState(false);
  const [addSourceOpen, setAddSourceOpen] = useState(false);
  const [addMarketplaceError, setAddMarketplaceError] = useState<string | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  // 返回列表页时恢复进入详情前的滚动位置（设置页 main 容器滚动）。
  const storeScrollTopRef = useRef(0);
  const [initialNavigationTarget] = useState(() =>
    embedded ? null : consumePluginStoreOpenTarget(),
  );
  const initialNavigationTargetRef = useRef(initialNavigationTarget);
  useEffect(() => {
    if (initialNavigationTarget?.intent === "add-marketplace") setAddSourceOpen(true);
  }, [initialNavigationTarget]);

  const normalizedWorkspaceIdentity = workspaceIdentity?.trim() || null;

  useEffect(() => {
    if (!workspacePath || view === "manage") {
      return;
    }
    // Bug 根因：主导航市场启停曾按生效视图读写，项目已有覆盖时开关会被刷新弹回；
    // 主导航改为读写同一层 User 配置，项目覆盖只在插件管理的 Workspace 视图中维护。
    // 会话右侧市场（embedded）必须读当前会话工作区的生效视图，以正确识别项目暂停的 UI
    // 插件并允许从「启用」恢复；启停仍由 resolveMarketEnableScope 默认落回 User 层。
    // 管理视图由 PluginsSection 自己的 store 负责，页面 store 不重复发起 discovery；
    // 返回商店视图时再 initialize，模块级快照会在 TTL 内直接命中。
    void initialize({
      workspacePath,
      workspaceIdentity,
      configScope: marketConfigScope,
      pluginService: pluginManagementService,
    });
  }, [
    initialize,
    marketConfigScope,
    pluginManagementService,
    view,
    workspaceIdentity,
    workspacePath,
  ]);

  // 目录自动刷新（Catalog Auto-Refresh）：针对 NIBI 官方市场与插件目录。每次进入商店页都刷新
  // 目录，否则新上架/新收录的插件要等用户手动点刷新才可见；以 10 分钟窗口节流，并在发起时
  // 占位防抖（失败/在飞不重复），判据见 officialMarketplaceAutoRefresh。状态放模块级而非
  // 组件 ref，因为每次进入都是重新挂载。
  // 管理视图不展示市场列表，刷新推迟到切回商店时，避免和 PluginsSection 的 discovery 抢带宽。
  useEffect(() => {
    if (view === "manage") return;
    for (const marketplaceId of [NIBI_OFFICIAL_PLUGIN_MARKETPLACE_ID]) {
      const marketplace = marketplaces.find((item) => item.id === marketplaceId);
      if (!marketplace) continue;
      if (!claimMarketplaceAutoRefresh(marketplaceId, marketplace.lastUpdated)) continue;
      void updateMarketplace(
        marketplaceId,
        withPluginTelemetry(pluginManagementService, {
          trigger: "automatic",
          client_kind: isWebRemoteControl ? "mobile" : "desktop",
        }),
      );
    }
  }, [marketplaces, isWebRemoteControl, pluginManagementService, updateMarketplace, view]);

  const items = useMemo(
    () =>
      buildStoreItems({
        marketplaces,
        marketplaceAvailabilityKnown,
        availablePlugins,
        installedPlugins,
        plugins,
        restorableBuiltins,
      }),
    [
      availablePlugins,
      installedPlugins,
      marketplaceAvailabilityKnown,
      marketplaces,
      plugins,
      restorableBuiltins,
    ],
  );
  const itemById = useMemo(() => new Map(items.map((item) => [item.id, item])), [items]);
  const consentItem = consentPrompt ? itemById.get(consentPrompt.pluginId) : undefined;
  const consentPluginName = consentItem
    ? resolveItemDisplayName(consentItem, locale)
    : (consentPrompt?.pluginId ?? "");
  const detailItem = detailPluginId ? (itemById.get(detailPluginId) ?? null) : null;
  // 会员专享插件的 UX 门禁（宿主机仍是最终门禁）：未开通/已到期时直接弹开通页，
  // 不再让用户先去市场顶部找入口。缓存非可用时先强制在线检查一次——
  // 刚购买/续费完的缓存还没更新，直接弹窗会把唯一能恢复状态的路径挡在门外。
  const membership = useNibiMembership();
  const [membershipOpen, setMembershipOpen] = useState(false);
  const requireMembership = useCallback(
    async (item: StorePluginItem | null | undefined): Promise<boolean> => {
      if (item?.paid !== true || membership.canUsePaidPlugins) return false;
      setMembershipOpen(true);
      return true;
    },
    [membership],
  );
  const marketingRequest = useStore(marketingNavigation, (state) => state.request);
  const isMarketingDestinationVisible = useOptionalTabStore((state) => {
    const tab = state.tabs.find((tab) => tab.id === state.activeTabId);
    return Boolean(
      tab &&
      isWorkspaceTab(tab) &&
      (tab.workspaceIdentity?.trim() || tab.workspacePath) ===
        (workspaceIdentity?.trim() || workspacePath),
    );
  });
  useEffect(() => {
    const root = rootRef.current;
    if (!root || view === "manage" || typeof IntersectionObserver === "undefined") return;
    let visible = false;
    const observer = new IntersectionObserver(([entry]) => {
      const next = Boolean(entry?.isIntersecting);
      if (next && !visible) {
        void reportAppTelemetryEvent(
          platform,
          {
            elementName: "plugin_discovery",
            eventRegion: "app",
            eventType: "view",
            eventExtraDetail: {
              schema_version: "1",
              action: view === "detail" ? "detail_view" : "store_view",
              entry: embedded
                ? "side_pane_market"
                : view === "detail"
                  ? "store_detail"
                  : "store_list",
              client_kind: isWebRemoteControl ? "mobile" : "desktop",
              ...(view === "detail" && detailPluginId ? { plugin_id: detailPluginId } : {}),
            },
          },
          "plugin-discovery",
        );
      }
      visible = next;
    });
    observer.observe(root);
    return () => observer.disconnect();
  }, [platform, view, detailPluginId, embedded, isWebRemoteControl]);
  useEffect(() => {
    if (embedded || marketingRequest?.target.page !== "plugin_marketplace") return;
    if (!isMarketingDestinationVisible) return;
    const pluginId = marketingRequest.target.plugin_id;
    if (!workspacePath) {
      finishMarketingNavigation(marketingRequest.id, new Error("marketing_navigation_unavailable"));
      return;
    }
    if (
      loading ||
      loadedWorkspacePath !== workspacePath ||
      loadedWorkspaceIdentity !== normalizedWorkspaceIdentity
    )
      return;
    if (error || (pluginId && !itemById.has(pluginId))) {
      finishMarketingNavigation(marketingRequest.id, new Error("marketing_plugin_unavailable"));
    } else if (pluginId ? view === "detail" && detailPluginId === pluginId : view === "store") {
      finishMarketingNavigation(marketingRequest.id);
    } else {
      setDetailPluginId(pluginId ?? null);
      setView(pluginId ? "detail" : "store");
      setQuery("");
    }
  }, [
    embedded,
    marketingRequest,
    isMarketingDestinationVisible,
    workspacePath,
    loading,
    loadedWorkspacePath,
    loadedWorkspaceIdentity,
    normalizedWorkspaceIdentity,
    error,
    itemById,
    view,
    detailPluginId,
  ]);
  // 插件自身 warning 诊断（如声明的技能路径扫描为空）：详情高级区展示，避免静默失败。
  const detailPluginInfo = detailItem?.info;
  // 来源行只对已发现插件展示；旧 Host 不下发 origin 时整行不渲染。
  const detailPluginOriginLabelId = detailPluginInfo
    ? resolvePluginOriginLabelId(detailPluginInfo.origin)
    : undefined;
  const detailPluginWarnings = detailPluginInfo
    ? pluginDiagnostics.filter(
        (diagnostic) =>
          diagnostic.pluginId === detailPluginInfo.id && diagnostic.severity === "warning",
      )
    : [];
  // 审计只在详情打开、且插件已被发现时拉取；缺失（未安装候选）时整块不渲染。
  const loadDetailPluginAudit = useCallback(
    async (pluginId: string) => {
      // 没有工作区就没有插件存储根（审计按 workspace 解析），直接返回空而不是打一个必然失败的请求。
      if (!workspacePath) return [];
      const result = await pluginManagementService.getPluginsAudit({
        pluginId,
        limit: 10,
        workspaceIdentity: normalizedWorkspaceIdentity ?? undefined,
        workspacePath,
      });
      return result.events;
    },
    [normalizedWorkspaceIdentity, pluginManagementService, workspacePath],
  );
  const detailPluginAudit = usePluginAudit({
    enabled: view === "detail" && Boolean(detailPluginInfo),
    load: detailPluginInfo ? loadDetailPluginAudit : undefined,
    pluginId: detailPluginInfo?.id,
  });

  // 详情页数据补齐：已安装但还没有运行时信息的条目按需 describe，拿组件清单 + manifest 回退字段；
  // 未安装的候选也要 describe，从真实包清单取得安装前声明。该调用可能 clone/下载插件源，
  // 慢且依赖网络；失败或缺省时详情页不渲染任何声明占位。
  useEffect(() => {
    if (view !== "detail" || !detailItem || (detailItem.installed && detailItem.info)) return;
    void describePlugin(
      detailItem.id,
      detailItem.name,
      detailItem.marketplace,
      pluginManagementService,
    );
  }, [describePlugin, detailItem, pluginManagementService, view]);

  // 详情条目消失（卸载可恢复内置后 restorable 记录被移除等）时回到列表，避免空详情。
  useEffect(() => {
    if (view === "detail" && detailPluginId && !itemById.has(detailPluginId)) {
      setView("store");
      setDetailPluginId(null);
    }
  }, [detailPluginId, itemById, view]);

  const scrollContainer = (): HTMLElement | null =>
    rootRef.current?.closest('[data-plugin-store-scroll-container="true"], main') ?? null;
  const toastAnchorId = useId();
  const showStoreToast = useCallback(
    (message: string, options?: ToastOptions) =>
      toast(message, {
        position: "bottom-center",
        anchorId: toastAnchorId,
        dedupeKey: "settings-plugins-feedback",
        ...options,
      }),
    [toastAnchorId],
  );

  const openDetail = useCallback((pluginId: string) => {
    storeScrollTopRef.current = scrollContainer()?.scrollTop ?? 0;
    setDetailPluginId(pluginId);
    setView("detail");
    requestAnimationFrame(() => {
      const container = scrollContainer();
      if (container) container.scrollTop = 0;
    });
  }, []);

  useEffect(() => {
    const target = initialNavigationTargetRef.current;
    if (
      !target?.pluginId ||
      loading ||
      loadedWorkspacePath !== workspacePath ||
      loadedWorkspaceIdentity !== normalizedWorkspaceIdentity
    ) {
      return;
    }
    initialNavigationTargetRef.current = null;
    if (itemById.has(target.pluginId)) {
      openDetail(target.pluginId);
      return;
    }
    // 刷新后候选仍不存在时保留 stable ID 搜索，让用户看到明确的空结果而不是错误详情。
    setView("store");
    setQuery(target.pluginId);
  }, [
    itemById,
    loadedWorkspaceIdentity,
    loadedWorkspacePath,
    loading,
    normalizedWorkspaceIdentity,
    openDetail,
    workspacePath,
  ]);

  const backToStore = useCallback(() => {
    setView("store");
    setDetailPluginId(null);
    requestAnimationFrame(() => {
      const main = scrollContainer();
      if (main) main.scrollTop = storeScrollTopRef.current;
    });
  }, []);

  // 顶栏刷新 = 真网络更新：updateMarketplace(null) 重拉全部市场 manifest（含 CDN 与 git 源，
  // 操作内部完成后会重载概览），随后按更新徽标数量给完成提示。只做本地重载时，
  // 用户点了刷新看不到 CDN 新插件（与规格「刷新→update(null)」不符）。
  const handleRefresh = async () => {
    void refreshStoreOrder(true);
    setRefreshing(true);
    try {
      await handleCheckForUpdates();
    } finally {
      setRefreshing(false);
    }
  };

  // 插件 package 变更（安装 / 卸载 / 更新）后统一收尾：失效草稿会话、刷新技能，
  // 并让**正在运行的会话**重新解析插件目录 —— 否则用户切回输入框敲 `/命令` 会得到
  // 「没有匹配的 slash command」，只有整个应用重启才看得到（真机复现过）。
  const refreshAfterPluginChange = useCallback(async () => {
    await invalidateDeferredDraftSessionForSkillChange({
      workspacePath,
      workspaceIdentity: normalizedWorkspaceIdentity ?? undefined,
      reason: "settings-plugin-enabled",
    });
    await refreshSharedSkillStoreForWorkspace({
      workspacePath,
      workspaceIdentity: normalizedWorkspaceIdentity,
      skillsService,
    });
    // 生效边界：插件的技能根在内核随每次模型请求失效刷新（P3 技能实时目录），已打开会话在
    // 下一条消息就能看到新插件的技能；但插件的 MCP 工具与自定义命令仍在会话创建时装配，
    // 不会热更新。不提示的话，用户装完插件回到旧会话敲 `/命令` 会得到「没有匹配」。
    showStoreToast(intl.formatMessage({ id: "settings.plugins.effect.newSession" }));
  }, [intl, normalizedWorkspaceIdentity, showStoreToast, skillsService, workspacePath]);

  const uninstall = usePluginUninstall({
    store: usePluginManagementStore,
    pluginService: operationService,
    installedPlugins,
    plugins,
    activeOperations,
    onAfterUninstall: async () => {
      await refreshAfterPluginChange();
    },
  });

  const handleInstall = useCallback(
    async (item: StorePluginItem) => {
      // 会员专享：先弹开通页。宿主机在安装前仍会二次校验，客户端判断只负责体验。
      if (await requireMembership(item)) return;
      const succeeded = item.restorable
        ? await restoreBuiltin(item.id, operationService)
        : await installPlugin(item.name, item.marketplace, operationService, "user");
      // 失败或目标已切换时没有可交付的新能力，不能失效草稿运行时。
      if (!succeeded) {
        const error = usePluginManagementStore.getState().error;
        if (item.paid === true && error && /会员|membership/i.test(error)) {
          setMembershipOpen(true);
        }
        return;
      }
      await refreshAfterPluginChange();
    },
    [installPlugin, operationService, refreshAfterPluginChange, requireMembership, restoreBuiltin],
  );

  const handleUpdatePlugin = useCallback(
    async (pluginId: string) => {
      if (await requireMembership(itemById.get(pluginId))) return;
      await updatePlugin(pluginId, operationService);
      if (usePluginManagementStore.getState().error) {
        return;
      }
      // 升级会同时替换 Skill、Command 与 MCP 定义；旧入口只刷新商店列表，
      // 已预热的草稿 session 继续携带旧版本甚至空能力，导致“升级成功”后新会话仍不可用。
      await refreshAfterPluginChange();
    },
    [itemById, operationService, refreshAfterPluginChange, requireMembership, updatePlugin],
  );

  const handleCheckForUpdates = useCallback(async () => {
    const succeeded = await updateMarketplace(null, operationService);
    if (!succeeded) {
      const state = usePluginManagementStore.getState();
      const message = resolvePluginErrorMessage(intl, state.error, state.errorCode);
      if (message) {
        showStoreToast(message);
      }
      return;
    }
    const pendingCount = usePluginManagementStore
      .getState()
      .installedPlugins.filter((item) => isPluginUpdatePending(item.updateStatus)).length;
    if (pendingCount > 0) {
      showStoreToast(
        intl.formatMessage(
          { id: "settings.plugins.checkForUpdates.found" },
          { count: String(pendingCount) },
        ),
      );
      return;
    }
    showStoreToast(intl.formatMessage({ id: "settings.plugins.checkForUpdates.none" }));
  }, [intl, operationService, showStoreToast, updateMarketplace]);

  const handleAddMarketplace = useCallback(
    async (source: string) => {
      const succeeded = await addMarketplace(source, operationService);
      // 添加市场源的错误要和提交入口同层展示；否则全局错误条会被 Dialog 遮罩压到下面。
      // 走与页面错误条同一个解析：已知的诊断按界面语言出文案，其余原文回退。
      const state = usePluginManagementStore.getState();
      setAddMarketplaceError(
        succeeded ? null : resolvePluginErrorMessage(intl, state.error, state.errorCode),
      );
      // 自定义市场不属于公开分段；添加成功后直接切到「个人」，让用户立刻看到刚加的来源。
      if (succeeded) setSegment("personal");
      return succeeded;
    },
    [addMarketplace, intl, operationService],
  );

  const handleUsePrompt = useCallback(
    (item: StorePluginItem, prompt: string) => {
      // 商店试用统一走门禁编排：未安装→引导安装；付费无权限→会员引导；
      // 未启用→先启用再试用。只有全部满足才预填草稿，绝不让未启用插件的消息进入会话。
      void runPluginTryPromptFlow(item, {
        canUsePaidPlugins: membership.canUsePaidPlugins,
        install: () => handleInstall(item),
        requireMembership: () => requireMembership(item),
        enable: async () => {
          const enabled = await setEnabled(
            item.id,
            true,
            operationService,
            resolveMarketEnableScope(item),
          );
          if (enabled) return true;
          const state = usePluginManagementStore.getState();
          // 同意弹窗已给出下一步；不要再叠一条失败 toast。
          if (state.consentPrompt?.pluginId === item.id) return false;
          // 启用被会员门禁拒绝（缓存尚未刷新）时回到开通页，不能只弹一条 toast。
          if (state.error && /会员|membership/i.test(state.error)) {
            setMembershipOpen(true);
            return false;
          }
          showStoreToast(
            resolvePluginErrorMessage(intl, state.error, state.errorCode) ??
              intl.formatMessage(
                { id: "settings.plugins.toggle.failed" },
                { plugin: resolveItemDisplayName(item, locale) },
              ),
            { variant: "warning" },
          );
          return false;
        },
        start: () => {
          // 原入口绕过 Root 的标准新建任务编排，只写 session store，
          // Settings 遮罩不会退出，composer remount 还可能覆盖预填。现在统一委托 Root，
          // 同时复用 @ Picker 的 canonical Plugin 链接，不新增第二套引用语义。
          onCreateTask?.({
            initialPrompt: buildPluginStoreTryPrompt({ item, locale, prompt }),
            initialPromptMention: buildPluginStoreTryMention({ item, locale }),
          });
        },
        canStart: () => Boolean(workspacePath && onCreateTask),
      }).catch((error: unknown) => {
        // 门禁流程自身异常不能变成未处理的 rejection；用户侧结果就是「没有启动草稿」。
        logger.warn("[plugins] try prompt flow failed", {
          pluginId: item.id,
          error: error instanceof Error ? error.message : String(error),
        });
      });
    },
    [
      resolveMarketEnableScope,
      handleInstall,
      intl,
      locale,
      membership.canUsePaidPlugins,
      onCreateTask,
      operationService,
      requireMembership,
      setEnabled,
      workspacePath,
    ],
  );

  const actions: PluginStoreActions = useMemo(
    () => ({
      onOpenDetail: openDetail,
      // 打开 UI 只在会话右侧市场（embedded）提供；主导航市场整行进入详情。
      onOpenUi: embedded
        ? (item) => {
            void (async () => {
              if (await requireMembership(item)) return;
              await pluginUi.open(
                item.id,
                item.info?.enabled
                  ? undefined
                  : async () => {
                      if (await requireMembership(item)) return false;
                      // 草稿任务的工作区是一次性目录：未被工作区覆盖禁用时写 User 层（下一次新建任务也生效）；
                      // 若当前工作区显式禁用了该插件，必须写 Workspace 层以清除禁用覆盖并打开面板。
                      const enabled = await setEnabled(
                        item.id,
                        true,
                        operationService,
                        resolveMarketEnableScope(item),
                      );
                      const error = usePluginManagementStore.getState().error;
                      if (!enabled && error && /会员|membership/i.test(error)) {
                        setMembershipOpen(true);
                      }
                      return enabled;
                    },
              );
            })();
          }
        : undefined,
      onSetEnabled: (pluginId, enabled) => {
        // 已安装的会员插件在到期后“启用/使用”同样先弹开通页。
        void (async () => {
          const targetItem = itemById.get(pluginId);
          if (enabled && (await requireMembership(targetItem))) return;
          const succeeded = await setEnabled(
            pluginId,
            enabled,
            operationService,
            resolveMarketEnableScope(targetItem),
          );
          // 生效边界要讲清楚：插件的技能已随下一次模型请求热更新，但 MCP 工具与命令仍只在
          // 新会话装配（内核的会话级 MCP/命令快照不热更新），所以沿用「新会话生效」的提示。
          // 主导航市场始终读写 User 层；会话右侧市场仅在项目覆盖禁用时写 Workspace 解除覆盖。
          if (succeeded) {
            showStoreToast(intl.formatMessage({ id: "settings.plugins.effect.newSession" }));
          }
        })();
      },
      onInstall: (item) => void handleInstall(item),
      onUninstall: uninstall.requestUninstall,
      onUpdate: (pluginId) => void handleUpdatePlugin(pluginId),
      activeOperations,
      togglingPluginId,
    }),
    [
      resolveMarketEnableScope,
      handleInstall,
      handleUpdatePlugin,
      openDetail,
      activeOperations,
      uninstall.requestUninstall,
      pluginUi,
      operationService,
      setEnabled,
      togglingPluginId,
      embedded,
      intl,
      itemById,
      requireMembership,
      showStoreToast,
    ],
  );

  if (!workspacePath) {
    return (
      <div className="rounded-lg border border-border bg-card px-3 py-2 text-ui-base text-foreground-subtle">
        {intl.formatMessage({ id: "settings.plugins.noWorkspace" })}
      </div>
    );
  }

  const detailUpdatePending = canUpdatePluginItem(detailItem);
  // 列表 loading 只表达“还没有任何目录可渲染”：首次 overview 未完成或上下文尚未装载。
  // 市场刷新（手动/自动）不再是列表 loading 条件——刷新期间保留旧目录，失败也不清空。
  const listLoading =
    loading ||
    loadedWorkspacePath !== workspacePath ||
    loadedWorkspaceIdentity !== normalizedWorkspaceIdentity;

  return (
    <div
      id={toastAnchorId}
      ref={rootRef}
      className="@container/plugin-store space-y-5"
      data-testid="plugin-store-root"
      data-view={view}
    >
      {!embedded ? (
        <SettingsBreadcrumbReporter
          items={
            view === "detail" && detailItem
              ? [{ label: resolveItemDisplayName(detailItem, locale) }]
              : []
          }
          onSectionSelect={backToStore}
        />
      ) : null}
      {view === "detail" ? (
        <Button variant="ghost" data-testid="plugin-store-detail-back" onClick={backToStore}>
          {intl.formatMessage({ id: "settings.plugins.store.browseAll" })}
        </Button>
      ) : null}
      {view === "store" ? (
        // 对齐原型：标题与动作同一行、去掉副标题，压缩头部信息密度。
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2">
            {onBack ? (
              <Button
                type="button"
                variant="ghost"
                size="icon"
                aria-label={intl.formatMessage({ id: "project.back" })}
                onClick={onBack}
              >
                <ArrowLeft className="size-4" aria-hidden="true" />
              </Button>
            ) : null}
            <h1
              data-testid="plugin-store-title"
              className="font-display text-ui-xl font-semibold leading-[1.35] tracking-[-0.015em] text-foreground"
            >
              {intl.formatMessage({ id: "workspace.openPluginsSettings" })}
            </h1>
          </div>
          {/* 顶栏动作：刷新 / 市场源管理 / 添加 / 插件管理。 */}
          <div className="flex flex-wrap items-center gap-2">
            <ControlHintTooltip
              title={
                refreshing
                  ? intl.formatMessage({ id: "settings.plugins.refreshing" })
                  : intl.formatMessage({ id: "settings.plugins.refresh" })
              }
            >
              <Button
                type="button"
                data-testid="plugin-store-refresh"
                variant="secondary"
                size="icon-lg"
                aria-label={
                  refreshing
                    ? intl.formatMessage({ id: "settings.plugins.refreshing" })
                    : intl.formatMessage({ id: "settings.plugins.refresh" })
                }
                onClick={() => void handleRefresh()}
                disabled={refreshing}
              >
                <RefreshCw
                  className={refreshing ? "size-3.5 animate-spin" : "size-3.5"}
                  aria-hidden="true"
                />
              </Button>
            </ControlHintTooltip>
            <ControlHintTooltip
              title={intl.formatMessage({ id: "settings.plugins.store.sources.title" })}
            >
              <Button
                type="button"
                data-testid="plugin-store-sources-open"
                variant="secondary"
                size="icon-lg"
                aria-label={intl.formatMessage({ id: "settings.plugins.store.sources.title" })}
                onClick={() => setSourcesOpen(true)}
              >
                <Store className="size-3.5" aria-hidden="true" />
              </Button>
            </ControlHintTooltip>
            <Button
              type="button"
              variant="secondary"
              size="lg"
              className="font-medium"
              data-testid="plugin-store-add-custom-source"
              onClick={() => {
                setAddMarketplaceError(null);
                setAddSourceOpen(true);
              }}
            >
              {intl.formatMessage({ id: "pluginCreator.addMarketplace" })}
            </Button>
            <PluginAddMenu
              testId="plugin-store-create"
              variant="secondary"
              size="lg"
              isWebRemoteControl={isWebRemoteControl}
              onCreateTask={onCreateTask}
              onAddMarketplace={() => {
                setAddMarketplaceError(null);
                setAddSourceOpen(true);
              }}
            />
            <Button
              type="button"
              variant="secondary"
              size="lg"
              className="font-medium"
              data-testid="plugin-store-manage-open"
              onClick={() => {
                storeScrollTopRef.current = scrollContainer()?.scrollTop ?? 0;
                setView("manage");
                requestAnimationFrame(() => {
                  const container = scrollContainer();
                  if (container) container.scrollTop = 0;
                });
              }}
            >
              {intl.formatMessage({ id: "settings.plugins.store.manageInstalled" })}
            </Button>
          </div>
        </div>
      ) : null}

      {error && !addSourceOpen && !sourcesOpen ? (
        <div
          role="alert"
          className="rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-ui-base text-destructive break-words"
          data-testid="plugin-store-error"
        >
          {resolvePluginErrorMessage(intl, error, errorCode)}
        </div>
      ) : null}

      {view === "manage" ? (
        <div data-testid="plugin-store-manage" className="space-y-4">
          <div className="flex items-center justify-between gap-3">
            <h1 className="font-display text-ui-xl font-semibold leading-[1.35] tracking-[-0.015em] text-foreground">
              {intl.formatMessage({ id: "settings.plugins.store.manageInstalled" })}
            </h1>
            <Button variant="outline" data-testid="plugin-store-browse-all" onClick={backToStore}>
              {intl.formatMessage({ id: "settings.plugins.store.browseAll" })}
            </Button>
          </div>
          <PluginsSection
            mode="market"
            isDesktop={isDesktop}
            isMacDesktop={isMacDesktop}
            isWindowsDesktop={isWindowsDesktop}
            workspacePath={workspacePath}
            workspaceIdentity={workspaceIdentity}
            isWebRemoteControl={isWebRemoteControl}
            initialScopeKey={managementScope}
            toastAnchorId={toastAnchorId}
            onScopeChange={setManagementScope}
            onCreateTask={onCreateTask}
            onOpenPluginStore={(_scope, intent) => {
              backToStore();
              if (intent === "add-marketplace") setAddSourceOpen(true);
            }}
            onOpenUi={
              embedded
                ? (item, target, enable) => {
                    if (
                      (target?.workspaceIdentity?.trim() || target?.workspacePath) !==
                      (workspaceIdentity?.trim() || workspacePath)
                    ) {
                      showStoreToast(
                        intl.formatMessage({ id: "settings.plugins.store.ui.needsSession" }),
                      );
                      return;
                    }
                    void pluginUi.open(item.id, enable);
                  }
                : undefined
            }
          />
        </div>
      ) : view === "detail" && detailItem ? (
        <PluginStoreDetailView
          item={detailItem}
          actions={actions}
          describeEntry={describeCache[detailItem.id]}
          declaration={
            describeCache[detailItem.id]?.status === "loaded"
              ? describeCache[detailItem.id]?.data?.declaration
              : undefined
          }
          onRetryDescribe={() =>
            void describePlugin(
              detailItem.id,
              detailItem.name,
              detailItem.marketplace,
              operationService,
              true,
            )
          }
          onUsePrompt={handleUsePrompt}
          canUsePaidPlugins={membership.canUsePaidPlugins}
          advanced={
            detailItem.info ? (
              <div className="space-y-4">
                {detailUpdatePending ? (
                  <div className="flex items-center justify-between gap-2 rounded-xl border border-border bg-card px-3 py-2">
                    <div className="min-w-0">
                      <p className="text-ui-base font-medium text-foreground">
                        {detailItem.installedMeta?.updateStatus === "update-available"
                          ? intl.formatMessage(
                              { id: "settings.plugins.detail.updateAvailable" },
                              { version: detailItem.installedMeta?.latestVersion ?? "" },
                            )
                          : intl.formatMessage({ id: "settings.plugins.detail.versionChanged" })}
                      </p>
                      <p className="text-ui-xs text-foreground-subtle">
                        {intl.formatMessage({
                          id: "settings.plugins.detail.updateNewSessionsNote",
                        })}
                      </p>
                    </div>
                    <Button
                      type="button"
                      data-testid="plugin-store-detail-update"
                      variant="outline"
                      size="sm"
                      disabled={activeOperations.some(
                        (operation) => operation.id === `plugin:update:${detailItem.id}`,
                      )}
                      onClick={() => void handleUpdatePlugin(detailItem.id)}
                    >
                      {intl.formatMessage({ id: "settings.plugins.detail.update" })}
                    </Button>
                  </div>
                ) : null}
                <PluginStoreAdvancedSection>
                  {detailPluginWarnings.length > 0 ? (
                    <div>
                      <div className="mb-2 text-ui-xs font-medium text-foreground">
                        {intl.formatMessage({ id: "settings.plugins.detail.warnings" })}
                      </div>
                      <PluginWarningList warnings={detailPluginWarnings} />
                    </div>
                  ) : null}
                  {detailPluginOriginLabelId ? (
                    <PluginDetailRow
                      label={intl.formatMessage({ id: "settings.plugins.detail.source" })}
                      value={intl.formatMessage({ id: detailPluginOriginLabelId })}
                    />
                  ) : null}
                  {detailPluginInfo?.packageHash ? (
                    <PluginDetailRow
                      label={intl.formatMessage({ id: "settings.plugins.detail.packageHash" })}
                      value={detailPluginInfo.packageHash}
                    />
                  ) : null}
                  {detailPluginInfo ? (
                    <div className="space-y-2">
                      <PluginAuditSectionHeader />
                      <PluginAuditList
                        events={detailPluginAudit.events}
                        status={detailPluginAudit.status}
                      />
                    </div>
                  ) : null}
                  {detailPluginInfo?.codeBlockedReason ? (
                    <PluginDetailRow
                      label={intl.formatMessage({
                        id: "settings.plugins.detail.codeBlockedReason",
                      })}
                      value={detailPluginInfo.codeBlockedReason.message}
                    />
                  ) : null}
                  <PluginDetailRow
                    label={intl.formatMessage({ id: "settings.plugins.detail.rootPath" })}
                    value={detailItem.info.rootPath}
                  />
                  {(detailItem.info.hookDetails ?? []).length > 0 ? (
                    <PluginHookDetails hooks={detailItem.info.hookDetails ?? []} />
                  ) : null}
                  {(detailItem.info.permissions?.required.length ?? 0) > 0 ||
                  (detailItem.info.permissions?.requested.length ?? 0) > 0 ||
                  (detailItem.info.capabilities?.requested.length ?? 0) > 0 ? (
                    <PluginPermissionSummary
                      requested={detailItem.info.permissions?.requested ?? []}
                      required={detailItem.info.permissions?.required ?? []}
                      capabilities={detailItem.info.capabilities?.requested ?? []}
                      onRevoke={() => void revokeConsent(detailItem.id, operationService)}
                    />
                  ) : null}
                </PluginStoreAdvancedSection>
              </div>
            ) : undefined
          }
        />
      ) : null}
      <div hidden={view !== "store"}>
        <PluginStoreListView
          order={storeOrder}
          items={items}
          marketplaces={marketplaces}
          actions={actions}
          loading={listLoading}
          query={query}
          onQueryChange={setQuery}
          onSearchSubmit={() => {
            if (!query.trim()) return;
            void reportAppTelemetryEvent(
              platform,
              {
                elementName: "plugin_discovery",
                eventRegion: "app",
                eventType: "view",
                eventExtraDetail: {
                  schema_version: "1",
                  action: "search",
                  entry: embedded ? "side_pane_market" : "store_list",
                  client_kind: isWebRemoteControl ? "mobile" : "desktop",
                },
              },
              "plugin-discovery",
            );
          }}
          segment={segment}
          onSegmentChange={setSegment}
        />
      </div>

      <Dialog
        open={pluginUi.surfaces.length > 1}
        onOpenChange={(open) => {
          if (!open) pluginUi.closeSelection();
        }}
      >
        <DialogContent className="sm:max-w-md" aria-describedby={undefined}>
          <DialogTitle>
            {intl.formatMessage({ id: "settings.plugins.store.ui.chooseSurface" })}
          </DialogTitle>
          {pluginUi.surfaces.map((surface) => (
            <Button
              key={surface.id}
              variant="outline"
              onClick={() => pluginUi.selectSurface(surface)}
            >
              {resolvePluginUiSurfaceTitle(surface.title, locale)}
            </Button>
          ))}
        </DialogContent>
      </Dialog>

      <PluginUninstallConfirmDialog
        open={uninstall.pendingPlugin !== null}
        pluginName={
          uninstall.pendingPlugin
            ? resolvePluginDisplayName(
                itemById.get(uninstall.pendingPlugin.id) ?? {
                  name: uninstall.pendingPlugin.name,
                },
                locale,
              )
            : ""
        }
        pending={uninstall.uninstalling}
        onCancel={uninstall.cancelUninstall}
        onConfirm={() => void uninstall.confirmUninstall()}
      />
      <PluginStoreSourcesDialog
        open={sourcesOpen}
        onOpenChange={setSourcesOpen}
        marketplaces={marketplaces}
        onUpdateMarketplace={(marketplace) => void updateMarketplace(marketplace, operationService)}
        onRemoveMarketplace={(marketplace) => void removeMarketplace(marketplace, operationService)}
        activeOperations={activeOperations}
        errorMessage={error ? resolvePluginErrorMessage(intl, error, errorCode) : null}
      />
      <AddMarketplaceSourceDialog
        open={addSourceOpen}
        onOpenChange={setAddSourceOpen}
        onAddMarketplace={handleAddMarketplace}
        activeOperations={activeOperations}
        error={addMarketplaceError}
      />
      <PluginConsentDialog
        open={consentPrompt !== null}
        pluginName={consentPluginName}
        permissions={consentPrompt?.permissions ?? []}
        capabilities={consentPrompt?.capabilities ?? []}
        pending={togglingPluginId === consentPrompt?.pluginId}
        onCancel={dismissConsent}
        onConfirm={() => void grantConsent(operationService)}
      />
      <NibiMembershipDialog
        open={membershipOpen}
        onOpenChange={(next) => {
          setMembershipOpen(next);
          if (!next) void membership.refresh();
        }}
      />
    </div>
  );
}
