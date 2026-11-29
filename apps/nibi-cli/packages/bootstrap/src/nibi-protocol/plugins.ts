import {
  nibiPluginsConfigureParamsSchema,
  nibiPluginsConsentParamsSchema,
  nibiPluginsResetConfigParamsSchema,
  nibiPluginsInstallParamsSchema,
  nibiPluginsMarketplaceAddParamsSchema,
  nibiPluginsMarketplaceRemoveParamsSchema,
  nibiPluginsMarketplaceUpdateParamsSchema,
  nibiPluginsOverviewParamsSchema,
  nibiPluginsBootstrapParamsSchema,
  nibiPluginsListParamsSchema,
  nibiPluginsSetEnabledParamsSchema,
  nibiPluginsAuditParamsSchema,
  nibiPluginsUninstallParamsSchema,
  nibiPluginsUpdateParamsSchema,
  nibiPluginsValidateParamsSchema,
  nibiPluginsDescribeParamsSchema,
  nibiPluginsRestoreBuiltinParamsSchema,
  type NibiAvailablePluginSummary,
  type NibiInstalledPluginSummary,
  type NibiPluginComponentGroup,
  type NibiPluginDiagnostic,
  type NibiPluginInfo,
  type NibiPluginMarketplaceSummary,
  type NibiPluginsConfigureResult,
  type NibiPluginsConsentResult,
  type NibiPluginsDescribeResult,
  type NibiPluginsInstallResult,
  type NibiPluginsBootstrapResult,
  type NibiPluginsListResult,
  type NibiPluginsMarketplaceMutationResult,
  type NibiPluginsOverviewResult,
  type NibiPluginsRestoreBuiltinResult,
  type NibiPluginsSetEnabledResult,
  type NibiPluginsAuditResult,
  type NibiPluginsUninstallResult,
  type NibiPluginsValidateResult,
} from "@nibi/shared";
import type {
  Logger,
  PluginCapabilityGrant,
  PluginDiagnostic,
  PluginLoadOutcome,
  PluginMetadata,
  PluginPermission,
} from "@nibi/contracts";
import {
  addNibiPluginMarketplace,
  configureNibiPlugin,
  describeNibiPlugin,
  enrichCachedClaudeMarketplaceIconsForOverview,
  getNibiPluginsOverview,
  installNibiMarketplacePlugin,
  removeNibiPluginMarketplace,
  resolveNibiPlugins,
  resetNibiPluginConfig,
  restoreBuiltinPlugin as restoreBuiltinPluginCore,
  setNibiPluginEnabled,
  uninstallNibiMarketplacePlugin,
  refreshNibiPluginRevocations,
  updateNibiPluginMarketplace,
  validateNibiPlugin,
  type NibiPluginsOverviewData,
} from "../plugins.js";
import {
  listInstalledPluginRecords,
  readRecentPluginAuditEvents,
  type PluginAuditEvent,
} from "@nibi/adapters/plugins";
import {
  isSensitivePluginCapability,
  revokePluginConsent,
  revokePluginGrants,
  writePluginConsent,
  writePluginGrants,
} from "@nibi/adapters/plugins";
import { withPluginStorageLock } from "../lib/plugin-storage-lock.js";
import { getCliStorageRoot, getPluginStorageRoot } from "../app/storage-paths.js";
import { resolveOfficialPluginHostMcpServerNames } from "../app/official-plugin-definitions.js";
import { createConfig, resolvePath, type ConfigResult } from "@nibi/adapters/config";
import { parseParams } from "./server-types.js";

/**
 * 插件管理工作区级处理器需要的最小上下文。
 *
 * Host 进程复用这些处理器时没有 agent 的 session/notify 设施；这 15 条都只读
 * `logger` 与 `deps.env`。会话权威的 plugin reference catalog 不在此文件，仍走
 * 持有 session 的内核/agent。
 */
export interface PluginManagementContext {
  logger?: Logger;
  deps?: { env?: NodeJS.ProcessEnv };
}

// 把 CLI 的 PluginMetadata 投影成协议可序列化的 NibiPluginInfo (只保留 UI 需要的字段)。
// 导出给"宿主产出 → 协议 schema"的边界测试用：这一层没有类型检查网，
// schema 是 .strict()，字段名对不上只会在运行时把整个插件列表判为非法。
export function toPluginInfo(plugin: PluginMetadata, configResult?: ConfigResult): NibiPluginInfo {
  const hostMcpServerNames = resolveOfficialPluginHostMcpServerNames(plugin.id);
  const configuredOptions = Object.fromEntries(
    Object.entries(plugin.configuredOptions ?? {}).filter(
      ([key]) => plugin.userConfig?.[key]?.sensitive !== true,
    ),
  );
  const enabledSource = configResult?.sources.plugins.enabled[plugin.id];
  const optionSources = configResult?.sources.plugins.options[plugin.id];
  const rootSource =
    plugin.source === "inline" && configResult
      ? resolveInlinePluginRootSource(plugin.rootPath, configResult)
      : undefined;
  return {
    id: plugin.id,
    name: plugin.name,
    ...(plugin.description !== undefined ? { description: plugin.description } : {}),
    ...(plugin.version !== undefined ? { version: plugin.version } : {}),
    enabled: plugin.enabled,
    source: plugin.source,
    marketplace: plugin.marketplace,
    // 派生的来源只供详情页展示/诊断；协议字段 optional，旧 Host 不下发时 UI 不渲染该行。
    origin: plugin.origin,
    // 验收合同随 list 下发，宿主门禁与插件详情页看的是同一份声明。
    ...(plugin.acceptance ? { acceptance: plugin.acceptance } : {}),
    // 只下发 problems/warnings：解析结果里的 `contract` 是宿主内部形态，
    // 合同无效时它本来就不该被当成可用的东西发出去（协议 schema 也是 .strict() 的）。
    ...(plugin.acceptanceDiagnostics
      ? {
          acceptanceDiagnostics: {
            problems: plugin.acceptanceDiagnostics.problems,
            warnings: plugin.acceptanceDiagnostics.warnings,
          },
        }
      : {}),
    // manifest 的作者/主页回退字段（商店 listing 优先）。
    ...(plugin.author !== undefined ? { author: plugin.author } : {}),
    ...(plugin.authorUrl !== undefined ? { authorUrl: plugin.authorUrl } : {}),
    ...(plugin.homepage !== undefined ? { homepage: plugin.homepage } : {}),
    skillCount: plugin.skillCount,
    skillRootCount: plugin.skillRootCount,
    commandRootCount: plugin.commandRootCount,
    // 权威组件清单随 list 下发，名称+描述由 loader 枚举（与启用态无关），供详情 UI 直接展示。
    components: plugin.components.map((group) => ({
      kind: group.kind,
      items: group.items.map((item) => ({
        name: item.name,
        ...(item.description ? { description: item.description } : {}),
      })),
    })),
    declaredMcpServerNames: plugin.declaredMcpServerNames,
    ...(plugin.uiSurfaces?.length ? { uiSurfaces: plugin.uiSurfaces.map((surface) => ({
      pluginId: plugin.id, pluginName: plugin.name, id: surface.id, title: surface.title,
      ...(surface.icon ? { icon: surface.icon } : {}), server: surface.server,
      resourceUri: surface.resourceUri, availability: surface.availability,
      ...(surface.slot ? { slot: surface.slot } : {}),
    })) } : {}),
    mcpServerNames: plugin.mcpServerNames,
    ...(hostMcpServerNames.length > 0 ? { hostMcpServerNames } : {}),
    hookDetails: plugin.hookDetails,
    permissions: plugin.permissions,
    capabilities: plugin.capabilities,
    ...(plugin.runtime ? { hasCodeRuntime: true } : {}),
    compatibility: plugin.adapter.compatibility,
    skippedComponents: plugin.adapter.skipped,
    // 完整性门禁（撤销/原生模块/包 hash）：UI 据此显示「已停用/已撤销」，
    // 而不是把被安全拦截的插件当成用户自己关掉的。
    ...(plugin.blockedReason ? { blockedReason: plugin.blockedReason } : {}),
    ...(plugin.codeBlockedReason ? { codeBlockedReason: plugin.codeBlockedReason } : {}),
    ...(plugin.packageHash ? { packageHash: plugin.packageHash } : {}),
    // 工作区目录插件的信任判定随 list 下发：UI 据此展示待信任徽标与信任入口。
    ...(plugin.workspaceTrust ? { workspaceTrust: plugin.workspaceTrust } : {}),
    rootPath: plugin.rootPath,
    ...(plugin.userConfig ? { userConfig: plugin.userConfig } : {}),
    ...(Object.keys(configuredOptions).length > 0 ? { configuredOptions } : {}),
    ...(rootSource ? { rootSource } : {}),
    ...(enabledSource ? { enabledSource } : {}),
    ...(optionSources && Object.keys(optionSources).length > 0 ? { optionSources } : {}),
  };
}

function resolveInlinePluginRootSource(
  pluginRootPath: string,
  configResult: ConfigResult,
): "user" | "workspace" | undefined {
  const resolvedPluginRoot = normalizePluginRootForComparison(pluginRootPath);
  // Workspace 优先：同一路径同时出现在两层配置时，项目声明是更高优先级的归属证据。
  if (
    configResult.sources.plugins.dirs.workspace.some(
      (rootPath) => normalizePluginRootForComparison(rootPath) === resolvedPluginRoot,
    )
  ) {
    return "workspace";
  }
  if (
    configResult.sources.plugins.dirs.user.some(
      (rootPath) => normalizePluginRootForComparison(rootPath) === resolvedPluginRoot,
    )
  ) {
    return "user";
  }
  return undefined;
}

function createPluginConfigView(
  context: PluginManagementContext,
  workspacePath: string,
  configScope: "user" | "workspace" | undefined,
): ConfigResult {
  // Settings 的 User 与 Workspace 现在是同一批 Host Plugin 的两个配置视图。
  // User 视图若继续加载 project config，会把 Workspace override 投影成 User 当前值；
  // 不传 workingDirectory 可保留 User/default 层，同时仍由调用方的 workspacePath 决定
  // package storage 和相对执行上下文。
  return createConfig({
    env: context.deps?.env,
    ...(configScope === "user" ? {} : { workingDirectory: workspacePath }),
  });
}

function createMissingConfiguredPluginInfos(
  configResult: ConfigResult,
  discoveredPluginIds: ReadonlySet<string>,
): NibiPluginInfo[] {
  const configuredPluginIds = new Set([
    ...Object.keys(configResult.config.plugins.enabledPlugins),
    ...Object.keys(configResult.config.plugins.options),
  ]);
  return [...configuredPluginIds].flatMap((pluginId) => {
    if (discoveredPluginIds.has(pluginId)) return [];
    const separatorIndex = pluginId.lastIndexOf("@");
    if (separatorIndex <= 0 || separatorIndex === pluginId.length - 1) {
      return [];
    }
    const enabledSource = configResult.sources.plugins.enabled[pluginId];
    const optionSources = configResult.sources.plugins.options[pluginId];
    return [
      {
        id: pluginId,
        name: pluginId.slice(0, separatorIndex),
        enabled: configResult.config.plugins.enabledPlugins[pluginId] ?? false,
        source: "missing",
        marketplace: pluginId.slice(separatorIndex + 1),
        skillCount: 0,
        skillRootCount: 0,
        commandRootCount: 0,
        components: [],
        declaredMcpServerNames: [],
        mcpServerNames: [],
        rootPath: "",
        packageStatus: "missing",
        ...(enabledSource ? { enabledSource } : {}),
        ...(optionSources && Object.keys(optionSources).length > 0
          ? { optionSources }
          : {}),
      },
    ];
  });
}

export function normalizePluginRootForComparison(
  rootPath: string,
  platform: NodeJS.Platform = process.platform,
): string {
  const resolvedRoot = resolvePath(rootPath);
  // Windows 路径不区分大小写，且配置与 loader 可能分别返回正斜杠和反斜杠。
  // 若直接做字符串比较，会把同一个 Workspace plugins.dirs 根误判为无归属。
  return platform === "win32"
    ? resolvedRoot.replaceAll("\\", "/").toLowerCase()
    : resolvedRoot;
}

function toPluginDiagnostic(diagnostic: PluginDiagnostic): NibiPluginDiagnostic {
  return {
    code: diagnostic.code,
    message: diagnostic.message,
    severity: diagnostic.severity,
    ...(diagnostic.pluginId !== undefined ? { pluginId: diagnostic.pluginId } : {}),
  };
}

function toPluginsListResult(
  configResult: ConfigResult,
  outcome: PluginLoadOutcome,
): NibiPluginsListResult {
  const plugins = outcome.plugins.map((plugin) => toPluginInfo(plugin, configResult));
  return {
    plugins: [
      ...plugins,
      ...createMissingConfiguredPluginInfos(
        configResult,
        new Set(plugins.map((plugin) => plugin.id)),
      ),
    ],
    diagnostics: outcome.diagnostics.map(toPluginDiagnostic),
  };
}

function toPluginsOverviewResult(overview: NibiPluginsOverviewData): NibiPluginsOverviewResult {
  return {
    marketplaces: overview.marketplaces.map(toMarketplaceSummary),
    availablePlugins: overview.availablePlugins.map(toAvailablePluginSummary),
    installedPlugins: overview.installedPlugins.map(toInstalledPluginSummary),
    restorableBuiltins: overview.restorableBuiltins.map(toAvailablePluginSummary),
    diagnostics: overview.diagnostics.map(toPluginDiagnostic),
    capability: { supported: true },
  };
}

export async function listPlugins(
  context: PluginManagementContext,
  rawParams: unknown,
): Promise<NibiPluginsListResult> {
  const params = parseParams(nibiPluginsListParamsSchema, rawParams);
  const configResult = createPluginConfigView(
    context,
    params.workspace.workspacePath,
    params.configScope,
  );
  const outcome = resolveNibiPlugins({
    configResult,
    logger: context.logger,
    // 工作区身份随请求下发：信任记录按身份过滤（与 Hook/MCP 信任同一 resolver）。
    ...(params.workspace.workspaceIdentity
      ? { workspaceIdentity: params.workspace.workspaceIdentity }
      : {}),
    workingDirectory: params.workspace.workspacePath,
  });
  return toPluginsListResult(configResult, outcome);
}

/**
 * Additive Host RPC：一次返回 list + overview。
 *
 * 旧实现（renderer）并行发 plugins/list 与 plugins/overview，Host 侧两条链路各自
 * `resolveNibiPlugins` 扫一遍插件目录。这里只解析一次 discovery，再把同一 outcome
 * 交给 overview 投影，请求数与磁盘扫描都从 2 降到 1。旧方法保持原样供旧客户端使用。
 */
export async function getPluginsBootstrap(
  context: PluginManagementContext,
  rawParams: unknown,
): Promise<NibiPluginsBootstrapResult> {
  const params = parseParams(nibiPluginsBootstrapParamsSchema, rawParams);
  const configResult = createPluginConfigView(
    context,
    params.workspace.workspacePath,
    params.configScope,
  );
  const outcome = resolveNibiPlugins({
    configResult,
    logger: context.logger,
    ...(params.workspace.workspaceIdentity
      ? { workspaceIdentity: params.workspace.workspaceIdentity }
      : {}),
    workingDirectory: params.workspace.workspacePath,
  });
  enrichCachedClaudeMarketplaceIconsForOverview({
    logger: context.logger,
    workingDirectory: params.workspace.workspacePath,
  });
  const overview = getNibiPluginsOverview({
    configResult,
    discovery: outcome,
    logger: context.logger,
    workingDirectory: params.workspace.workspacePath,
  });
  return {
    list: toPluginsListResult(configResult, outcome),
    overview: toPluginsOverviewResult(overview),
  };
}

export async function setPluginEnabled(
  context: PluginManagementContext,
  rawParams: unknown,
  abortSignal?: AbortSignal,
): Promise<NibiPluginsSetEnabledResult> {
  const params = parseParams(nibiPluginsSetEnabledParamsSchema, rawParams);
  abortSignal?.throwIfAborted();
  const result = await setNibiPluginEnabled({
    enabled: params.enabled,
    logger: context.logger,
    plugin: params.pluginId,
    scope: params.scope,
    workingDirectory: params.workspace.workspacePath,
  });
  // 启用配置写入当前不可回滚；若取消在 IO 期间到达，只阻断后续响应和 UI 写入。
  abortSignal?.throwIfAborted();
  return {
    plugin: {
      ...toPluginInfo(result.plugin),
      // 实际落盘作用域：workspace 作用域的“启用”会提升到 user（项目层只能禁用插件）。
      enabledSource: result.scope,
    },
    enabled: result.enabled,
  };
}

export async function setPluginConsent(
  context: PluginManagementContext,
  rawParams: unknown,
): Promise<NibiPluginsConsentResult> {
  const params = parseParams(nibiPluginsConsentParamsSchema, rawParams);
  const list = await listPlugins(context, { workspace: params.workspace });
  const plugin = list.plugins.find((item) => item.id === params.pluginId);
  if (!plugin) {
    throw new Error(`Plugin not found: ${params.pluginId}`);
  }
  // 同意与授权必须落在发现层读取的同一个存储根（config.storage.dir/cli/plugins）；
  // workspacePath 是项目目录，不是存储根，写错会让同意记录永远读不到。
  const storageRoot = resolvePluginStorageRoot(
    params.workspace.workspacePath,
    context.deps?.env,
  );
  const permissions = (plugin.permissions?.required ?? []) as PluginPermission[];
  const version = plugin.version ?? "0.0.0";
  const requestedCapabilities = plugin.capabilities?.requested ?? [];
  const sensitiveCapabilities = requestedCapabilities.filter((grant) =>
    isSensitivePluginCapability(grant.id),
  );
  if (params.granted) {
    writePluginConsent({
      permissions,
      pluginId: plugin.id,
      storageRoot,
      version,
    });
    if (sensitiveCapabilities.length > 0) {
      writePluginGrants({
        grants: sensitiveCapabilities as PluginCapabilityGrant[],
        pluginId: plugin.id,
        storageRoot,
        version,
      });
    }
  } else {
    revokePluginConsent(storageRoot, plugin.id);
    revokePluginGrants(storageRoot, plugin.id);
  }
  return {
    granted: params.granted,
    permissions,
    ...(plugin.capabilities
      ? {
          capabilities: {
            granted: params.granted
              ? requestedCapabilities
              : requestedCapabilities.filter((grant) => !isSensitivePluginCapability(grant.id)),
            requested: requestedCapabilities,
          },
        }
      : {}),
    pluginId: plugin.id,
    version,
  };
}

export async function getPluginsOverview(
  context: PluginManagementContext,
  rawParams: unknown,
): Promise<NibiPluginsOverviewResult> {
  const params = parseParams(nibiPluginsOverviewParamsSchema, rawParams);
  enrichCachedClaudeMarketplaceIconsForOverview({
    logger: context.logger,
    workingDirectory: params.workspace.workspacePath,
  });
  const overview = getNibiPluginsOverview({
    configResult: createPluginConfigView(
      context,
      params.workspace.workspacePath,
      params.configScope,
    ),
    logger: context.logger,
    ...(params.workspace.workspaceIdentity
      ? { workspaceIdentity: params.workspace.workspaceIdentity }
      : {}),
    workingDirectory: params.workspace.workspacePath,
  });
  return toPluginsOverviewResult(overview);
}

export async function addPluginMarketplace(
  context: PluginManagementContext,
  rawParams: unknown,
  abortSignal?: AbortSignal,
): Promise<NibiPluginsMarketplaceMutationResult> {
  const params = parseParams(nibiPluginsMarketplaceAddParamsSchema, rawParams);
  const pluginStorageRoot = resolvePluginStorageRoot(params.workspace.workspacePath);
  const marketplace = await withPluginStorageLock(pluginStorageRoot, async () =>
    addNibiPluginMarketplace({
      abortSignal,
      dryRun: params.dryRun,
      logger: context.logger,
      source: params.source,
      workingDirectory: params.workspace.workspacePath,
    }),
  );
  return { marketplace: toMarketplaceSummary(marketplace), diagnostics: [] };
}

export async function removePluginMarketplace(
  context: PluginManagementContext,
  rawParams: unknown,
): Promise<NibiPluginsMarketplaceMutationResult> {
  const params = parseParams(nibiPluginsMarketplaceRemoveParamsSchema, rawParams);
  const pluginStorageRoot = resolvePluginStorageRoot(params.workspace.workspacePath);
  await withPluginStorageLock(pluginStorageRoot, async () =>
    removeNibiPluginMarketplace({
      logger: context.logger,
      marketplace: params.marketplace,
      workingDirectory: params.workspace.workspacePath,
    }),
  );
  return { diagnostics: [] };
}

export async function updatePluginMarketplace(
  context: PluginManagementContext,
  rawParams: unknown,
  abortSignal?: AbortSignal,
): Promise<NibiPluginsMarketplaceMutationResult> {
  const params = parseParams(nibiPluginsMarketplaceUpdateParamsSchema, rawParams);
  const pluginStorageRoot = resolvePluginStorageRoot(params.workspace.workspacePath);
  const result = await withPluginStorageLock(pluginStorageRoot, async () => {
    const updated = await updateNibiPluginMarketplace({
      abortSignal,
      logger: context.logger,
      marketplace: params.marketplace,
      workingDirectory: params.workspace.workspacePath,
    });
    // 撤销列表与目录同源同签名链：刷新目录时一起刷新，否则「已下架但仍能装」的窗口
    // 会一直延长。失败只作 warning 一并下发——门禁读的是上一份成功快照，不影响可用性。
    const revocationDiagnostics = await refreshNibiPluginRevocations({
      abortSignal,
      logger: context.logger,
      workingDirectory: params.workspace.workspacePath,
    });
    return { ...updated, diagnostics: [...updated.diagnostics, ...revocationDiagnostics] };
  });
  return {
    marketplaces: result.marketplaces.map(toMarketplaceSummary),
    diagnostics: result.diagnostics.map(toPluginDiagnostic),
  };
}

export async function installPlugin(
  context: PluginManagementContext,
  rawParams: unknown,
  abortSignal?: AbortSignal,
): Promise<NibiPluginsInstallResult> {
  const params = parseParams(nibiPluginsInstallParamsSchema, rawParams);
  const pluginStorageRoot = resolvePluginStorageRoot(params.workspace.workspacePath);
  const result = await withPluginStorageLock(pluginStorageRoot, async () =>
    installNibiMarketplacePlugin({
      abortSignal,
      dryRun: params.dryRun,
      logger: context.logger,
      marketplace: params.marketplace,
      pluginName: params.pluginName,
      scope: params.scope,
      workingDirectory: params.workspace.workspacePath,
    }),
  );
  return {
    dependencyClosure: result.dependencyClosure,
    installedPlugins: result.installedPlugins.map(toInstalledPluginSummary),
    diagnostics: result.diagnostics.map(toPluginDiagnostic),
  };
}

export async function uninstallPlugin(
  context: PluginManagementContext,
  rawParams: unknown,
): Promise<NibiPluginsUninstallResult> {
  const params = parseParams(nibiPluginsUninstallParamsSchema, rawParams);
  const removed = await uninstallNibiMarketplacePlugin({
    logger: context.logger,
    marketplace: params.marketplace,
    pluginId: params.pluginId,
    pluginName: params.pluginName,
    removeCache: params.removeCache,
    workingDirectory: params.workspace.workspacePath,
  });
  return {
    ...(removed ? { removedPlugin: toInstalledPluginSummary(removed) } : {}),
    diagnostics: [],
  };
}

/** `plugins/audit`：插件审计「最近 N 条」只读投影（不含路径/内容/参数值）。 */
export async function listPluginAudit(
  context: PluginManagementContext,
  rawParams: unknown,
): Promise<NibiPluginsAuditResult> {
  const params = parseParams(nibiPluginsAuditParamsSchema, rawParams);
  const pluginStorageRoot = resolvePluginStorageRoot(params.workspace.workspacePath);
  const limit = params.limit ?? 10;
  const events = readRecentPluginAuditEvents(pluginStorageRoot, params.pluginId ? 500 : limit)
    .filter((event: PluginAuditEvent) => !params.pluginId || event.pluginId === params.pluginId)
    .slice(0, limit)
    .map((event: PluginAuditEvent) => ({
      at: event.at,
      type: event.type,
      pluginId: event.pluginId,
      ...(event.capability ? { capability: event.capability } : {}),
      ...(event.version ? { version: event.version } : {}),
      ...(event.permissions ? { permissions: [...event.permissions] } : {}),
    }));
  return { events };
}

export async function updatePlugin(
  context: PluginManagementContext,
  rawParams: unknown,
): Promise<NibiPluginsInstallResult> {
  const params = parseParams(nibiPluginsUpdateParamsSchema, rawParams);
  const pluginStorageRoot = resolvePluginStorageRoot(params.workspace.workspacePath);
  const installed = listInstalledPluginRecords(pluginStorageRoot).filter((record) => {
    if (params.pluginId) return record.id === params.pluginId;
    if (params.marketplace) return record.marketplace === params.marketplace;
    return true;
  });
  // 与 uninstall 一样把整个重装循环串行化到同一 storageRoot 的 in-process 锁里，
  // 避免并发 update/install 交错读改写 installed_plugins.json / cache。
  return withPluginStorageLock(pluginStorageRoot, async () => {
    const installedPlugins: NibiInstalledPluginSummary[] = [];
    const dependencyClosure: string[] = [];
    // 聚合每条记录重装产生的诊断：installNibiMarketplacePlugin 失败时不抛错，而是返回
    // CLI 形态的 PluginDiagnostic（见其错误分支的 toMarketplaceInstallDiagnostic），
    // 这里逐条经协议侧 toPluginDiagnostic 投影成 NibiPluginDiagnostic 回传，
    // 让失败的重装显式暴露，而不是静默"成功"。
    const diagnostics: NibiPluginDiagnostic[] = [];
    for (const record of installed) {
      const result = await installNibiMarketplacePlugin({
        logger: context.logger,
        marketplace: record.marketplace,
        pluginName: record.name,
        scope: record.scope,
        workingDirectory: params.workspace.workspacePath,
      });
      installedPlugins.push(...result.installedPlugins.map(toInstalledPluginSummary));
      dependencyClosure.push(...result.dependencyClosure);
      diagnostics.push(...result.diagnostics.map(toPluginDiagnostic));
    }
    return { dependencyClosure, installedPlugins, diagnostics };
  });
}

// 恢复一个被抑制（"卸载"）的内置插件：清除 suppressedBuiltins 标记并立即重新 seed。
// bootstrap 侧的同名函数被别名为 restoreBuiltinPluginCore，避免与本协议处理器重名。
export async function restoreBuiltinPlugin(
  context: PluginManagementContext,
  rawParams: unknown,
): Promise<NibiPluginsRestoreBuiltinResult> {
  const params = parseParams(nibiPluginsRestoreBuiltinParamsSchema, rawParams);
  await restoreBuiltinPluginCore({
    logger: context.logger,
    pluginId: params.pluginId,
    workingDirectory: params.workspace.workspacePath,
  });
  return { pluginId: params.pluginId, diagnostics: [] };
}

export async function configurePlugin(
  context: PluginManagementContext,
  rawParams: unknown,
): Promise<NibiPluginsConfigureResult> {
  const params = parseParams(nibiPluginsConfigureParamsSchema, rawParams);
  await configureNibiPlugin({
    clearOptionKeys: params.clearOptionKeys,
    dryRun: params.dryRun,
    logger: context.logger,
    options: params.options,
    pluginId: params.pluginId,
    scope: params.scope,
    workingDirectory: params.workspace.workspacePath,
  });
  return { pluginId: params.pluginId, diagnostics: [] };
}

export async function resetPluginConfig(
  context: PluginManagementContext,
  rawParams: unknown,
): Promise<NibiPluginsConfigureResult> {
  const params = parseParams(nibiPluginsResetConfigParamsSchema, rawParams);
  await resetNibiPluginConfig({
    logger: context.logger,
    pluginId: params.pluginId,
    scope: params.scope,
    workingDirectory: params.workspace.workspacePath,
  });
  return { pluginId: params.pluginId, diagnostics: [] };
}

export async function validatePlugin(
  context: PluginManagementContext,
  rawParams: unknown,
): Promise<NibiPluginsValidateResult> {
  const params = parseParams(nibiPluginsValidateParamsSchema, rawParams);
  const pluginStorageRoot = resolvePluginStorageRoot(params.workspace.workspacePath);
  const diagnostics = await withPluginStorageLock(pluginStorageRoot, async () =>
    validateNibiPlugin({
      logger: context.logger,
      marketplace: params.marketplace,
      pluginName: params.pluginName,
      source: params.source,
      workingDirectory: params.workspace.workspacePath,
    }),
  );
  return {
    ok: diagnostics.every((diagnostic) => diagnostic.severity !== "error"),
    diagnostics: diagnostics.map(toPluginDiagnostic),
    compatibility: {
      runnable: ["skills", "commands", "hooks", "mcpServers", "userConfig"],
      diagnosticOnly: ["agents", "lspServers", "outputStyles", "channels", "settings"],
      unsupported: ["mcpb", "dxt", "npm", "hostPattern", "pathPattern"],
    },
  };
}

export async function describePlugin(
  context: PluginManagementContext,
  rawParams: unknown,
): Promise<NibiPluginsDescribeResult> {
  const params = parseParams(nibiPluginsDescribeParamsSchema, rawParams);
  const pluginStorageRoot = resolvePluginStorageRoot(params.workspace.workspacePath);
  // 已安装目录、已缓存 manifest 与临时 source 解析都不持锁；只有懒加载 manifest 写入进锁。
  const result = await describeNibiPlugin({
    logger: context.logger,
    marketplace: params.marketplace,
    pluginName: params.pluginName,
    withWriteLock: (write) => withPluginStorageLock(pluginStorageRoot, write),
    workingDirectory: params.workspace.workspacePath,
  });
  const components: NibiPluginComponentGroup[] = result.components.map((group) => ({
    kind: group.kind,
    items: group.items.map((item) => ({
      name: item.name,
      ...(item.description ? { description: item.description } : {}),
    })),
  }));
  const diagnostics = result.diagnostics.map(toPluginDiagnostic);
  return {
    components,
    ...(diagnostics.length > 0 ? { diagnostics } : {}),
    ...(result.metadata ? { metadata: result.metadata } : {}),
    // 安装前声明随 describe 下发；adapter 已按协议形状收窄，类型由共享 schema 校验。
    ...(result.declaration ? { declaration: result.declaration } : {}),
  };
}

function toMarketplaceSummary(input: {
  id: string;
  name: string;
  source: Record<string, unknown>;
  description?: string;
  lastUpdated?: string;
  pluginCount: number;
  isOfficial?: boolean;
  featured?: string[];
  refreshFailure?: NibiPluginMarketplaceSummary["refreshFailure"];
}): NibiPluginMarketplaceSummary {
  return {
    id: input.id,
    name: input.name,
    source: input.source,
    ...(input.description ? { description: input.description } : {}),
    ...(input.lastUpdated ? { lastUpdated: input.lastUpdated } : {}),
    pluginCount: input.pluginCount,
    ...(input.isOfficial !== undefined ? { isOfficial: input.isOfficial } : {}),
    ...(input.featured ? { featured: input.featured } : {}),
    ...(input.refreshFailure ? { refreshFailure: input.refreshFailure } : {}),
  };
}

function toAvailablePluginSummary(input: {
  id: string;
  name: string;
  marketplace: string;
  description?: string;
  version?: string;
  installed: boolean;
  componentTypes?: string[];
  paid?: boolean;
  listing?: NibiAvailablePluginSummary["listing"];
}): NibiAvailablePluginSummary {
  return {
    id: input.id,
    name: input.name,
    marketplace: input.marketplace,
    ...(input.description ? { description: input.description } : {}),
    ...(input.version ? { version: input.version } : {}),
    installed: input.installed,
    ...(input.componentTypes ? { componentTypes: input.componentTypes } : {}),
    ...(input.paid ? { paid: true } : {}),
    ...(input.listing ? { listing: input.listing } : {}),
  };
}

function toInstalledPluginSummary(input: {
  id: string;
  name: string;
  marketplace: string;
  description?: string;
  version?: string;
  enabled: boolean;
  scope: "user" | "workspace";
  installPath?: string;
  installedAt?: string;
  componentTypes?: string[];
  hookDetails?: NibiInstalledPluginSummary["hookDetails"];
  updateStatus?: "none" | "update-available" | "version-changed";
  latestVersion?: string;
  listing?: NibiInstalledPluginSummary["listing"];
}): NibiInstalledPluginSummary {
  return {
    id: input.id,
    name: input.name,
    marketplace: input.marketplace,
    ...(input.description ? { description: input.description } : {}),
    ...(input.version ? { version: input.version } : {}),
    enabled: input.enabled,
    scope: input.scope,
    ...(input.installPath ? { installPath: input.installPath } : {}),
    ...(input.installedAt ? { installedAt: input.installedAt } : {}),
    ...(input.componentTypes ? { componentTypes: input.componentTypes } : {}),
    ...(input.hookDetails ? { hookDetails: input.hookDetails } : {}),
    ...(input.updateStatus ? { updateStatus: input.updateStatus } : {}),
    ...(input.latestVersion ? { latestVersion: input.latestVersion } : {}),
    ...(input.listing ? { listing: input.listing } : {}),
  };
}

export function resolvePluginStorageRoot(
  workingDirectory: string,
  env?: NodeJS.ProcessEnv,
): string {
  const config = createConfig({ env, workingDirectory });
  const storageRoot = resolvePath(config.config.storage.dir);
  return getPluginStorageRoot(getCliStorageRoot(storageRoot));
}
