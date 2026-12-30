import { useEffect, useMemo } from "react";
import { create } from "zustand";
import type {
  NibiAvailablePluginSummary,
  NibiInstalledPluginSummary,
  NibiPluginDiagnostic,
  NibiPluginInfo,
  NibiPluginMarketplaceSummary,
  NibiPluginScope,
  NibiPluginsDescribeResult,
} from "@nibi/shared";
import { CLAUDE_OFFICIAL_PLUGIN_MARKETPLACE_ID } from "@nibi/shared";
import type { IPluginManagementService } from "@nibi/services";
import { logger } from "@/logger.js";
import {
  beginPluginOperation,
  buildWorkspaceKey,
  loadInto,
  readPluginManagementSnapshot,
  runWorkspaceOperation,
  subscribePluginManagementChanges,
  isPluginManagementChangeRelevant,
  notifyPluginManagementChange,
} from "@/store/pluginManagementStoreLoading.js";
import {
  buildPluginConsentPrompt,
  setPluginEnabledOptimistically,
} from "@/store/pluginManagementStoreEnabled.js";

// 市场详情按需拉取的组件清单缓存：按 pluginId 记 loading/data/error，避免重复请求与切换闪烁。
export interface PluginDescribeEntry {
  status: "loading" | "loaded" | "error";
  data?: NibiPluginsDescribeResult;
  error?: string;
}

// 设置页「插件管理」的数据源: 经 IPluginManagementService 薄服务由 nibi-cli 提供 (list + enable/disable)。
// UI 不再直触 INibiAgentService，plugins/* 旧协议词的消费收拢到服务实现一处。
// 与已 retired 的 marketplace pluginStore 无关, 故单独建一个精简 store。
export interface PluginManagementState {
  workspacePath: string | null;
  workspaceIdentity: string | null;
  /** Source 缓存权威：同一 home 路径下不同 Source 的投影不能互相复用。 */
  authorityKey: string | null;
  configScope: NibiPluginScope | null;
  plugins: NibiPluginInfo[];
  marketplaces: NibiPluginMarketplaceSummary[];
  /** 最近一次 overview 是否成功；false 表示来源存在性未知，不能推导孤立状态。 */
  marketplaceAvailabilityKnown: boolean;
  availablePlugins: NibiAvailablePluginSummary[];
  installedPlugins: NibiInstalledPluginSummary[];
  restorableBuiltins: NibiAvailablePluginSummary[];
  diagnostics: NibiPluginDiagnostic[];
  loading: boolean;
  error: string | null;
  /** 最近一次失败诊断的机器码（如 plugin_membership_required）；用于 UI 本地化映射。 */
  errorCode: string | null;
  /**
   * 最近一次失败操作的归属插件：带 pluginId 的操作（如 setEnabled）失败写该
   * id；无插件目标的操作（marketplace add/update/validate、列表加载、refresh）写 null。
   * 消费方（CUA 输入框按钮等）只应把「目标是自己」的 error 当成自身错误，避免共享
   * error 字段把无关失败误映射成自己的错误态。
   */
  lastFailedPluginId: string | null;
  togglingPluginId: string | null;
  /** 启用社区/本地插件时缺少权限同意：弹窗确认后调用 grantConsent。 */
  consentPrompt: {
    capabilities: Array<{ id: string; scope: string }>;
    permissions: string[];
    pluginId: string;
  } | null;
  activeOperations: ReadonlyArray<{ id: string }>;
  operationVersion: number;
  describeCache: Record<string, PluginDescribeEntry>;
  initialize: (params: {
    workspacePath: string;
    workspaceIdentity?: string;
    authorityKey?: string;
    configScope?: NibiPluginScope;
    pluginService: IPluginManagementService;
  }) => Promise<void>;
  refresh: (
    pluginService?: IPluginManagementService,
    options?: { background?: boolean },
  ) => Promise<void>;
  addMarketplace: (source: string, pluginService: IPluginManagementService) => Promise<boolean>;
  updateMarketplace: (
    marketplace: string | null,
    pluginService: IPluginManagementService,
  ) => Promise<boolean>;
  removeMarketplace: (
    marketplace: string,
    pluginService: IPluginManagementService,
  ) => Promise<void>;
  installPlugin: (
    pluginName: string,
    marketplace: string,
    pluginService: IPluginManagementService,
    scope?: NibiPluginScope,
  ) => Promise<boolean>;
  uninstallPlugin: (
    pluginId: string,
    pluginService: IPluginManagementService,
    removeCache?: boolean,
  ) => Promise<void>;
  updatePlugin: (pluginId: string, pluginService: IPluginManagementService) => Promise<boolean>;
  restoreBuiltin: (pluginId: string, pluginService: IPluginManagementService) => Promise<boolean>;
  configurePlugin: (
    pluginId: string,
    options: Record<string, string | number | boolean>,
    pluginService: IPluginManagementService,
    scope?: NibiPluginScope,
    clearOptionKeys?: string[],
  ) => Promise<boolean>;
  resetPluginConfig: (
    pluginId: string,
    pluginService: IPluginManagementService,
    scope?: NibiPluginScope,
  ) => Promise<boolean>;
  validateSource: (source: string, pluginService: IPluginManagementService) => Promise<void>;
  setEnabled: (
    pluginId: string,
    enabled: boolean,
    pluginService: IPluginManagementService,
    scope?: NibiPluginScope,
  ) => Promise<boolean>;
  /** 用户在同意弹窗确认后授权 required 权限并重试启用。 */
  grantConsent: (pluginService: IPluginManagementService) => Promise<boolean>;
  revokeConsent: (
    pluginId: string,
    pluginService: IPluginManagementService,
  ) => Promise<boolean>;
  /**
   * 工作区目录插件的信任/撤销（plugins/workspaceTrust）。成败都重新拉取：
   * 声明变了时要展示新的待信任摘要，成功时展示已信任状态。
   * 拒绝时 errorCode = workspace_plugin_declaration_changed | workspace_plugin_trust_failed，
   * 由调用方映射到 workspaceTrust.changed / workspaceTrust.failed 文案。
   */
  trustWorkspacePlugin: (
    pluginId: string,
    trusted: boolean,
    pluginService: IPluginManagementService,
  ) => Promise<boolean>;
  dismissConsent: () => void;
  // 按需拉取插件组件清单（名称+描述）；force 跳过缓存重试。
  describePlugin: (
    pluginId: string,
    pluginName: string,
    marketplace: string,
    pluginService: IPluginManagementService,
    force?: boolean,
  ) => Promise<void>;
}

function toMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  // 跨进程 RPC 抛回来的校验失败是**普通对象**（如 zod 的 unrecognized_keys）：
  // 直接 String() 会得到 `[object Object]`，而当初这里是把它 JSON 化了整页都显示一行机器串。
  // 用户该看到一句人话，机器细节留给日志。
  if (error && typeof error === "object") {
    const record = error as { message?: unknown; issues?: unknown };
    if (typeof record.message === "string" && record.message.trim()) {
      return record.message;
    }
    if (Array.isArray(record.issues) && record.issues.length > 0) {
      const first = record.issues[0] as { message?: unknown; path?: unknown };
      if (typeof first.message === "string") {
        const path = Array.isArray(first.path) ? first.path.join(".") : "";
        return path ? `${first.message} (${path})` : first.message;
      }
    }
    return "插件数据格式与当前客户端不匹配（详见日志）";
  }
  return String(error);
}

function throwForErrorDiagnostic(diagnostics: NibiPluginDiagnostic[]): void {
  const blockingDiagnostic = diagnostics.find((diagnostic) => diagnostic.severity === "error");
  if (blockingDiagnostic) {
    // 消息文本面向 zh 用户；机器码留给渲染层做本地化映射（en 界面不显示中文门禁文案）。
    throw Object.assign(new Error(blockingDiagnostic.message), {
      diagnosticCode: blockingDiagnostic.code,
    });
  }
}

export const createPluginManagementStore = (initialService?: IPluginManagementService) => {
  let lastService = initialService;
  return create<PluginManagementState>((set, get) => ({
    workspacePath: null,
    workspaceIdentity: null,
    authorityKey: null,
    configScope: null,
    plugins: [],
    marketplaces: [],
    marketplaceAvailabilityKnown: false,
    availablePlugins: [],
    installedPlugins: [],
    restorableBuiltins: [],
    diagnostics: [],
    loading: false,
    error: null,
    errorCode: null,
    lastFailedPluginId: null,
    togglingPluginId: null,
    consentPrompt: null,
    activeOperations: [],
    operationVersion: 0,
    describeCache: {},

    async initialize({
      workspacePath,
      workspaceIdentity,
      authorityKey,
      configScope,
      pluginService,
    }) {
      lastService = pluginService;
      const normalizedIdentity = workspaceIdentity?.trim() || null;
      const normalizedAuthorityKey = authorityKey?.trim() || null;
      const normalizedConfigScope = configScope ?? null;
      const current = get();
      const contextChanged =
        current.workspacePath !== workspacePath ||
        current.workspaceIdentity !== normalizedIdentity ||
        current.authorityKey !== normalizedAuthorityKey ||
        current.configScope !== normalizedConfigScope;
      const hasCache =
        current.plugins.length > 0 &&
        current.workspacePath === workspacePath &&
        current.workspaceIdentity === normalizedIdentity &&
        current.authorityKey === normalizedAuthorityKey &&
        current.configScope === normalizedConfigScope;
      // 跨 mount 快照：先同步交给 store，再决定是否需要网络。页面重新打开时
      // 即使远端请求还没回来，列表也能立即渲染上一次的目录。
      const snapshot = readPluginManagementSnapshot(pluginService, {
        workspacePath,
        workspaceIdentity: normalizedIdentity,
        authorityKey: normalizedAuthorityKey,
        configScope: normalizedConfigScope,
      });
      set({
        workspacePath,
        workspaceIdentity: normalizedIdentity,
        authorityKey: normalizedAuthorityKey,
        configScope: normalizedConfigScope,
        // 有快照/本店缓存时后台刷新、保留列表, 避免切换 workspace 时闪烁; 无缓存才显示阻塞 loading。
        loading: !snapshot && !hasCache,
        marketplaceAvailabilityKnown: snapshot
          ? snapshot.data.marketplaceAvailabilityKnown
          : hasCache
            ? current.marketplaceAvailabilityKnown
            : false,
        error: null,
        lastFailedPluginId: null,
        // 配置保存后的 overview 刷新可能还没结束，用户已切到另一层配置视图；
        // 旧层的 activeOperations 不能继续把新层的输入控件置灰。旧操作结束时由独立条目防止
        // 它误清理新层后来启动的同名操作。
        // 先清空旧目标的投影，避免新项目加载期间仍能操作旧项目卡片或复用 describe 缓存。
        ...(contextChanged
          ? {
              activeOperations: [],
              operationVersion: current.operationVersion + 1,
              togglingPluginId: null,
              consentPrompt: null,
              plugins: [],
              marketplaces: [],
              availablePlugins: [],
              installedPlugins: [],
              restorableBuiltins: [],
              diagnostics: [],
              describeCache: {},
            }
          : {}),
        ...(snapshot ? snapshot.data : {}),
      });
      if (snapshot) {
        // 旧快照先渲染；TTL 内视为最新不再探测，过期则后台刷新，调用方不等待网络。
        if (!snapshot.fresh) {
          void loadInto(set, get, {
            workspacePath,
            workspaceIdentity: normalizedIdentity,
            authorityKey: normalizedAuthorityKey,
            configScope: normalizedConfigScope,
            pluginService,
            background: true,
          }).catch((error: unknown) => {
            logger.warn("[plugins] background snapshot refresh failed", {
              message: toMessage(error),
            });
          });
        }
        return;
      }
      await loadInto(set, get, {
        workspacePath,
        workspaceIdentity: normalizedIdentity,
        authorityKey: normalizedAuthorityKey,
        configScope: normalizedConfigScope,
        pluginService,
      });
    },

    async refresh(pluginService = lastService, options = {}) {
      const { workspacePath, workspaceIdentity, authorityKey, configScope } = get();
      if (!workspacePath || !pluginService) return;
      lastService = pluginService;
      if (!options.background) set({ error: null, errorCode: null, lastFailedPluginId: null });
      await loadInto(set, get, {
        workspacePath,
        workspaceIdentity,
        authorityKey,
        configScope,
        pluginService,
        fresh: !options.background,
        background: options.background,
      });
      if (!options.background)
        notifyPluginManagementChange({
          owner: get,
          workspacePath,
          workspaceIdentity,
          authorityKey,
          scope: "user",
        });
    },

    async addMarketplace(source, pluginService) {
      return runWorkspaceOperation(
        set,
        get,
        pluginService,
        `marketplace:add:${source}`,
        async (workspace) => {
          await pluginService.addPluginMarketplace({
            ...workspace,
            source,
          });
        },
      );
    },

    async updateMarketplace(marketplace, pluginService) {
      let refreshError: string | null = null;
      const succeeded = await runWorkspaceOperation(
        set,
        get,
        pluginService,
        `marketplace:update:${marketplace ?? "__all__"}`,
        async (workspace) => {
          const result = await pluginService.updatePluginMarketplace({
            ...workspace,
            ...(marketplace ? { marketplace } : {}),
          });
          // 刷新允许部分成功，因此仍要 reload overview 保留成功来源；但仅 warn
          // 并返回 true，桌面与手机 Web 都会把旧快照误报成刷新成功。先记住错误，reload 后再写入
          // 共用 store 的可见错误态，同时返回 false，让所有入口获得一致的部分失败语义。
          const blockingDiagnostic = result.diagnostics?.find(
            (diagnostic) =>
              diagnostic.severity === "error" &&
              diagnostic.pluginId !== CLAUDE_OFFICIAL_PLUGIN_MARKETPLACE_ID,
          );
          if (blockingDiagnostic) {
            refreshError = blockingDiagnostic.message;
            logger.warn("[plugins] marketplace refresh partially failed", {
              diagnostics: result.diagnostics,
            });
          }
        },
      );
      if (succeeded && refreshError) {
        // 列表刷新失败无插件目标，归属清空（不指向任何插件）。
        set({ error: refreshError, lastFailedPluginId: null });
        return false;
      }
      return succeeded;
    },

    async removeMarketplace(marketplace, pluginService) {
      await runWorkspaceOperation(
        set,
        get,
        pluginService,
        `marketplace:remove:${marketplace}`,
        async (workspace) => {
          await pluginService.removePluginMarketplace({
            ...workspace,
            marketplace,
          });
        },
      );
    },

    async installPlugin(pluginName, marketplace, pluginService, scope = "user") {
      const installed = await runWorkspaceOperation(
        set,
        get,
        pluginService,
        `plugin:install:${pluginName}@${marketplace}`,
        async (workspace) => {
          const result = await pluginService.installPlugin({
            ...workspace,
            pluginName,
            marketplace,
            scope,
          });
          // CLI 为了保留结构化诊断，安装失败会返回成功的 RPC envelope，
          // 并把实际错误放进 diagnostics。旧 UI 忽略返回值后继续刷新，看起来像按钮无响应，
          // 也没有错误和重试入口；这里将 error diagnostic 收敛到既有 operation 错误态。
          throwForErrorDiagnostic(result.diagnostics);
        },
      );
      // 新装的 community/local 插件若带 hooks/MCP/代码，会被发现层停用等待同意；
      // 安装成功后立即弹同意框，而不是让用户再点一次启用才看到提示。
      if (installed) {
        const plugin = get().plugins.find(
          (candidate) => candidate.id === `${pluginName}@${marketplace}`,
        );
        const prompt = plugin && !plugin.enabled ? buildPluginConsentPrompt(plugin) : null;
        if (prompt) set({ consentPrompt: prompt });
      }
      return installed;
    },

    async uninstallPlugin(pluginId, pluginService, removeCache = true) {
      await runWorkspaceOperation(
        set,
        get,
        pluginService,
        `plugin:uninstall:${pluginId}`,
        async (workspace) => {
          await pluginService.uninstallPlugin({
            ...workspace,
            pluginId,
            removeCache,
          });
        },
      );
    },

    async updatePlugin(pluginId, pluginService) {
      return runWorkspaceOperation(
        set,
        get,
        pluginService,
        `plugin:update:${pluginId}`,
        async (workspace) => {
          const result = await pluginService.updatePlugin({ ...workspace, pluginId });
          // update 与 install 共享同一诊断式失败契约。抛入 runWorkspaceOperation 后不会
          // 覆盖当前 overview，因此旧版本和 update badge 会一直保留到用户重试成功。
          throwForErrorDiagnostic(result.diagnostics);
        },
      );
    },

    async restoreBuiltin(pluginId, pluginService) {
      return runWorkspaceOperation(
        set,
        get,
        pluginService,
        `plugin:restore:${pluginId}`,
        async (workspace) => {
          const result = await pluginService.restoreBuiltinPlugin({ ...workspace, pluginId });
          throwForErrorDiagnostic(result.diagnostics);
        },
      );
    },

    async configurePlugin(pluginId, options, pluginService, scope = "user", clearOptionKeys = []) {
      return await runWorkspaceOperation(
        set,
        get,
        pluginService,
        `plugin:configure:${pluginId}`,
        async (workspace) => {
          await pluginService.configurePlugin({
            ...workspace,
            pluginId,
            options,
            scope,
            ...(clearOptionKeys.length > 0 ? { clearOptionKeys } : {}),
          });
        },
        scope,
      );
    },

    async resetPluginConfig(pluginId, pluginService, scope = "workspace") {
      return await runWorkspaceOperation(
        set,
        get,
        pluginService,
        `plugin:reset-config:${pluginId}`,
        async (workspace) => {
          await pluginService.resetPluginConfig({
            ...workspace,
            pluginId,
            scope,
          });
        },
        scope,
      );
    },

    async validateSource(source, pluginService) {
      const { workspacePath, workspaceIdentity } = get();
      if (!workspacePath) return;
      const finish = beginPluginOperation(set, get, `marketplace:validate:${source}`);
      const version = get().operationVersion;
      try {
        const result = await pluginService.validatePlugin({
          workspacePath,
          ...(workspaceIdentity ? { workspaceIdentity } : {}),
          source,
        });
        if (get().operationVersion === version) set({ diagnostics: result.diagnostics });
      } catch (error) {
        logger.error("[plugins] validate source failed", { source, error: toMessage(error) });
        if (get().operationVersion === version) {
          set({ error: toMessage(error), lastFailedPluginId: null });
        }
      } finally {
        finish();
      }
    },

    async setEnabled(pluginId, enabled, pluginService, scope = "user") {
      return setPluginEnabledOptimistically(set, get, pluginId, enabled, pluginService, scope);
    },

    async grantConsent(pluginService) {
      const { consentPrompt, workspacePath, workspaceIdentity } = get();
      if (!consentPrompt || !workspacePath) return false;
      try {
        await pluginService.setPluginConsent({
          workspacePath,
          ...(workspaceIdentity ? { workspaceIdentity } : {}),
          pluginId: consentPrompt.pluginId,
          granted: true,
        });
        set({ consentPrompt: null, error: null });
        return await setPluginEnabledOptimistically(
          set,
          get,
          consentPrompt.pluginId,
          true,
          pluginService,
          "user",
        );
      } catch (error) {
        logger.error("[plugins] grant consent failed", {
          pluginId: consentPrompt.pluginId,
          error: toMessage(error),
        });
        set({ consentPrompt: null, error: toMessage(error) });
        return false;
      }
    },

    dismissConsent() {
      set({ consentPrompt: null });
    },

    async revokeConsent(pluginId, pluginService) {
      const { authorityKey, configScope, workspacePath, workspaceIdentity } = get();
      if (!workspacePath) return false;
      try {
        await pluginService.setPluginConsent({
          workspacePath,
          ...(workspaceIdentity ? { workspaceIdentity } : {}),
          pluginId,
          granted: false,
        });
        await loadInto(set, get, {
          workspacePath,
          workspaceIdentity,
          authorityKey,
          configScope,
          pluginService,
          fresh: true,
        });
        return true;
      } catch (error) {
        logger.error("[plugins] revoke consent failed", { pluginId, error: toMessage(error) });
        set({ error: toMessage(error), lastFailedPluginId: pluginId });
        return false;
      }
    },

    async trustWorkspacePlugin(pluginId, trusted, pluginService) {
      const {
        authorityKey,
        configScope,
        plugins,
        workspacePath,
        workspaceIdentity,
      } = get();
      if (!workspacePath) return false;
      const plugin = plugins.find((candidate) => candidate.id === pluginId);
      const trust = plugin?.workspaceTrust;
      // 没有待信任摘要就没有可提交的声明（非工作区候选或列表过期）：先重拉再让调用方决定。
      if (!trust) {
        await loadInto(set, get, {
          workspacePath,
          workspaceIdentity: workspaceIdentity ?? null,
          authorityKey: authorityKey ?? null,
          configScope: configScope ?? null,
          pluginService,
          fresh: true,
        });
        return false;
      }
      const finish = beginPluginOperation(set, get, `plugin:workspace-trust:${pluginId}`);
      const version = get().operationVersion;
      try {
        const result = await pluginService.setPluginWorkspaceTrust({
          workspacePath,
          ...(workspaceIdentity ? { workspaceIdentity } : {}),
          pluginRoot: trust.pluginRoot,
          declarationDigest: trust.declarationDigest,
          trusted,
        });
        // 无论成败都重新拉取：声明变了时要展示新的待信任摘要，成功时展示已信任状态。
        await loadInto(set, get, {
          workspacePath,
          workspaceIdentity: workspaceIdentity ?? null,
          authorityKey: authorityKey ?? null,
          configScope: configScope ?? null,
          pluginService,
          fresh: true,
        });
        if (get().operationVersion !== version) return result.accepted;
        if (!result.accepted) {
          // 拒绝原因只留机器码：文案由调用方按插件名映射
          // （workspaceTrust.changed / workspaceTrust.failed），避免英文机器串直接上屏。
          set({
            error: null,
            errorCode:
              result.reasonCode === "workspace_plugin_declaration_changed"
                ? "workspace_plugin_declaration_changed"
                : "workspace_plugin_trust_failed",
            lastFailedPluginId: pluginId,
          });
        } else {
          set({ error: null, errorCode: null, lastFailedPluginId: null });
        }
        return result.accepted;
      } catch (error) {
        logger.error("[plugins] workspace trust decision failed", {
          pluginId,
          trusted,
          error: toMessage(error),
        });
        if (get().operationVersion === version) {
          set({
            error: toMessage(error),
            errorCode: "workspace_plugin_trust_failed",
            lastFailedPluginId: pluginId,
          });
        }
        return false;
      } finally {
        finish();
      }
    },

    async describePlugin(pluginId, pluginName, marketplace, pluginService, force = false) {
      const { workspacePath, workspaceIdentity, describeCache } = get();
      if (!workspacePath) return;
      const cached = describeCache[pluginId];
      // 已加载或正在加载时命中缓存，不重复请求；force 时强制重试。
      if (!force && cached && cached.status !== "error") return;
      const request: PluginDescribeEntry = { status: "loading" };
      set({ describeCache: { ...get().describeCache, [pluginId]: request } });
      try {
        const data = await pluginService.describePlugin({
          workspacePath,
          ...(workspaceIdentity ? { workspaceIdentity } : {}),
          marketplace,
          pluginName,
        });
        // 旧项目或已被重试替代的 describe 响应不能回填当前详情缓存。
        if (get().describeCache[pluginId] !== request) return;
        const blockingDiagnostic = data.diagnostics?.find(
          (diagnostic) => diagnostic.severity === "error",
        );
        if (data.components.length === 0 && blockingDiagnostic) {
          // CLI 的 describe 对不可解析来源采用 diagnostics 回包而非 RPC reject。
          // 旧 UI 把该回包缓存为 loaded，详情只显示空白且永远没有重试入口；这里将无组件的
          // error diagnostic 映射成可恢复错误态，同时保留正常的部分成功回包。
          set({
            describeCache: {
              ...get().describeCache,
              [pluginId]: { status: "error", error: blockingDiagnostic.message },
            },
          });
          return;
        }
        set({
          describeCache: {
            ...get().describeCache,
            [pluginId]: { status: "loaded", data },
          },
        });
      } catch (error) {
        if (get().describeCache[pluginId] !== request) return;
        logger.error("[plugins] describe failed", {
          pluginId,
          marketplace,
          error: toMessage(error),
        });
        set({
          describeCache: {
            ...get().describeCache,
            [pluginId]: { status: "error", error: toMessage(error) },
          },
        });
      }
    },
  }));
};

export const usePluginManagementStore = createPluginManagementStore();

// 全局设置消费者与市场投影使用相同的失效通道，避免只更新其中一类视图。
function subscribeStore(store: ReturnType<typeof createPluginManagementStore>) {
  return subscribePluginManagementChanges((change) => {
    if (
      change.owner !== store.getState &&
      isPluginManagementChangeRelevant(store.getState(), change)
    ) {
      return store.getState().refresh(undefined, { background: true });
    }
  });
}
subscribeStore(usePluginManagementStore);

/**
 * 每个市场/管理视图持有查询投影，写入仍由同一个 CLI 插件服务负责。
 * 传入 seedContext 时，建店阶段会用模块级快照同步填充首屏，避免重复 mount 等待 discovery。
 *
 * 同 service + workspace/authority + configScope 的多个入口（设置页 Plugin/MCP/Skill
 * 三个分区的 PluginList、商店管理视图）复用同一个 store，而不是各自再建一份缓存。
 * 快照层（pluginManagementStoreLoading）仍是唯一目录缓存，这里不复制数据。
 */
export interface PluginManagementSeedContext {
  workspacePath?: string | null;
  workspaceIdentity?: string | null;
  authorityKey?: string | null;
  configScope?: NibiPluginScope | null;
}

export interface PluginManagementStoreOptions {
  /** 保活分区隐藏时传 false，暂停变更订阅；不影响已渲染数据。 */
  subscribe?: boolean;
}

const MAX_SCOPED_STORES_PER_SERVICE = 16;
let scopedStoresByService = new WeakMap<
  IPluginManagementService,
  Map<string, ReturnType<typeof createPluginManagementStore>>
>();

/** 测试隔离：模块级 store 缓存不能跨用例继承。 */
export function resetScopedPluginManagementStoresForTests(): void {
  scopedStoresByService = new WeakMap();
}

function normalizeSeedContext(seedContext?: PluginManagementSeedContext) {
  return {
    workspacePath: seedContext?.workspacePath?.trim() || null,
    workspaceIdentity: seedContext?.workspaceIdentity?.trim() || null,
    authorityKey: seedContext?.authorityKey?.trim() || null,
    configScope: seedContext?.configScope ?? null,
  };
}

function buildScopedStoreKey(seedContext?: PluginManagementSeedContext): string | null {
  const context = normalizeSeedContext(seedContext);
  if (!context.workspacePath) return null;
  return `${buildWorkspaceKey(
    context.workspacePath,
    context.workspaceIdentity,
    context.authorityKey,
  )}\0${context.configScope ?? "effective"}`;
}

/** 缓存条目可能已被 initialize 切到别的 workspace；上下文不符时宁可新建，避免首帧张冠李戴。 */
function storeMatchesSeedContext(
  store: ReturnType<typeof createPluginManagementStore>,
  seedContext?: PluginManagementSeedContext,
): boolean {
  const context = normalizeSeedContext(seedContext);
  const state = store.getState();
  if (!state.workspacePath) return true;
  return (
    state.workspacePath === context.workspacePath &&
    (state.workspaceIdentity ?? null) === context.workspaceIdentity &&
    (state.authorityKey ?? null) === context.authorityKey &&
    (state.configScope ?? null) === context.configScope
  );
}

function createSeededScopedStore(
  pluginService: IPluginManagementService,
  seedContext?: PluginManagementSeedContext,
) {
  const nextStore = createPluginManagementStore(pluginService);
  const context = normalizeSeedContext(seedContext);
  if (context.workspacePath) {
    const snapshot = readPluginManagementSnapshot(pluginService, {
      workspacePath: context.workspacePath,
      workspaceIdentity: context.workspaceIdentity,
      authorityKey: context.authorityKey,
      configScope: context.configScope,
    });
    nextStore.setState(
      snapshot
        ? {
            workspacePath: context.workspacePath,
            workspaceIdentity: context.workspaceIdentity,
            authorityKey: context.authorityKey,
            configScope: context.configScope,
            ...snapshot.data,
            loading: false,
          }
        : // 没有快照时先保持 loading，避免首帧把空目录当成“确实没有插件”。
          { loading: true },
    );
  }
  return nextStore;
}

export function useScopedPluginManagementStore(
  pluginService: IPluginManagementService,
  seedContext?: PluginManagementSeedContext,
  options: PluginManagementStoreOptions = {},
) {
  // 服务切换后不能复用旧主机的目录和在途写入状态。
  // seedContext 只在挂载时参与建店：把上次 mount 的快照同步灌进来，首帧就能渲染旧目录；
  // 之后 workspace/scope 变化由 initialize 负责清空与重载，不重建 store。
  const store = useMemo(() => {
    const storeKey = buildScopedStoreKey(seedContext);
    if (!storeKey) return createSeededScopedStore(pluginService, seedContext);
    let stores = scopedStoresByService.get(pluginService);
    if (!stores) {
      stores = new Map();
      scopedStoresByService.set(pluginService, stores);
    }
    const existing = stores.get(storeKey);
    if (existing && storeMatchesSeedContext(existing, seedContext)) {
      // 重新插入以刷新 LRU 顺序。
      stores.delete(storeKey);
      stores.set(storeKey, existing);
      return existing;
    }
    const nextStore = createSeededScopedStore(pluginService, seedContext);
    stores.set(storeKey, nextStore);
    while (stores.size > MAX_SCOPED_STORES_PER_SERVICE) {
      const oldestKey = stores.keys().next().value;
      if (oldestKey === undefined) break;
      stores.delete(oldestKey);
    }
    return nextStore;
    // seedContext 是建店时的初始值；后续变化由 initialize 收敛，避免 scope 切换时丢失在途操作。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pluginService]);
  const subscribe = options.subscribe ?? true;
  useEffect(() => {
    if (!subscribe) return undefined;
    return subscribeStore(store);
  }, [store, subscribe]);
  return store;
}
