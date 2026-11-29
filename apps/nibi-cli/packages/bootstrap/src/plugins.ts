import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { realpathSync } from "node:fs";
import { mkdir, readFile, rm, stat, writeFile } from "node:fs/promises";
import { basename, dirname, isAbsolute, join, relative, resolve, sep, win32 } from "node:path";
import { createInterface } from "node:readline";
import { isDeepStrictEqual } from "node:util";
import {
  addSuppressedBuiltinInFileConfig,
  createConfig,
  resolvePath,
  enablePluginsByDefaultInFileConfig,
  removePluginEnabledFromFileConfig,
  removePluginFromFileConfig,
  removeSuppressedBuiltinInFileConfig,
  updatePluginEnabledInFileConfig,
  updatePluginOptionsInFileConfig,
  type ConfigResult,
} from "@nibi/adapters/config";
import {
  addMarketplace,
  appendPluginAuditEvent,
  comparePluginUpdate,
  describeMarketplacePlugin,
  enrichCachedClaudeMarketplaceIcons,
  ensureDefaultPluginMarketplaces,
  discoverNodePluginsSync,
  ensureMarketplaceManifestAvailable,
  ensurePluginDataDir,
  getPluginSourceDiagnosticCode,
  getPluginDataDir,
  installMarketplacePlugin,
  listInstalledPluginRecords,
  loadKnownMarketplacesSync,
  loadMarketplaceManifestSync,
  parseEntryStoreListing,
  parseMarketplaceSourceInput,
  isSensitivePluginCapability,
  pluginConsentCovers,
  pluginGrantsCover,
  readPluginConsents,
  readPluginGrants,
  writePluginConsent,
  writePluginGrants,
  resolvePaidPluginAccessFromToken,
  PaidPluginMembershipError,
  readNibiLicenseRefusalSync,
  readNibiDeviceIdSync,
  readNibiLicenseTokenSync,
  readPluginSourceIdentityPin,
  refreshPluginRevocations,
  removeMarketplace,
  uninstallMarketplacePlugin,
  updateMarketplace,
  validateLocalPluginPath,
  validateMarketplacePlugin,
  validateMarketplaceSource,
  type DescribeMarketplacePluginResult,
  type InstalledPluginRecord,
  type KnownMarketplaceRecord,
  type MarketplaceSource,
  type PluginMarketplaceEntry,
} from "@nibi/adapters/plugins";
import { resolveWorkspacePluginDiscovery } from "./workspace-plugin-trust.js";
import type {
  Logger,
  PluginCapabilityGrant,
  PluginHookDetail,
  PluginLoadOutcome,
  PluginMetadata,
  PluginPermission,
  PluginStoreListing,
} from "@nibi/contracts";
import { NIBI_OFFICIAL_PLUGIN_MARKETPLACE, isOfficialMarketplaceId } from "@nibi/contracts";
import { NIBI_CUA_OFFICIAL_PLUGIN_ID, isNibiCuaInternalFeatureEnabled } from "@nibi/shared";
import {
  invalidateOfficialPluginRootsMemo,
  resolveOfficialPluginRoots,
} from "./app/bundled-plugins.js";
import {
  DEFAULT_ENABLED_OFFICIAL_PLUGIN_IDS,
  OFFICIAL_NODE_REPL_HOST_PLUGIN_NAME,
  OFFICIAL_PLUGIN_DEFINITIONS,
} from "./app/official-plugin-definitions.js";
import { getCliStorageRoot, getPluginStorageRoot } from "./app/storage-paths.js";
import { withPluginStorageLock } from "./lib/plugin-storage-lock.js";

export interface ResolveNibiPluginsOptions {
  configResult?: ConfigResult;
  env?: NodeJS.ProcessEnv;
  logger?: Logger;
  officialPluginRoots?: string[];
  pluginStorageRoot?: string;
  projectConfigPath?: string;
  /**
   * 工作区身份（与 Hook/MCP 信任同一 resolver）：Host 协议调用传入 workspaceRef 的
   * workspaceIdentity；缺省用 workingDirectory 绝对路径。用于过滤用户域信任记录。
   */
  workspaceIdentity?: string;
  /**
   * 显式宿主入口前缀（仅内部/测试使用），透传给内置插件 seed 的 runtime manifest 重写。
   *
   * 生产调用方不传：`officialPluginHostPrefixArgs()` 在测试进程里恒为 undefined（防止
   * vitest argv 被写进用户缓存），测试需要覆盖 mcp.json/plugin.json 重写路径时注入假前缀。
   */
  runtimeHostPrefixArgs?: readonly string[];
  skipUserConfig?: boolean;
  userConfigPath?: string;
  workingDirectory?: string;
}

export interface ListNibiPluginsOptions extends ResolveNibiPluginsOptions {}

export interface GetNibiPluginsOverviewOptions extends ResolveNibiPluginsOptions {
  /**
   * 已解析的发现结果。Host 的 bootstrap RPC 传入同一次 discovery，
   * 避免 overview 再跑一遍 resolveNibiPlugins（两次扫描 ~1400 文件）。
   * 不传时保持原行为。
   */
  discovery?: PluginLoadOutcome;
}

export interface SetNibiPluginEnabledOptions extends ResolveNibiPluginsOptions {
  /** CLI 显式接受插件声明的 required 权限；协议/UI 走独立的 consent 方法。 */
  acceptPermissions?: boolean;
  enabled: boolean;
  plugin: string;
  scope?: "user" | "workspace";
}

/** 启用社区/本地插件前的显式同意缺失；协议层把 code 放进 data.code 供 UI 弹同意框。 */
export class PluginConsentRequiredError extends Error {
  readonly code = "plugin_consent_required";

  constructor(
    readonly permissions: PluginPermission[],
    readonly capabilities: PluginCapabilityGrant[] = [],
  ) {
    const required = [
      ...permissions,
      ...capabilities.map((grant) => `${grant.id}:${grant.scope}`),
    ];
    super(`Plugin requires permission consent: ${required.join(", ")}`);
    this.name = "PluginConsentRequiredError";
  }
}

export interface SetNibiPluginEnabledResult {
  enabled: boolean;
  path: string;
  plugin: PluginMetadata;
  /**
   * 实际写入的作用域。`scope: "workspace"` + `enabled: true` 会被提升到 `"user"`：
   * 项目配置只能禁用插件（PROJECT-CONFIG 读取投影会丢弃 `enabledPlugins[id]=true`），
   * 继续写工作区只会得到一个界面成功、重载后失效的静默空操作。
   */
  scope: "user" | "workspace";
}

export interface NibiMarketplaceSummaryData {
  id: string;
  name: string;
  source: Record<string, unknown>;
  description?: string;
  lastUpdated?: string;
  pluginCount: number;
  isOfficial: boolean;
  refreshFailure?: {
    code: string;
    failedAt: string;
    message: string;
  };
  // 目录顶层 featured 策展名单（商店「公开」分段 Featured 区），随 manifest 下发。
  featured?: string[];
}

export interface NibiAvailablePluginData {
  id: string;
  name: string;
  marketplace: string;
  description?: string;
  version?: string;
  installed: boolean;
  componentTypes?: string[];
  hookDetails?: PluginHookDetail[];
  /** 会员专享（市场条目 paid=true）；商店据此显示徽标并置顶。 */
  paid?: boolean;
  // 商店信息（显示名/icon/分类/作者/链接/hero/示例提示词），来自目录条目。
  listing?: PluginStoreListing;
}

export interface NibiInstalledPluginData {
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
  hookDetails?: PluginHookDetail[];
  updateStatus?: "none" | "update-available" | "version-changed";
  latestVersion?: string;
  // 已安装插件的商店信息由目录条目按 id join 得到（市场被移除时缺失，UI 走降级）。
  listing?: PluginStoreListing;
}

export interface NibiPluginsOverviewData {
  marketplaces: NibiMarketplaceSummaryData[];
  availablePlugins: NibiAvailablePluginData[];
  installedPlugins: NibiInstalledPluginData[];
  restorableBuiltins: NibiAvailablePluginData[];
  diagnostics: PluginLoadOutcome["diagnostics"];
}

export interface NibiMarketplaceUpdateData {
  diagnostics: PluginLoadOutcome["diagnostics"];
  marketplaces: NibiMarketplaceSummaryData[];
}

export interface AddNibiMarketplaceOptions extends ResolveNibiPluginsOptions {
  abortSignal?: AbortSignal;
  dryRun?: boolean;
  source: string;
  /** `marketplace add --sparse`：仅 git/github 源支持 sparse checkout 子目录。 */
  sparsePaths?: string[];
}

export interface RemoveNibiMarketplaceOptions extends ResolveNibiPluginsOptions {
  marketplace: string;
}

export interface UpdateNibiMarketplaceOptions extends ResolveNibiPluginsOptions {
  abortSignal?: AbortSignal;
  marketplace?: string;
}

export interface InstallNibiMarketplacePluginOptions extends ResolveNibiPluginsOptions {
  abortSignal?: AbortSignal;
  dryRun?: boolean;
  marketplace: string;
  pluginName: string;
  scope?: "user" | "workspace";
  /** 收费件门禁的凭据来源；缺省读共享凭据文件（与桌面端登录同一份）。 */
  credentialStore?: Parameters<typeof installMarketplacePlugin>[0]["credentialStore"];
}

export interface UninstallNibiMarketplacePluginOptions extends ResolveNibiPluginsOptions {
  pluginId?: string;
  pluginName?: string;
  marketplace?: string;
  removeCache?: boolean;
  /** 保留 data/<plugin-id> 用户数据目录（`nibi plugins uninstall --keep-data`）。 */
  keepData?: boolean;
}

export interface UpdateNibiMarketplacePluginOptions extends ResolveNibiPluginsOptions {
  abortSignal?: AbortSignal;
  pluginId: string;
}

export interface ValidateNibiPluginPathOptions extends ResolveNibiPluginsOptions {
  abortSignal?: AbortSignal;
  path: string;
}

export interface NibiPluginUpdateData extends NibiPluginInstallData {
  previousVersion: string;
}

export interface RestoreBuiltinPluginOptions extends ResolveNibiPluginsOptions {
  pluginId: string;
}

export interface ConfigureNibiPluginOptions extends ResolveNibiPluginsOptions {
  clearOptionKeys?: string[];
  dryRun?: boolean;
  options: Record<string, unknown>;
  pluginId: string;
  scope?: "user" | "workspace";
}

export interface ResetNibiPluginConfigOptions extends ResolveNibiPluginsOptions {
  pluginId: string;
  scope?: "user" | "workspace";
}

export interface ValidateNibiPluginOptions extends ResolveNibiPluginsOptions {
  marketplace?: string;
  pluginName?: string;
  source?: string;
}

export interface DescribeNibiPluginOptions extends ResolveNibiPluginsOptions {
  marketplace: string;
  pluginName: string;
  withWriteLock?: <T>(write: () => Promise<T>) => Promise<T>;
}

export interface NibiPluginInstallData {
  dependencyClosure: string[];
  installedPlugins: NibiInstalledPluginData[];
  diagnostics: PluginLoadOutcome["diagnostics"];
}

/**
 * 市场插件计数只数用户可见条目。
 *
 * node-repl-host 是 Browser Use 与 Computer Use 共用的运行时宿主：它必须留在官方 manifest 里
 * （否则不会被发现、安装、启用），但没有 skill、没有 listing，也不该出现在设置页。计进去会让
 * 显示的插件数比它能列出的条目多一个。
 *
 * 判据故意是「官方市场里的这个具名条目」，而不是「没有 listing 的条目」—— 后者会误伤第三方
 * 市场：自定义 manifest 里的条目本来就可以不带 listing，它们是真实可见的插件。
 */
function countVisibleMarketplacePlugins(
  marketplaceId: string,
  plugins: readonly { name: string }[] | undefined,
): number | undefined {
  if (!plugins) return undefined;
  if (marketplaceId !== NIBI_OFFICIAL_PLUGIN_MARKETPLACE) return plugins.length;
  return plugins.filter((entry) => entry.name !== OFFICIAL_NODE_REPL_HOST_PLUGIN_NAME).length;
}

/**
 * 商店列表判断"装没装"用的 id 集合。
 *
 * 随包内置（official 源）插件**不写安装记录** —— 只按 `installed_plugins.json` 判，
 * 只有 seed、没从商店装过的内置件（实测 visualize / node-repl-host / browser-use）在商店里
 * 会被标成"未安装"，点一下就给已经在跑的插件再装一份。发现结果里有它，就算装上。
 */
export function collectStoreInstalledIds(
  records: ReadonlyArray<{ id: string }>,
  discovered: ReadonlyArray<{ id: string; source?: string }>,
): Set<string> {
  const ids = new Set(records.map((record) => record.id));
  for (const plugin of discovered) {
    if (plugin.source === "official") {
      ids.add(plugin.id);
    }
  }
  return ids;
}

export function resolveNibiPlugins(options: ResolveNibiPluginsOptions = {}): PluginLoadOutcome {
  const { configResult, pluginStorageRoot, workingDirectory } = resolvePluginContext(options);

  // 付费插件门禁在发现层内置（adapters createBuiltinPaidPluginGate）：启动路径与
  // CLI 路径共用同一实现，被拒插件按未启用处理，能力根（mcp/hooks/skill/command）
  // 全部裁剪——这里不再需要"只翻 enabled 标志"的后处理。
  return discoverNodePluginsSync({
    config: configResult.config.plugins,
    env: options.env ?? process.env,
    officialPluginRoots: resolveOfficialPluginRoots({
      extraRoots: options.officialPluginRoots,
      // cache 锁冲突已从 fatal 改为 degraded，普通插件入口也必须保留诊断日志。
      logger: options.logger,
      runtimeHostPrefixArgs: options.runtimeHostPrefixArgs,
      storageRoot: pluginStorageRoot,
      suppressedBuiltins: new Set(configResult.config.plugins.suppressedBuiltins),
    }),
    officialPluginsEnabledByDefault: DEFAULT_ENABLED_OFFICIAL_PLUGIN_IDS,
    storageRoot: pluginStorageRoot,
    // 工作区目录插件的信任上下文：没有工作区层 dirs 时 undefined（目录插件默认不加载，
    // 信任记录读不出/损坏按「没有信任」fail-safe）。
    workspacePlugins: resolveWorkspacePluginDiscovery({
      configResult,
      workingDirectory,
      ...(options.workspaceIdentity !== undefined
        ? { workspaceIdentity: options.workspaceIdentity }
        : {}),
      ...(options.logger ? { logger: options.logger } : {}),
    }),
    workingDirectory,
  });
}

export function getNibiPluginsOverview(
  options: GetNibiPluginsOverviewOptions = {},
): NibiPluginsOverviewData {
  const { configResult, pluginStorageRoot, workingDirectory } = resolvePluginContext(options);
  ensureDefaultPluginMarketplaces(pluginStorageRoot);
  const outcome =
    options.discovery ??
    resolveNibiPlugins({
      ...options,
      configResult,
      pluginStorageRoot,
    });
  const known = loadKnownMarketplacesSync(pluginStorageRoot);
  const effectiveMarketplaces = resolveEffectiveMarketplaceRecords({
    configResult,
    known,
    workingDirectory,
  });
  const marketplaceDeclarationDiagnostics = resolveMarketplaceDeclarationDiagnostics({
    configResult,
    known,
    workingDirectory,
  });
  const installed = listInstalledPluginRecords(pluginStorageRoot);
  const installedIds = collectStoreInstalledIds(installed, outcome.plugins);

  // 每个市场的 manifest 只读一次：同时取 entries（目录条目）与 featured（策展名单）。
  // nibi-official 的内置与 CDN 分片已在 adapter 层合并为唯一 canonical manifest。
  const catalogs: Array<{
    summary: NibiMarketplaceSummaryData;
    entries: PluginMarketplaceEntry[];
  }> = [];
  for (const { record, useCachedManifest } of effectiveMarketplaces) {
    // Marketplace source 只来自 User/Host 配置。只有目标 Host 已经通过显式 refresh/install
    // 物化了同一 source 时，才读取 Host cache；同 id 不同 source 必须 fail closed，避免
    // 不同 Host 或旧配置误用错误的全局 marketplace 快照。
    const manifest = useCachedManifest
      ? loadMarketplaceManifestSync(pluginStorageRoot, record.id)
      : null;
    catalogs.push({
      summary: toMarketplaceSummaryData(
        record,
        manifest?.featured,
        countVisibleMarketplacePlugins(record.id, manifest?.plugins),
      ),
      // 相对 icon 在投影时按清单 URL 补全；缓存/协议层仍保留目录原始字段。
      entries: (manifest?.plugins ?? []).map((entry) =>
        resolveEntryListingIcon(entry, record.source),
      ),
    });
  }

  // 边遍历 marketplace catalog 边记录每个插件 id 的最新「版本 pin」用于更新检测。

  // 条目可能只有 version、只有 sha 或两者兼有，因此同时收集 version 与 sha
  // 两个轴，由 comparePluginUpdate 决定用哪条轴比对 installed 记录。
  const latestPinByPluginId = new Map<string, { version?: string; sha?: string }>();
  // 同时按 id 收集目录条目的商店信息，供已安装插件 join（详情/图标条/管理视图共用）。
  const listingByPluginId = new Map<string, PluginStoreListing>();
  const availablePlugins = catalogs.flatMap((catalog) =>
    catalog.entries.map((entry) => {
      const data = toAvailablePluginData(entry, catalog.summary.id, installedIds);
      latestPinByPluginId.set(data.id, {
        ...(entry.version ? { version: entry.version } : {}),
        ...(readPluginSourceIdentityPin(entry.source)
          ? { sha: readPluginSourceIdentityPin(entry.source) }
          : {}),
      });
      if (entry.listing) listingByPluginId.set(data.id, entry.listing);
      return data;
    }),
  );
  const loadedById = new Map(outcome.plugins.map((plugin) => [plugin.id, plugin]));

  // 被抑制（uninstall）的内置（官方）插件可一键恢复：从 OFFICIAL_PLUGIN_DEFINITIONS
  // 里挑出 id 落在 suppressedBuiltins 集合内的，映射成 available 形态供 UI 的「恢复」入口使用。
  // 完整 Catalog/cache 仍然保留，restorable 只是 Runtime 抑制态的投影，商店信息直接取定义里的 listing seed。
  const suppressed = new Set(configResult.config.plugins.suppressedBuiltins);
  const restorableBuiltins: NibiAvailablePluginData[] = OFFICIAL_PLUGIN_DEFINITIONS.filter(
    (def) =>
      suppressed.has(`${def.name}@${NIBI_OFFICIAL_PLUGIN_MARKETPLACE}`) &&
      // computer-use 的恢复入口需要 internal 特性开启（与 restoreBuiltinPluginCore 同口径）。
      (def.name !== "computer-use" || isNibiCuaInternalFeatureEnabled(options.env ?? process.env)),
  ).map((def) => {
    const listing = def.listing
      ? parseEntryStoreListing({ name: def.name, ...def.listing })
      : undefined;
    return {
      id: `${def.name}@${NIBI_OFFICIAL_PLUGIN_MARKETPLACE}`,
      name: def.name,
      marketplace: NIBI_OFFICIAL_PLUGIN_MARKETPLACE,
      version: def.version,
      installed: false,
      // Bugfix：可恢复条目只带 listing 时丢了 "ui"，卸载后的文档插件从「UI 插件」掉进分类分组。
      ...(def.componentTypes ? { componentTypes: [...def.componentTypes] } : {}),
      ...(listing ? { listing } : {}),
    };
  });

  return {
    marketplaces: catalogs.map((catalog) => catalog.summary),
    availablePlugins,
    installedPlugins: installed.map((record) => {
      // 商店投影必须与运行时一致：付费插件被门禁拒绝时发现结果里 enabled=false，
      // 即使用户配置仍写着 true（例如会员过期后残留的配置）也不能显示为已启用。
      const enabled =
        loadedById.get(record.id)?.enabled ??
        (configResult.config.plugins.enabledPlugins[record.id] ?? false);
      const data = toInstalledPluginData(record, enabled, loadedById.get(record.id));
      const pin = latestPinByPluginId.get(record.id);
      const installedSha = readPluginSourceIdentityPin(record.source);
      const updateStatus = comparePluginUpdate({
        installedVersion: data.version,
        installedSha,
        latestVersion: pin?.version,
        latestSha: pin?.sha,
      });
      // latestVersion 展示：优先用 manifest 的 version；否则用最新 sha（短 7 位）让 UI 有可读提示。
      const latestLabel = pin?.version ?? (pin?.sha ? pin.sha.slice(0, 7) : undefined);
      const listing = listingByPluginId.get(record.id);
      return {
        ...data,
        updateStatus,
        ...(latestLabel ? { latestVersion: latestLabel } : {}),
        ...(listing ? { listing } : {}),
      };
    }),
    restorableBuiltins,
    diagnostics: [
      ...outcome.diagnostics,
      ...marketplaceDeclarationDiagnostics,
      ...known.flatMap((record): PluginLoadOutcome["diagnostics"] =>
        record.lastRefreshFailure
          ? [
              {
                code: record.lastRefreshFailure.code,
                message: record.lastRefreshFailure.message,
                pluginId: record.id,
                severity: "error",
              },
            ]
          : [],
      ),
    ],
  };
}

export function enrichCachedClaudeMarketplaceIconsForOverview(
  options: ResolveNibiPluginsOptions = {},
): void {
  const { pluginStorageRoot } = resolvePluginContext(options);
  // 图标是可选展示增强：overview 不等待网络；仅写回阶段进入 storage lock。
  void enrichCachedClaudeMarketplaceIcons(pluginStorageRoot, (write) =>
    withPluginStorageLock(pluginStorageRoot, write),
  );
}

export function listNibiPlugins(options: ListNibiPluginsOptions = {}): PluginLoadOutcome {
  const outcome = resolveNibiPlugins(options);
  const { pluginStorageRoot } = resolvePluginContext(options);
  return {
    ...outcome,
    // 用户可见名称必须从 marketplace listing 解析；这里按完整 id 传递给 CLI，
    // 不把展示元数据混入 adapter 的运行时 PluginMetadata，也不按裸 name 猜测。
    pluginListingsById: loadPluginListingsById(pluginStorageRoot),
  };
}

function loadPluginListingsById(storageRoot: string): Record<string, PluginStoreListing> {
  const listings = new Map<string, PluginStoreListing>();

  // 没有 marketplace 快照时，bundled official definition 仍是内置插件 listing 的安全回退。
  for (const definition of OFFICIAL_PLUGIN_DEFINITIONS) {
    if (!definition.listing) continue;
    const listing = parseEntryStoreListing({ name: definition.name, ...definition.listing });
    if (listing) {
      listings.set(`${definition.name}@${NIBI_OFFICIAL_PLUGIN_MARKETPLACE}`, listing);
    }
  }

  // 目录条目按完整 `${name}@${marketplace}` 关联；同名插件不会互相覆盖。
  for (const marketplace of loadKnownMarketplacesSync(storageRoot)) {
    const manifest = loadMarketplaceManifestSync(storageRoot, marketplace.id);
    for (const entry of manifest?.plugins ?? []) {
      if (entry.listing) listings.set(`${entry.name}@${marketplace.id}`, entry.listing);
    }
  }

  return Object.fromEntries(listings);
}

/**
 * 启用/停用单个插件。启用与安装同样要过会员门禁：插件缓存/配置可以被复制，
 * 只在安装时拦等于没拦；门禁不通过时抛 `PaidPluginMembershipError`。
 */
export async function setNibiPluginEnabled(
  options: SetNibiPluginEnabledOptions,
): Promise<SetNibiPluginEnabledResult> {
  const workingDirectory = resolve(options.workingDirectory ?? process.cwd());
  const configResult =
    options.configResult ??
    createConfig({
      env: options.env,
      projectConfigPath: options.projectConfigPath,
      workingDirectory,
      skipUserConfig: options.skipUserConfig,
      userConfigPath: options.userConfigPath,
    });
  const outcome = resolveNibiPlugins({
    ...options,
    configResult,
    workingDirectory,
  });
  const plugin = resolvePluginSelector(options.plugin, outcome.plugins);
  // PROJECT-CONFIG：项目层只能禁用插件，`enabledPlugins[id]=true` 在读入时被丢弃。
  // 启用是用户级决定（代码插件不能由仓库放权），因此 workspace 作用域的“启用”提升到
  // user 配置落盘；workspace 作用域的“禁用”仍写工作区覆盖。
  const effectiveScope: "user" | "workspace" =
    options.scope === "workspace" && options.enabled ? "user" : (options.scope ?? "user");
  if (options.enabled) {
    // 同名插件只能有一个 active（计划 A §5.3）：不同来源的同名包可以并存展示，
    // 但同时启用会让 skills/MCP 的限定名互相覆盖，运行时只会有一个生效，
    // 用户却以为两个都开了。这里要求先停用另一个，不自动挑一个。
    const conflict = outcome.plugins.find(
      (item) => item.id !== plugin.id && item.name === plugin.name && item.enabled,
    );
    if (conflict) {
      throw new Error(
        `Another plugin with the same name is already enabled: ${conflict.id}. Disable it before enabling ${plugin.id}.`,
      );
    }
    // 启用与安装同样要过会员门禁：插件缓存/配置可以被复制，只在安装时拦等于没拦。
    const { pluginStorageRoot } = resolvePluginContext(options);
    // 社区/本地插件的 hooks、MCP 与扩展代码要执行代码，必须逐版本显式同意；
    // 读取会话/工作区文件的能力同样要单独授权。
    // 未同意时不写启用配置：UI 收到 plugin_consent_required 后弹同意框，授权完再重试。
    if (plugin.trust === "community" || plugin.trust === "local") {
      const version = plugin.version ?? "0.0.0";
      const permissionsMissing =
        plugin.permissions.required.length > 0 &&
        !pluginConsentCovers(
          readPluginConsents(pluginStorageRoot).plugins[plugin.id],
          version,
          plugin.permissions.required,
        );
      const sensitiveCapabilities = plugin.capabilities.requested.filter((grant) =>
        isSensitivePluginCapability(grant.id),
      );
      const capabilitiesMissing =
        sensitiveCapabilities.length > 0 &&
        !pluginGrantsCover(
          readPluginGrants(pluginStorageRoot).plugins[plugin.id],
          version,
          sensitiveCapabilities,
        );
      if (permissionsMissing || capabilitiesMissing) {
        if (!options.acceptPermissions) {
          throw new PluginConsentRequiredError(
            plugin.permissions.required,
            sensitiveCapabilities,
          );
        }
        if (permissionsMissing) {
          writePluginConsent({
            permissions: plugin.permissions.required,
            pluginId: plugin.id,
            storageRoot: pluginStorageRoot,
            version,
          });
        }
        if (capabilitiesMissing) {
          writePluginGrants({
            grants: sensitiveCapabilities,
            pluginId: plugin.id,
            storageRoot: pluginStorageRoot,
            version,
          });
        }
      }
    }
    const entry = loadMarketplaceManifestSync(pluginStorageRoot, plugin.marketplace)?.plugins.find(
      (item) => item.name === plugin.name,
    );
    const installedPaid = listInstalledPluginRecords(pluginStorageRoot).some(
      (record) => record.id === plugin.id && record.paid === true,
    );
    if (entry?.paid || installedPaid) {
      resolvePaidPluginAccessFromToken({
        token: readNibiLicenseTokenSync(options.env) ?? "",
        pluginName: plugin.name,
        refusal: readNibiLicenseRefusalSync(options.env),
        deviceId: readNibiDeviceIdSync(options.env),
      });
    }
  }
  // 项目层只能禁用：在项目里重新启用时先清掉 workspace 的 false 覆盖，
  // 否则 user=true 仍会被项目 false 压住，UI 的“启用并打开”永远读不到 enabled。
  // 清除后回退到 user 配置，既尊重“仓库不能反向放权”，也符合用户显式启用的动作。
  if (options.enabled && options.scope === "workspace") {
    await removePluginEnabledFromFileConfig(
      resolvePluginConfigPath(
        { ...options, scope: "workspace" },
        configResult,
        workingDirectory,
      ),
      plugin.id,
    );
  }
  const patch = await updatePluginEnabledInFileConfig(
    resolvePluginConfigPath(
      { ...options, scope: effectiveScope },
      configResult,
      workingDirectory,
    ),
    plugin.id,
    options.enabled,
  );
  // 启停本身不改变 seed 结果，但按 memo 契约（配置/抑制态变化即失效）显式清理，
  // 避免同一进程内后续 listPlugins/overview 复用按旧配置快照缓存的结果。
  invalidateOfficialPluginRootsMemo();

  return {
    enabled: patch.enabled,
    path: patch.path,
    plugin: {
      ...plugin,
      enabled: patch.enabled,
    },
    scope: effectiveScope,
  };
}

export async function addNibiPluginMarketplace(
  options: AddNibiMarketplaceOptions,
): Promise<NibiMarketplaceSummaryData> {
  const { pluginStorageRoot } = resolvePluginContext(options);
  const source = applySparsePaths(
    await parseMarketplaceSourceInput(options.source),
    options.sparsePaths,
  );
  if (options.dryRun === true) {
    return {
      id: "dry-run",
      name: "dry-run",
      source: source as unknown as Record<string, unknown>,
      pluginCount: 0,
      isOfficial: false,
    };
  }
  const record = await addMarketplace({
    signal: options.abortSignal,
    source,
    storageRoot: pluginStorageRoot,
  });
  invalidateOfficialPluginRootsMemo();
  return toMarketplaceSummaryData(record);
}

export async function removeNibiPluginMarketplace(
  options: RemoveNibiMarketplaceOptions,
): Promise<void> {
  const { pluginStorageRoot } = resolvePluginContext(options);
  await removeMarketplace({
    marketplace: options.marketplace,
    storageRoot: pluginStorageRoot,
  });
  invalidateOfficialPluginRootsMemo();
}

export async function updateNibiPluginMarketplace(
  options: UpdateNibiMarketplaceOptions,
): Promise<NibiMarketplaceUpdateData> {
  const { configResult, pluginStorageRoot, workingDirectory } = resolvePluginContext(options);
  ensureDefaultPluginMarketplaces(pluginStorageRoot);
  const declared = resolveDeclaredMarketplaceSources({
    configResult,
  });
  const known = loadKnownMarketplacesSync(pluginStorageRoot);
  const knownById = new Map(known.map((record) => [record.id, record]));
  const targetIds = resolveMarketplaceRefreshTargetIds({
    declaredIds: declared.keys(),
    knownIds: knownById.keys(),
    marketplace: options.marketplace,
  });
  if (
    options.marketplace &&
    !knownById.has(options.marketplace) &&
    !declared.has(options.marketplace)
  ) {
    throw new Error(`Marketplace not found: ${options.marketplace}`);
  }

  const updated: KnownMarketplaceRecord[] = [];
  const declarationDiagnostics: PluginLoadOutcome["diagnostics"] = [];
  for (const marketplaceId of targetIds) {
    const declarationSource = declared.get(marketplaceId);
    const knownRecord = knownById.get(marketplaceId);
    if (
      options.marketplace &&
      declarationSource &&
      knownRecord &&
      !isDeepStrictEqual(knownRecord.source, declarationSource)
    ) {
      declarationDiagnostics.push(createMarketplaceSourceRepointDiagnostic(marketplaceId));
      continue;
    }
    if (declarationSource && !knownRecord) {
      try {
        updated.push(
          await addMarketplace({
            expectedId: marketplaceId,
            signal: options.abortSignal,
            source: declarationSource,
            storageRoot: pluginStorageRoot,
          }),
        );
      } catch (error) {
        declarationDiagnostics.push(toMarketplaceRefreshDiagnostic(error, marketplaceId));
      }
      continue;
    }
    updated.push(
      ...(await updateMarketplace({
        marketplace: marketplaceId,
        signal: options.abortSignal,
        storageRoot: pluginStorageRoot,
      })),
    );
  }

  // map 回调只吃第一个参数：toMarketplaceSummaryData 的第二参是 featured，不能接 map 的 index。
  const records = loadKnownMarketplacesSync(pluginStorageRoot);
  const selectedFailures = records.flatMap((record): PluginLoadOutcome["diagnostics"] => {
    if (options.marketplace && record.id !== options.marketplace) return [];
    if (!record.lastRefreshFailure) return [];
    return [
      {
        code: record.lastRefreshFailure.code,
        message: record.lastRefreshFailure.message,
        pluginId: record.id,
        severity: "error",
      },
    ];
  });
  // 刷新 marketplace 会重写 CDN 分片与合并目录；plugin roots memo 必须失效，
  // 否则同一进程后续 overview 可能复用刷新前的 seed 结论。
  invalidateOfficialPluginRootsMemo();
  return {
    marketplaces: updated.map((record) => toMarketplaceSummaryData(record)),
    diagnostics: [...declarationDiagnostics, ...selectedFailures],
  };
}

export async function installNibiMarketplacePlugin(
  options: InstallNibiMarketplacePluginOptions,
): Promise<NibiPluginInstallData> {
  const { configResult, pluginStorageRoot, workingDirectory } = resolvePluginContext(options);
  ensureDefaultPluginMarketplaces(pluginStorageRoot);
  if (options.dryRun === true) {
    const declarationSource = resolveDeclaredMarketplaceSources({
      configResult,
    }).get(options.marketplace);
    const known = loadKnownMarketplacesSync(pluginStorageRoot).find(
      (record) => record.id === options.marketplace,
    );
    if (declarationSource && known && !isDeepStrictEqual(known.source, declarationSource)) {
      return {
        dependencyClosure: [],
        installedPlugins: [],
        diagnostics: [createMarketplaceSourceRepointDiagnostic(options.marketplace)],
      };
    }
    if (
      declarationSource &&
      (!known || !loadMarketplaceManifestSync(pluginStorageRoot, options.marketplace))
    ) {
      return {
        dependencyClosure: [],
        installedPlugins: [],
        diagnostics: (
          await validateMarketplaceSource({
            expectedId: options.marketplace,
            pluginName: options.pluginName,
            signal: options.abortSignal,
            source: declarationSource,
            storageRoot: pluginStorageRoot,
          })
        ).map(toPluginDiagnostic),
      };
    }
    return {
      dependencyClosure: [],
      installedPlugins: [],
      diagnostics: (
        await validateMarketplacePlugin({
          marketplace: options.marketplace,
          name: options.pluginName,
          storageRoot: pluginStorageRoot,
        })
      ).map(toPluginDiagnostic),
    };
  }
  const pluginId = `${options.pluginName}@${options.marketplace}`;
  const bundledEntry = loadMarketplaceManifestSync(
    pluginStorageRoot,
    options.marketplace,
  )?.plugins.find((entry) => entry.name === options.pluginName);
  const isSuppressedBundledOfficial =
    options.marketplace === NIBI_OFFICIAL_PLUGIN_MARKETPLACE &&
    configResult.config.plugins.suppressedBuiltins.includes(pluginId) &&
    (bundledEntry?.source === "filesystem" || bundledEntry?.source === "sea");
  if (isSuppressedBundledOfficial) {
    // 内置插件的 filesystem/SEA entry 只是 Catalog 指针，不是普通 Marketplace source。
    // 直接安装必须复用 restore，避免把同一份官方 cache 写进 installed_plugins.json，
    // 否则卸载/更新会把内置资产误判成用户安装并破坏恢复语义。
    // 当前调用由协议层的 storage lock 保护；这里必须调用不再加锁的核心，
    // 否则同一 storageRoot 的 promise-chain lock 会等待自身而永久阻塞。
    await restoreBuiltinPluginCore({ ...options, configResult, pluginId });
    const fresh = resolvePluginContext({ ...options, configResult: undefined });
    const outcome = resolveNibiPlugins({
      ...options,
      configResult: fresh.configResult,
      pluginStorageRoot: fresh.pluginStorageRoot,
    });
    const restored = outcome.plugins.find((plugin) => plugin.id === pluginId);
    if (!restored) {
      return {
        dependencyClosure: [],
        installedPlugins: [],
        diagnostics: [
          toPluginDiagnostic({
            code: "plugin_not_found",
            message: `Bundled plugin could not be restored: ${pluginId}`,
            pluginId,
            severity: "error",
          }),
        ],
      };
    }
    const now = new Date().toISOString();
    return {
      dependencyClosure: [pluginId],
      installedPlugins: [
        toInstalledPluginData(
          {
            id: restored.id,
            name: restored.name,
            marketplace: restored.marketplace,
            version: restored.version ?? "",
            installPath: restored.rootPath,
            installedAt: now,
            updatedAt: now,
            scope: "user",
          },
          restored.enabled,
          restored,
        ),
      ],
      diagnostics: [],
    };
  }
  let installed: Awaited<ReturnType<typeof installMarketplacePlugin>>;
  try {
    await materializeDeclaredMarketplaceForExplicitAction({
      configResult,
      marketplaceId: options.marketplace,
      pluginStorageRoot,
      abortSignal: options.abortSignal,
      workingDirectory,
    });
    installed = await installMarketplacePlugin({
      signal: options.abortSignal,
      marketplace: options.marketplace,
      name: options.pluginName,
      // package/cache/installed record 是目标 Host 的 User inventory；
      // 旧协议的 Workspace scope 仅为兼容保留，不能改变 Marketplace 默认启用写入 User config
      // 的语义。installed record 没有 workspace identity，不能让它参与 Workspace 配置归属。
      scope: "user",
      storageRoot: pluginStorageRoot,
      ...(options.credentialStore ? { credentialStore: options.credentialStore } : {}),
    });
  } catch (error) {
    return {
      dependencyClosure: [],
      installedPlugins: [],
      diagnostics: [
        toMarketplaceInstallDiagnostic(error, `${options.pluginName}@${options.marketplace}`),
      ],
    };
  }
  // 安装可能改写官方 cache / 安装记录，后续发现结果不再能由旧 memo 代表。
  invalidateOfficialPluginRootsMemo();
  if (options.marketplace === NIBI_OFFICIAL_PLUGIN_MARKETPLACE) {
    // 官方 marketplace 复用内置插件的 id 空间。若同名 CDN 插件重新安装，
    // 清掉历史内置 suppression，否则 Runtime 仍会把已拥有的安装误判为 suppressed。
    for (const record of installed.installed) {
      await removeSuppressedBuiltinInFileConfig(configResult.sources.user.path, record.id);
    }
  }
  // Marketplace 只管理 Host User inventory；即使旧协议调用方传入 workspace scope，
  // 安装即默认启用也必须写入 User config，不能把 Marketplace 动作变成 Workspace override。
  // 仅作用于用户配置里尚未显式声明的 id（停用后重装等显式选择不被覆盖）。
  const { enabledIds } = await enablePluginsByDefaultInFileConfig(
    configResult.sources.user.path,
    installed.installed.map((record) => record.id),
  );
  const enabledIdSet = new Set(enabledIds);
  // 已有显式配置的，沿用其当前启用态；本次新置默认启用的标记为 true。
  const enabledById = (id: string): boolean =>
    enabledIdSet.has(id) || (configResult.config.plugins.enabledPlugins[id] ?? false);
  return {
    dependencyClosure: installed.closure,
    installedPlugins: installed.installed.map((record) =>
      toInstalledPluginData(record, enabledById(record.id)),
    ),
    diagnostics: [],
  };
}

/**
 * 刷新插件撤销列表（显式入口）。
 *
 * 为什么不挂在 marketplace 刷新里：撤销列表刷新要打网络、遵守取消语义，而市场刷新
 * 的调用方（含测试、离线路径）不应该被它拖成网络依赖。撤销门禁本身读的是本地快照，
 * 所以刷新失败只影响「拿不到最新撤销」，不影响可用性。
 *
 * 调用点：Host 启动后的后台刷新、设置页「检查更新」、以及发布链的运营操作。
 */
export async function refreshNibiPluginRevocations(
  options: ResolveNibiPluginsOptions & { abortSignal?: AbortSignal } = {},
): Promise<PluginLoadOutcome["diagnostics"]> {
  const { pluginStorageRoot } = resolvePluginContext(options);
  try {
    await refreshPluginRevocations({
      storageRoot: pluginStorageRoot,
      ...(options.abortSignal ? { signal: options.abortSignal } : {}),
    });
    return [];
  } catch (error) {
    return [
      {
        code: "plugin_revocation_refresh_failed",
        message: error instanceof Error ? error.message : String(error),
        severity: "warning",
      },
    ];
  }
}

export async function uninstallNibiMarketplacePlugin(
  options: UninstallNibiMarketplacePluginOptions,
): Promise<NibiInstalledPluginData | null> {
  const { configResult, pluginStorageRoot, workingDirectory } = resolvePluginContext(options);
  return withPluginStorageLock(pluginStorageRoot, async () => {
    const pluginId = resolvePluginIdForMutation(options);
    // 卸载可能删除官方 cache / 写入 suppression；先失效进程内 memo，失败时最多多一次重算。
    invalidateOfficialPluginRootsMemo();

    // 官方 CDN marketplace 与内置插件共享 nibi-official id 空间，且其缓存
    // 也位于 official cache 下。若先看 runtime source="official"，会把已有
    // installed_plugins.json 记录的 CDN 插件误判成内置插件，只写 suppression 却不删安装记录，
    // 导致 UI 永远保持 installed、无法重装。持久化安装记录是 marketplace 所有权的权威证据，
    // 必须优先于运行时来源分类；同时清掉可能遗留的错误 suppression，让状态自愈。
    const installedRecord = listInstalledPluginRecords(pluginStorageRoot).find(
      (record) => record.id === pluginId,
    );
    if (installedRecord) {
      const removed = await uninstallMarketplacePlugin({
        pluginId,
        // 卸载语义即彻底清除：除非调用方显式传 removeCache=false，否则连缓存与 data 目录一起删。
        removeCache: options.removeCache ?? true,
        keepData: options.keepData,
        storageRoot: pluginStorageRoot,
      });
      if (!removed) return null;
      await removePluginFromFileConfig(configResult.sources.user.path, removed.id);
      await removeSuppressedBuiltinInFileConfig(configResult.sources.user.path, removed.id);
      return toInstalledPluginData(removed, false);
    }

    // 内置（官方）插件不在 installed_plugins.json 里，无法走 marketplace 卸载路径。
    // 卸载只改变 Runtime 抑制态并清理用户数据/config；Catalog 与不可变 cache 必须保留，
    // 这样详情页仍能离线读取组件，且恢复动作不依赖重新下载或重新构造目录。
    const outcome = resolveNibiPlugins({
      ...options,
      configResult,
      pluginStorageRoot,
      workingDirectory,
    });
    const builtin = outcome.plugins.find(
      (plugin) => plugin.id === pluginId && plugin.source === "official",
    );
    if (builtin) {
      await addSuppressedBuiltinInFileConfig(configResult.sources.user.path, pluginId);
      // 先清掉 user config 里的 enabledPlugins[id] 与 options[id]，再删目录：抑制标记已是
      // 唯一真相源（写入用原子 temp+rename），即使后续删除抛错，下次 resolve 也会跳过并补删
      // 缓存；把 config 清理放在删除之前可保证「恢复时从干净状态开始」即便删除中途失败。
      await removePluginFromFileConfig(configResult.sources.user.path, pluginId);
      // 不删除官方 cache：它与 Marketplace Catalog 同属详情/恢复所需的只读资产。
      if (options.keepData !== true) {
        await rm(getPluginDataDir(pluginStorageRoot, pluginId), { force: true, recursive: true });
      }
      const now = new Date().toISOString();
      return toInstalledPluginData(
        {
          id: builtin.id,
          name: builtin.name,
          marketplace: builtin.marketplace,
          version: builtin.version ?? "",
          installPath: builtin.rootPath,
          installedAt: now,
          updatedAt: now,
          scope: "user",
        },
        false,
      );
    }

    return null;
  });
}

/**
 * `nibi plugins update <plugin>`：先刷新所属 marketplace 目录，再按同一条目重装。
 * cacheMarketplacePlugin 对已存在的安装记录做原地覆盖并保留 installedAt；启用态只会给
 * 用户配置里尚未显式声明的 id 补默认值，因此更新不会改变用户已经做过的开关选择。
 */
export async function updateNibiMarketplacePlugin(
  options: UpdateNibiMarketplacePluginOptions,
): Promise<NibiPluginUpdateData> {
  const { pluginStorageRoot } = resolvePluginContext(options);
  const record = listInstalledPluginRecords(pluginStorageRoot).find(
    (installed) => installed.id === options.pluginId,
  );
  if (!record) throw new Error(`Plugin not installed: ${options.pluginId}`);
  const refreshed = await updateNibiPluginMarketplace({
    ...options,
    marketplace: record.marketplace,
  });
  const refreshErrors = refreshed.diagnostics.filter((item) => item.severity === "error");
  if (refreshErrors.length > 0) {
    return {
      dependencyClosure: [],
      installedPlugins: [],
      diagnostics: refreshErrors,
      previousVersion: record.version,
    };
  }
  const installed = await installNibiMarketplacePlugin({
    ...options,
    marketplace: record.marketplace,
    pluginName: record.name,
    scope: record.scope,
  });
  return { ...installed, previousVersion: record.version };
}

/** `nibi plugins validate <path>`：只读校验本地插件目录或 marketplace 目录。 */
export async function validateNibiPluginPath(
  options: ValidateNibiPluginPathOptions,
): Promise<PluginLoadOutcome["diagnostics"]> {
  const { pluginStorageRoot } = resolvePluginContext(options);
  return (
    await validateLocalPluginPath({
      path: options.path,
      signal: options.abortSignal,
      storageRoot: pluginStorageRoot,
    })
  ).map(toPluginDiagnostic);
}

function applySparsePaths(
  source: MarketplaceSource,
  sparsePaths: string[] | undefined,
): MarketplaceSource {
  const paths = (sparsePaths ?? []).map((item) => item.trim()).filter((item) => item.length > 0);
  if (paths.length === 0) return source;
  if (source.source !== "git" && source.source !== "github") {
    throw new Error("--sparse only applies to git or GitHub marketplace sources");
  }
  return { ...source, sparsePaths: paths };
}

/**
 * 恢复一个被抑制（uninstall）的内置（官方）插件的无锁核心。
 *
 * 调用方可能已经持有同一 storageRoot 的 storage lock（例如协议 install handler），
 * 因此核心不能再次获取 promise-chain lock；公开入口再负责提供锁保护。
 */
async function restoreBuiltinPluginCore(options: RestoreBuiltinPluginOptions): Promise<void> {
  const nibiCuaPluginId = NIBI_CUA_OFFICIAL_PLUGIN_ID;
  if (
    options.pluginId === nibiCuaPluginId &&
    !isNibiCuaInternalFeatureEnabled(options.env ?? process.env)
  ) {
    // overview 虽然隐藏了恢复入口，但协议调用仍可绕过 UI 写用户配置。
    // 功能开关关闭时在写盘前失败，确保用户配置与插件缓存都保持零痕迹。
    throw new Error("computer-use built-in plugin requires NIBI_CUA_PRODUCT_HELPER to be enabled");
  }
  const { configResult } = resolvePluginContext(options);
  await removeSuppressedBuiltinInFileConfig(configResult.sources.user.path, options.pluginId);
  invalidateOfficialPluginRootsMemo();
  // 重读磁盘上的最新 config（patch 后），确保抑制集合不再包含刚恢复的 id；
  // 不能复用 patch 前可能被传入的 configResult。
  const fresh = resolvePluginContext({ ...options, configResult: undefined });
  // 立即重新 seed，让插件即刻可用，无需等待下一次 resolve。
  resolveOfficialPluginRoots({
    storageRoot: fresh.pluginStorageRoot,
    suppressedBuiltins: new Set(fresh.configResult.config.plugins.suppressedBuiltins),
  });
}

export function seedOfficialPlugins(
  options: {
    env?: NodeJS.ProcessEnv;
    logger?: Logger;
    runtimeHostPrefixArgs?: readonly string[];
  } = {},
): void {
  const { pluginStorageRoot } = resolvePluginContext({
    env: options.env,
    workingDirectory: process.cwd(),
  });
  resolveOfficialPluginRoots({
    env: options.env,
    logger: options.logger,
    runtimeHostPrefixArgs: options.runtimeHostPrefixArgs,
    storageRoot: pluginStorageRoot,
  });
}

export async function restoreBuiltinPlugin(options: RestoreBuiltinPluginOptions): Promise<void> {
  const { pluginStorageRoot } = resolvePluginContext(options);
  await withPluginStorageLock(pluginStorageRoot, () => restoreBuiltinPluginCore(options));
}

export async function configureNibiPlugin(options: ConfigureNibiPluginOptions): Promise<void> {
  const normalizedOptions = normalizePluginOptions(options.options);
  const clearOptionKeys = normalizePluginOptionKeys(options.clearOptionKeys);
  const { configResult, pluginStorageRoot, workingDirectory } = resolvePluginContext(options);
  const outcome = resolveNibiPlugins({
    ...options,
    configResult,
    pluginStorageRoot,
    workingDirectory,
  });
  const plugin = resolvePluginSelector(options.pluginId, outcome.plugins);
  if (options.dryRun === true) return;
  await updatePluginOptionsInFileConfig(
    resolvePluginConfigPath(options, configResult, workingDirectory),
    plugin.id,
    normalizedOptions,
    clearOptionKeys,
  );
}

/** 删除指定 scope 的 Plugin 配置键，使 Workspace scope 回退到 User。 */
export async function resetNibiPluginConfig(
  options: ResetNibiPluginConfigOptions,
): Promise<{ path: string; pluginId: string }> {
  const { configResult, workingDirectory } = resolvePluginContext(options);
  const path = resolvePluginConfigPath(options, configResult, workingDirectory);
  if (options.scope === "workspace") {
    // “恢复继承”只删除 Workspace 的 enable override。options 是独立配置维度，
    // 不能因为用户恢复开关继承而把 Workspace options/secret 一并抹掉。
    await removePluginEnabledFromFileConfig(path, options.pluginId);
  } else {
    await removePluginFromFileConfig(path, options.pluginId);
  }
  return { path, pluginId: options.pluginId };
}

export async function validateNibiPlugin(
  options: ValidateNibiPluginOptions,
): Promise<PluginLoadOutcome["diagnostics"]> {
  const { pluginStorageRoot } = resolvePluginContext(options);
  ensureDefaultPluginMarketplaces(pluginStorageRoot);
  if (options.source) {
    try {
      const source = await parseMarketplaceSourceInput(options.source);
      return (
        await validateMarketplaceSource({
          source,
          storageRoot: pluginStorageRoot,
        })
      ).map(toPluginDiagnostic);
    } catch (error) {
      return [
        {
          code: "plugin_marketplace_invalid",
          message: error instanceof Error ? error.message : String(error),
          severity: "error",
        },
      ];
    }
  }
  if (options.marketplace && options.pluginName) {
    try {
      await ensureMarketplaceManifestAvailable({
        marketplace: options.marketplace,
        storageRoot: pluginStorageRoot,
      });
    } catch (error) {
      return [
        {
          code: "plugin_marketplace_invalid",
          message: error instanceof Error ? error.message : String(error),
          pluginId: `${options.pluginName}@${options.marketplace}`,
          severity: "error",
        },
      ];
    }
    return (
      await validateMarketplacePlugin({
        marketplace: options.marketplace,
        name: options.pluginName,
        storageRoot: pluginStorageRoot,
      })
    ).map(toPluginDiagnostic);
  }
  return [];
}

export async function describeNibiPlugin(
  options: DescribeNibiPluginOptions,
): Promise<DescribeMarketplacePluginResult> {
  const { pluginStorageRoot } = resolvePluginContext(options);
  // 默认市场登记由 ensureMarketplaceManifestAvailable 在写锁内完成；这里不再无锁写 known 列表。
  return describeMarketplacePlugin({
    marketplace: options.marketplace,
    name: options.pluginName,
    storageRoot: pluginStorageRoot,
    ...(options.withWriteLock ? { withWriteLock: options.withWriteLock } : {}),
  });
}

function resolvePluginContext(options: ResolveNibiPluginsOptions): {
  configResult: ConfigResult;
  pluginStorageRoot: string;
  workingDirectory: string;
} {
  const workingDirectory = resolve(options.workingDirectory ?? process.cwd());
  const configResult =
    options.configResult ??
    createConfig({
      env: options.env,
      projectConfigPath: options.projectConfigPath,
      workingDirectory,
      skipUserConfig: options.skipUserConfig,
      userConfigPath: options.userConfigPath,
    });
  const storageRoot = resolvePath(configResult.config.storage.dir);
  return {
    configResult,
    pluginStorageRoot:
      options.pluginStorageRoot ?? getPluginStorageRoot(getCliStorageRoot(storageRoot)),
    workingDirectory,
  };
}

function resolveDeclaredMarketplaceSources(input: {
  configResult: ConfigResult;
}): Map<string, MarketplaceSource> {
  return new Map(
    Object.entries(input.configResult.config.plugins.extraKnownMarketplaces ?? {}).map(
      ([marketplaceId, declaration]) => {
        const baseDirectory = dirname(input.configResult.sources.plugins.paths.user);
        return [marketplaceId, resolveDeclaredMarketplaceSource(declaration.source, baseDirectory)];
      },
    ),
  );
}

function resolveDeclaredMarketplaceSource(
  source: ConfigResult["config"]["plugins"]["extraKnownMarketplaces"][string]["source"],
  baseDirectory: string,
): MarketplaceSource {
  // User Marketplace 的相对路径按 User config 所在目录解析；配置读取不触碰 source，
  // 只有显式 refresh/install 才会真正读取、复制或联网。
  if (source.source === "file" || source.source === "directory") {
    return {
      ...source,
      path: isAbsolute(source.path) ? resolve(source.path) : resolve(baseDirectory, source.path),
    };
  }
  return source;
}

function resolveEffectiveMarketplaceRecords(input: {
  configResult: ConfigResult;
  known: KnownMarketplaceRecord[];
  workingDirectory: string;
}): Array<{ record: KnownMarketplaceRecord; useCachedManifest: boolean }> {
  const declared = resolveDeclaredMarketplaceSources(input);
  const knownIds = new Set(input.known.map((record) => record.id));
  const records = input.known.map((record) => {
    const declarationSource = declared.get(record.id);
    if (!declarationSource) return { record, useCachedManifest: true };
    if (isDeepStrictEqual(record.source, declarationSource)) {
      return { record, useCachedManifest: true };
    }
    // 官方 marketplace id 是 Host 保留身份。Workspace 声明同 id 异 source
    // 只能产生诊断，不能把官方缓存投影替换成 pluginCount=0 的空目录。
    if (isOfficialMarketplaceId(record.id)) {
      return { record, useCachedManifest: true };
    }
    return {
      record: createDeclaredMarketplaceRecord(record.id, declarationSource),
      useCachedManifest: false,
    };
  });
  for (const [marketplaceId, source] of declared) {
    if (knownIds.has(marketplaceId)) continue;
    if (isOfficialMarketplaceId(marketplaceId)) continue;
    records.push({
      record: createDeclaredMarketplaceRecord(marketplaceId, source),
      useCachedManifest: false,
    });
  }
  return records;
}

function resolveMarketplaceDeclarationDiagnostics(input: {
  configResult: ConfigResult;
  known: KnownMarketplaceRecord[];
  workingDirectory: string;
}): PluginLoadOutcome["diagnostics"] {
  const declared = resolveDeclaredMarketplaceSources(input);
  const knownById = new Map(input.known.map((record) => [record.id, record]));
  return [...declared.entries()].flatMap(([marketplaceId, source]) => {
    if (!isOfficialMarketplaceId(marketplaceId)) return [];
    const known = knownById.get(marketplaceId);
    if (known && isDeepStrictEqual(known.source, source)) return [];
    return [createReservedMarketplaceDeclarationDiagnostic(marketplaceId)];
  });
}

function createDeclaredMarketplaceRecord(
  marketplaceId: string,
  source: MarketplaceSource,
): KnownMarketplaceRecord {
  return {
    id: marketplaceId,
    source,
    name: marketplaceId,
    addedAt: "",
    pluginCount: 0,
  };
}

async function materializeDeclaredMarketplaceForExplicitAction(input: {
  abortSignal?: AbortSignal;
  configResult: ConfigResult;
  marketplaceId: string;
  pluginStorageRoot: string;
  workingDirectory: string;
}): Promise<void> {
  const source = resolveDeclaredMarketplaceSources(input).get(input.marketplaceId);
  if (!source) return;
  const known = loadKnownMarketplacesSync(input.pluginStorageRoot).find(
    (record) => record.id === input.marketplaceId,
  );
  if (known && !isDeepStrictEqual(known.source, source)) {
    throw new MarketplaceSourceRepointError(
      createMarketplaceSourceRepointDiagnostic(input.marketplaceId).message,
    );
  }
  if (known && loadMarketplaceManifestSync(input.pluginStorageRoot, input.marketplaceId)) {
    return;
  }
  await addMarketplace({
    expectedId: input.marketplaceId,
    signal: input.abortSignal,
    source,
    storageRoot: input.pluginStorageRoot,
  });
}

function resolvePluginSelector(selector: string, plugins: PluginMetadata[]): PluginMetadata {
  const normalized = selector.trim();
  const exact = plugins.find((plugin) => plugin.id === normalized);
  if (exact) return exact;

  const nameMatches = plugins.filter((plugin) => plugin.name === normalized);
  if (nameMatches.length === 1 && nameMatches[0]) return nameMatches[0];
  if (nameMatches.length > 1) {
    throw new Error(`Plugin name is ambiguous, use full plugin id: ${normalized}`);
  }
  throw new Error(`Plugin not found: ${normalized}`);
}

function toMarketplaceSummaryData(
  record: KnownMarketplaceRecord,
  featured?: string[],
  pluginCount?: number,
): NibiMarketplaceSummaryData {
  return {
    id: record.id,
    name: record.name,
    source: record.source as unknown as Record<string, unknown>,
    ...(record.description ? { description: record.description } : {}),
    ...(record.lastUpdated ? { lastUpdated: record.lastUpdated } : {}),
    pluginCount: pluginCount ?? record.pluginCount,
    isOfficial: isOfficialMarketplaceId(record.id),
    ...(record.lastRefreshFailure
      ? {
          refreshFailure: {
            code: record.lastRefreshFailure.code,
            failedAt: record.lastRefreshFailure.failedAt,
            message: record.lastRefreshFailure.message,
          },
        }
      : {}),
    ...(featured && featured.length > 0 ? { featured } : {}),
  };
}

function toAvailablePluginData(
  entry: PluginMarketplaceEntry,
  marketplace: string,
  installedIds: ReadonlySet<string>,
): NibiAvailablePluginData {
  const id = `${entry.name}@${marketplace}`;
  return {
    id,
    name: entry.name,
    marketplace,
    ...(entry.description ? { description: entry.description } : {}),
    ...(entry.version ? { version: entry.version } : {}),
    installed: installedIds.has(id),
    componentTypes: inferComponentTypes(entry.raw),
    ...(entry.paid ? { paid: true } : {}),
    ...(entry.listing ? { listing: entry.listing } : {}),
  };
}

const HAS_URL_SCHEME = /^[A-Za-z][A-Za-z\d+.-]*:/u;

/**
 * 目录条目的 icon 允许写相对路径（`icons/x.png`）或根路径（`/icons/x.png`），
 * 按清单自身 URL 解析成绝对地址后 UI 的 <img> 才能加载。
 *
 * 只对 url 源生效：git/github/file 源没有稳定的可访问 base，猜一个 raw 地址反而会
 * 把错误 URL 暴露给渲染进程；这类条目保留原值，由 UI 的确定性字母头像兜底。
 */
function resolveEntryListingIcon(
  entry: PluginMarketplaceEntry,
  source: MarketplaceSource,
): PluginMarketplaceEntry {
  const icon = entry.listing?.icon?.trim();
  if (!icon || !entry.listing || HAS_URL_SCHEME.test(icon)) return entry;
  const manifestUrl = source.source === "url" ? source.url : undefined;
  if (!manifestUrl) return entry;
  try {
    const resolved = new URL(icon, manifestUrl).toString();
    return resolved === entry.listing.icon
      ? entry
      : { ...entry, listing: { ...entry.listing, icon: resolved } };
  } catch {
    return entry;
  }
}

function toInstalledPluginData(
  record: InstalledPluginRecord,
  enabled: boolean,
  loaded?: PluginMetadata,
): NibiInstalledPluginData {
  return {
    id: record.id,
    name: record.name,
    marketplace: record.marketplace,
    ...((loaded?.description ?? undefined) ? { description: loaded?.description } : {}),
    version: loaded?.version ?? record.version,
    enabled,
    scope: record.scope,
    installPath: record.installPath,
    installedAt: record.installedAt,
    componentTypes: loaded ? inferComponentTypesFromMetadata(loaded) : undefined,
    ...(loaded ? { hookDetails: loaded.hookDetails } : {}),
  };
}

function inferComponentTypes(raw: Record<string, unknown>): string[] {
  const types: string[] = [];
  if ("agents" in raw) types.push("agent");
  if ("commands" in raw) types.push("command");
  if ("skills" in raw) types.push("skill");
  if ("hooks" in raw) types.push("hook");
  if ("mcpServers" in raw) types.push("mcp");
  if ("lspServers" in raw) types.push("lsp");
  if (Array.isArray(raw.componentTypes) && raw.componentTypes.includes("ui")) types.push("ui");
  return types;
}

function inferComponentTypesFromMetadata(plugin: PluginMetadata): string[] {
  const types: string[] = [];
  // agent 由约定目录枚举，不一定出现在 manifest；只看 manifest 会让已安装列表漏报子代理能力。
  if (plugin.components.some((group) => group.kind === "agent" && group.items.length > 0)) {
    types.push("agent");
  }
  if (
    plugin.commandRootCount > 0 ||
    plugin.components.some((group) => group.kind === "command" && group.items.length > 0)
  ) {
    types.push("command");
  }
  if (
    plugin.skillRootCount > 0 ||
    plugin.skillCount > 0 ||
    // 停用插件走 emptyComponents，按数量会漏报；权威枚举仍能给出组件名。
    plugin.components.some((group) => group.kind === "skill" && group.items.length > 0)
  ) {
    types.push("skill");
  }
  if (plugin.declaredMcpServerNames.length > 0 || plugin.mcpServerNames.length > 0) {
    types.push("mcp");
  }
  if (plugin.hookDetails.length > 0) types.push("hook");
  if (plugin.uiSurfaces?.length) types.push("ui");
  return types;
}

function resolvePluginIdForMutation(options: UninstallNibiMarketplacePluginOptions): string {
  if (options.pluginId) return options.pluginId;
  if (options.pluginName && options.marketplace) {
    return `${options.pluginName}@${options.marketplace}`;
  }
  throw new Error("pluginId or pluginName + marketplace is required");
}

function normalizePluginOptions(
  options: Record<string, unknown>,
): Record<string, string | number | boolean> {
  const result: Record<string, string | number | boolean> = {};
  for (const [key, value] of Object.entries(options)) {
    if (typeof value === "string" || typeof value === "number" || typeof value === "boolean") {
      result[key] = value;
    }
  }
  return result;
}

function normalizePluginOptionKeys(keys: string[] | undefined): string[] {
  return [...new Set((keys ?? []).map((key) => key.trim()).filter((key) => key.length > 0))];
}

function resolvePluginConfigPath(
  options: ResolveNibiPluginsOptions & { scope?: "user" | "workspace" },
  configResult: ConfigResult,
  workingDirectory: string,
): string {
  if (options.scope !== "workspace") {
    return configResult.sources.user.path;
  }

  // Workspace Plugin 配置固定落在当前 `<workspace>/.nibi/config.json`。嵌套 workspace
  // 可能同时发现仓库根与自身的配置，读取端 innermost 优先；写入端也必须锁定当前
  // workspace，不能用 project discovery 的第一个 outermost 文件。
  const workspaceConfigPath = join(workingDirectory, ".nibi", "config.json");
  const projectConfigPaths = [
    ...(options.projectConfigPath ? [options.projectConfigPath] : []),
    ...configResult.sources.project.paths,
  ];
  const existingWorkspaceConfig = projectConfigPaths.find(
    (path) =>
      normalizePluginConfigPathForComparison(path) ===
      normalizePluginConfigPathForComparison(workspaceConfigPath),
  );
  if (existingWorkspaceConfig) return existingWorkspaceConfig;
  return workspaceConfigPath;
}

function normalizePluginConfigPathForComparison(
  path: string,
  platform: NodeJS.Platform = process.platform,
): string {
  const resolvedPath = platform === "win32" ? win32.resolve(path) : resolve(path);
  return platform === "win32" ? resolvedPath.replaceAll("\\", "/").toLowerCase() : resolvedPath;
}

export function isWorkspacePluginConfigPath(
  path: string,
  platform: NodeJS.Platform = process.platform,
): boolean {
  if (platform === "win32") {
    return (
      win32.basename(path).toLowerCase() === "config.json" &&
      win32.basename(win32.dirname(path)).toLowerCase() === ".nibi"
    );
  }
  return basename(path) === "config.json" && basename(dirname(path)) === ".nibi";
}

export function resolveMarketplaceRefreshTargetIds(input: {
  declaredIds: Iterable<string>;
  knownIds: Iterable<string>;
  marketplace?: string;
}): string[] {
  if (input.marketplace) return [input.marketplace];
  // refresh-all 只刷新已经物化的 Host known records；项目声明必须逐个显式物化，
  // 避免一次全量刷新把任意 Workspace 声明写进全局 marketplace 状态。
  return [...new Set(input.knownIds)];
}

function createMarketplaceSourceRepointDiagnostic(
  marketplaceId: string,
): PluginLoadOutcome["diagnostics"][number] {
  return {
    code: "plugin_marketplace_invalid",
    message:
      `Workspace marketplace declaration "${marketplaceId}" conflicts with an existing Host source. ` +
      "Remove the existing marketplace or use a different marketplace id before materializing it.",
    pluginId: marketplaceId,
    severity: "error",
  };
}

function createReservedMarketplaceDeclarationDiagnostic(
  marketplaceId: string,
): PluginLoadOutcome["diagnostics"][number] {
  return {
    code: "plugin_marketplace_declaration_reserved",
    message:
      `Workspace marketplace declaration "${marketplaceId}" uses a reserved official id and was ignored. ` +
      "Use a different marketplace id for project declarations.",
    pluginId: marketplaceId,
    severity: "warning",
  };
}

class MarketplaceSourceRepointError extends Error {}

function toPluginDiagnostic(diagnostic: {
  code: string;
  message: string;
  pluginId?: string;
  severity: "warning" | "error";
}): PluginLoadOutcome["diagnostics"][number] {
  return {
    code: diagnostic.code as PluginLoadOutcome["diagnostics"][number]["code"],
    message: diagnostic.message,
    ...(diagnostic.pluginId ? { pluginId: diagnostic.pluginId } : {}),
    severity: diagnostic.severity,
  };
}

function toMarketplaceInstallDiagnostic(
  error: unknown,
  pluginId: string,
): PluginLoadOutcome["diagnostics"][number] {
  const message = error instanceof Error ? error.message : String(error);
  if (error instanceof PaidPluginMembershipError) {
    // 收费件被门禁拦下：这是业务答案，不是源坏了——UI 据此引导开通会员。
    return toPluginDiagnostic({
      code: "plugin_membership_required",
      message,
      pluginId,
      severity: "error",
    });
  }
  if (error instanceof MarketplaceSourceRepointError) {
    return toPluginDiagnostic({
      code: "plugin_marketplace_invalid",
      message,
      pluginId,
      severity: "error",
    });
  }
  const sourceCode = getPluginSourceDiagnosticCode(error);
  if (sourceCode) {
    return toPluginDiagnostic({
      code: sourceCode,
      message,
      pluginId,
      severity: "error",
    });
  }
  if (message.startsWith("Plugin not found:")) {
    return toPluginDiagnostic({
      code: "plugin_not_found",
      message,
      pluginId,
      severity: "error",
    });
  }
  if (message.includes("Cross-marketplace dependency")) {
    return toPluginDiagnostic({
      code: "plugin_dependency_cross_marketplace",
      message,
      pluginId,
      severity: "error",
    });
  }
  if (message.includes("dependency cycle")) {
    return toPluginDiagnostic({
      code: "plugin_dependency_cycle",
      message,
      pluginId,
      severity: "error",
    });
  }
  if (
    message.includes("Dependency not found") ||
    message.includes("Marketplace not found for dependency")
  ) {
    return toPluginDiagnostic({
      code: "plugin_dependency_missing",
      message,
      pluginId,
      severity: "error",
    });
  }
  if (message.includes("source is recognized but not supported")) {
    return toPluginDiagnostic({
      code: "plugin_marketplace_source_unsupported",
      message,
      pluginId,
      severity: "error",
    });
  }
  return toPluginDiagnostic({
    code: "plugin_marketplace_invalid",
    message,
    pluginId,
    severity: "error",
  });
}

function toMarketplaceRefreshDiagnostic(
  error: unknown,
  marketplaceId: string,
): PluginLoadOutcome["diagnostics"][number] {
  const message = error instanceof Error ? error.message : String(error);
  return toPluginDiagnostic({
    code: getPluginSourceDiagnosticCode(error) ?? "plugin_marketplace_invalid",
    message,
    pluginId: marketplaceId,
    severity: "error",
  });
}

// ── NIBI Extension 宿主（T1 共享进程 / T2 社区进程 / T3 本地单插件进程） ─────

export interface PluginExtensionHostHandlers {
  /** 插件归属随能力调用一起下发：宿主按 id 定位窗口/工作区，扩展不能伪造别的插件。 */
  showNotification?: (input: {
    body?: string;
    pluginId: string;
    title: string;
  }) => Promise<void> | void;
  openView?: (input: { pluginId: string; surfaceId: string }) => Promise<void> | void;
  /** App 侧会话读取；缺省时 `nibi.sessions.read` 返回 capability_unavailable。 */
  readSessions?: (input: { limit?: number }) => Promise<unknown> | unknown;
}

export interface ActivatePluginExtensionsOptions {
  handlers?: PluginExtensionHostHandlers;
  logger?: Logger;
  plugins: readonly PluginMetadata[];
  storageRoot: string;
  workspacePath: string;
}

export interface PluginExtensionHost {
  dispose: () => Promise<void>;
}

interface ExtensionCapabilityMessage {
  capability: string;
  id: number;
  params?: Record<string, unknown>;
  pluginId: string;
  type: "capability";
}

interface ExtensionProcessState {
  child: ChildProcessWithoutNullStreams;
  pendingActivations: Map<
    string,
    { reject: (error: Error) => void; resolve: () => void; timer: NodeJS.Timeout }
  >;
  tier: "T1" | "T2" | "T3";
}

const EXTENSION_ACTIVATION_TIMEOUT_MS = 15_000;
const EXTENSION_CAPABILITY_TIMEOUT_MS = 30_000;
const EXTENSION_MAX_FILE_BYTES = 1_048_576;

/**
 * 子进程脚本（CommonJS）。协议是逐行 JSON：
 * parent → child：activate / deactivate / capabilityResult
 * child → parent：activated / activationError / capability / log
 *
 * 插件自己的 stdout 与 console 都转成 log，避免污染协议。
 */
const PLUGIN_EXTENSION_CHILD_SCRIPT = String.raw`
const { createInterface } = require("node:readline");
const { pathToFileURL } = require("node:url");
const util = require("node:util");
const writeRaw = process.stdout.write.bind(process.stdout);
const send = (message) => writeRaw(JSON.stringify(message) + "\n");
process.stdout.write = (chunk) => {
  send({ type: "log", level: "info", message: String(chunk) });
  return true;
};
for (const level of ["log", "info", "warn", "error", "debug"]) {
  console[level] = (...args) => send({ type: "log", level, message: util.format(...args) });
}
let nextRequestId = 1;
const pending = new Map();
const active = new Map();
function request(pluginId, capability, params) {
  const id = nextRequestId++;
  send({ type: "capability", id, pluginId, capability, params });
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
  });
}
function createContext(pluginId, info) {
  const plugin = Object.freeze({
    id: pluginId,
    name: info.name,
    version: info.version,
  });
  const nibi = Object.freeze({
    plugin,
    log: (level, message) =>
      send({ type: "log", level: String(level), message: String(message) }),
    sessions: Object.freeze({
      read: (params = {}) => request(pluginId, "nibi.sessions.read", params),
    }),
    workspace: Object.freeze({
      readFile: (path, maxBytes) =>
        request(pluginId, "nibi.workspace.files.read", { path, maxBytes }),
    }),
    ui: Object.freeze({
      openView: (surfaceId) => request(pluginId, "nibi.ui.view", { surfaceId }),
    }),
    settings: Object.freeze({
      get: () => request(pluginId, "nibi.settings.own", { op: "get" }),
      set: (patch) => request(pluginId, "nibi.settings.own", { op: "set", patch }),
    }),
    notifications: Object.freeze({
      show: (input) => request(pluginId, "nibi.notifications.show", input),
    }),
  });
  return Object.freeze({
    plugin,
    nibi,
    rootPath: info.rootPath,
    dataDir: info.dataDir,
  });
}
async function activate(message) {
  try {
    const url = pathToFileURL(message.entry).href + "?v=" + Date.now();
    const module = await import(url);
    const context = createContext(message.pluginId, message);
    if (typeof module.activate === "function") await module.activate(context);
    active.set(message.pluginId, {
      deactivate: typeof module.deactivate === "function" ? module.deactivate : null,
    });
    send({ type: "activated", pluginId: message.pluginId });
  } catch (error) {
    send({
      type: "activationError",
      pluginId: message.pluginId,
      error: String(error && error.stack ? error.stack : error),
    });
  }
}
async function deactivate(pluginId) {
  const entry = active.get(pluginId);
  active.delete(pluginId);
  try {
    if (entry && entry.deactivate) await entry.deactivate();
    send({ type: "deactivated", pluginId });
  } catch (error) {
    send({ type: "log", level: "warn", message: String(error) });
    send({ type: "deactivated", pluginId });
  }
}
const lines = createInterface({ input: process.stdin });
lines.on("line", (line) => {
  if (!line.trim()) return;
  let message;
  try {
    message = JSON.parse(line);
  } catch (error) {
    send({ type: "log", level: "error", message: "Invalid host message" });
    return;
  }
  if (message.type === "activate") void activate(message);
  else if (message.type === "deactivate") void deactivate(message.pluginId);
  else if (message.type === "capabilityResult") {
    const waiter = pending.get(message.id);
    if (!waiter) return;
    pending.delete(message.id);
    if (message.ok) waiter.resolve(message.value);
    else waiter.reject(new Error(message.error || "Capability denied"));
  } else if (message.type === "shutdown") {
    void Promise.all([...active.keys()].map((id) => deactivate(id))).then(() => process.exit(0));
  }
});
send({ type: "ready" });
`;

function isPluginExtensionRuntime(
  plugin: PluginMetadata,
): plugin is PluginMetadata & { runtime: NonNullable<PluginMetadata["runtime"]> } {
  // codeBlockedReason = 发现层判定「这段代码不能跑」（原生模块 ABI/未声明 native）。
  // 这里必须一起拦：只靠发现层不注入 runtime 不够，扩展宿主是独立入口，
  // 漏一处就等于绕过原生模块门禁。声明式组件不受影响。
  return plugin.enabled && plugin.runtime !== undefined && plugin.codeBlockedReason === undefined;
}

function extensionTier(plugin: PluginMetadata): "T1" | "T2" | "T3" {
  if (plugin.trust === "builtin" || plugin.trust === "official") return "T1";
  if (plugin.trust === "community") return "T2";
  return "T3";
}

function extensionEntryPath(plugin: PluginMetadata): string | null {
  if (!plugin.runtime) return null;
  const entry = resolve(plugin.rootPath, plugin.runtime.entry);
  const relativeEntry = relative(plugin.rootPath, entry);
  if (!relativeEntry || relativeEntry.startsWith(`..${sep}`) || isAbsolute(relativeEntry)) {
    return null;
  }
  return entry;
}

function extensionPermissionArgs(
  roots: readonly string[],
  dataPaths: readonly string[],
): string[] {
  // Node permission model 在 Electron 里不保证可用；不可用时只做进程隔离 + 内存上限，
  // 不能假装已经限制文件系统。
  if (process.versions.electron || !process.allowedNodeEnvironmentFlags.has("--permission")) {
    return [];
  }
  return [
    "--permission",
    ...roots.map((root) => `--allow-fs-read=${canonicalPermissionPath(root)}`),
    ...dataPaths.flatMap((path) => {
      const canonical = canonicalPermissionPath(path);
      return [`--allow-fs-read=${canonical}`, `--allow-fs-write=${canonical}`];
    }),
  ];
}

// macOS 的 /tmp、/var 是符号链接；Node 权限模型对符号链接的 import 校验很严格，
// 只允许叶子路径或只允许 realpath 都可能 ERR_ACCESS_DENIED。宿主传给子进程的
// entry/rootPath/dataDir 与白名单统一用 realpath，彻底绕开符号链接段。
function canonicalPermissionPath(path: string): string {
  try {
    return realpathSync(path);
  } catch {
    return path;
  }
}

function extensionSpawnEnv(): NodeJS.ProcessEnv {
  return {
    ...process.env,
    ...(process.versions.electron ? { ELECTRON_RUN_AS_NODE: "1" } : {}),
  };
}

function toErrorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export async function activatePluginExtensions(
  options: ActivatePluginExtensionsOptions,
): Promise<PluginExtensionHost> {
  const runtimePlugins = options.plugins.filter(isPluginExtensionRuntime);
  if (runtimePlugins.length === 0) {
    return { dispose: async () => undefined };
  }
  const producers: ExtensionProcessState[] = [];
  const pluginsById = new Map(runtimePlugins.map((plugin) => [plugin.id, plugin]));
  const notificationTimes = new Map<string, number[]>();

  const denyCapability = (
    plugin: PluginMetadata,
    capability: string,
    reason: string,
  ): never => {
    appendPluginAuditEvent(options.storageRoot, {
      at: new Date().toISOString(),
      capability,
      pluginId: plugin.id,
      type: "capability_denied",
      ...(plugin.version ? { version: plugin.version } : {}),
    });
    throw new Error(reason);
  };

  const readWorkspaceFile = async (
    plugin: PluginMetadata,
    params: Record<string, unknown>,
  ): Promise<unknown> => {
    const requested = typeof params.path === "string" ? params.path : "";
    const resolved = resolve(options.workspacePath, requested);
    const relativePath = relative(options.workspacePath, resolved);
    if (!requested || isAbsolute(requested) || relativePath.startsWith(`..${sep}`)) {
      denyCapability(plugin, "nibi.workspace.files.read", "Path escapes workspace roots");
    }
    const segments = resolved.split(/[\\/]/u);
    const name = segments.at(-1) ?? "";
    if (
      segments.includes(".ssh") ||
      segments.includes(".aws") ||
      segments.includes(".nibi") ||
      /^\.env(?:\.|$)/u.test(name) ||
      /\.(?:pem|key)$/iu.test(name) ||
      (segments.includes(".git") && name === "config")
    ) {
      denyCapability(plugin, "nibi.workspace.files.read", "Sensitive file is not readable");
    }
    const info = await stat(resolved);
    if (!info.isFile()) throw new Error("Requested path is not a file");
    const maxBytes =
      typeof params.maxBytes === "number" && params.maxBytes > 0
        ? Math.min(Math.floor(params.maxBytes), EXTENSION_MAX_FILE_BYTES)
        : EXTENSION_MAX_FILE_BYTES;
    const content = await readFile(resolved);
    return {
      content: content.subarray(0, maxBytes).toString("utf8"),
      size: content.byteLength,
      truncated: content.byteLength > maxBytes,
    };
  };

  const pluginSettingsPath = (plugin: PluginMetadata): string =>
    join(plugin.dataPath, "settings.json");

  const readPluginSettings = async (
    plugin: PluginMetadata,
  ): Promise<Record<string, unknown>> => {
    try {
      const parsed = JSON.parse(await readFile(pluginSettingsPath(plugin), "utf8")) as unknown;
      return typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)
        ? (parsed as Record<string, unknown>)
        : {};
    } catch {
      return {};
    }
  };

  const handleCapability = async (
    pluginId: string,
    capability: string,
    params: Record<string, unknown> | undefined,
  ): Promise<unknown> => {
    const plugin = pluginsById.get(pluginId);
    if (!plugin) throw new Error("Unknown plugin");
    const granted = plugin.capabilities.granted.some((grant) => grant.id === capability);
    if (!granted) denyCapability(plugin, capability, "Capability is not granted");
    const startedAt = Date.now();
    try {
      let value: unknown;
      if (capability === "nibi.sessions.read") {
        if (!options.handlers?.readSessions) throw new Error("capability_unavailable");
        value = await options.handlers.readSessions({
          ...(typeof params?.limit === "number" ? { limit: params.limit } : {}),
        });
      } else if (capability === "nibi.workspace.files.read") {
        value = await readWorkspaceFile(plugin, params ?? {});
      } else if (capability === "nibi.ui.view") {
        if (!options.handlers?.openView) throw new Error("capability_unavailable");
        const surfaceId = typeof params?.surfaceId === "string" ? params.surfaceId.trim() : "";
        if (!surfaceId) throw new Error("invalid_params");
        await options.handlers.openView({ pluginId, surfaceId });
        value = null;
      } else if (capability === "nibi.settings.own") {
        if (params?.op === "set") {
          const patch =
            typeof params.patch === "object" && params.patch !== null && !Array.isArray(params.patch)
              ? (params.patch as Record<string, unknown>)
              : {};
          const current = await readPluginSettings(plugin);
          const next = { ...current, ...patch };
          ensurePluginDataDir(plugin.dataPath);
          await writeFile(pluginSettingsPath(plugin), `${JSON.stringify(next, null, 2)}\n`, "utf8");
          value = next;
        } else {
          value = await readPluginSettings(plugin);
        }
      } else if (capability === "nibi.notifications.show") {
        const now = Date.now();
        const dayAgo = now - 24 * 60 * 60 * 1000;
        const times = (notificationTimes.get(pluginId) ?? []).filter((time) => time > dayAgo);
        const lastMinute = times.filter((time) => time > now - 60_000).length;
        if (lastMinute >= 1 || times.length >= 20) throw new Error("rate_limited");
        times.push(now);
        notificationTimes.set(pluginId, times);
        const title = typeof params?.title === "string" ? params.title.trim() : "";
        if (!title) throw new Error("invalid_params");
        const body = typeof params?.body === "string" ? params.body : undefined;
        if (options.handlers?.showNotification) {
          await options.handlers.showNotification({
            pluginId,
            title,
            ...(body ? { body } : {}),
          });
        } else {
          options.logger?.info(`[plugin:${pluginId}] ${title}${body ? `: ${body}` : ""}`);
        }
        value = null;
      } else {
        throw new Error("capability_unavailable");
      }
      appendPluginAuditEvent(options.storageRoot, {
        at: new Date().toISOString(),
        capability,
        pluginId: plugin.id,
        type: "capability_invoked",
        ...(plugin.version ? { version: plugin.version } : {}),
      });
      options.logger?.debug?.("[plugins] extension capability", {
        capability,
        durationMs: Date.now() - startedAt,
        pluginId,
      });
      return value;
    } catch (error) {
      if (toErrorMessage(error) !== "rate_limited") {
        appendPluginAuditEvent(options.storageRoot, {
          at: new Date().toISOString(),
          capability,
          pluginId: plugin.id,
          type: "capability_denied",
          ...(plugin.version ? { version: plugin.version } : {}),
        });
      }
      throw error;
    }
  };

  const spawnHost = (tier: "T1" | "T2" | "T3", plugins: PluginMetadata[]): ExtensionProcessState => {
    const roots = [
      ...new Set(plugins.map((plugin) => canonicalPermissionPath(plugin.rootPath))),
    ];
    const dataPaths = [
      ...new Set(
        plugins.map((plugin) => {
          ensurePluginDataDir(plugin.dataPath);
          return canonicalPermissionPath(plugin.dataPath);
        }),
      ),
    ];
    const args = [
      ...extensionPermissionArgs(roots, dataPaths),
      "--max-old-space-size=256",
      "-e",
      PLUGIN_EXTENSION_CHILD_SCRIPT,
    ];
    const child = spawn(process.execPath, args, {
      cwd: tier === "T3" && plugins[0] ? canonicalPermissionPath(plugins[0].rootPath) : options.workspacePath,
      env: extensionSpawnEnv(),
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
    });
    const state: ExtensionProcessState = {
      child,
      pendingActivations: new Map(),
      tier,
    };
    const lines = createInterface({ input: child.stdout });
    lines.on("line", (line) => {
      let message: Record<string, unknown>;
      try {
        message = JSON.parse(line) as Record<string, unknown>;
      } catch {
        options.logger?.warn?.(`[plugins] invalid extension output: ${line.slice(0, 200)}`);
        return;
      }
      if (message.type === "ready") return;
      if (message.type === "log") {
        const text = `[plugin:${String(message.message ?? "")}]`;
        if (message.level === "error") options.logger?.error?.(text);
        else if (message.level === "warn") options.logger?.warn?.(text);
        else options.logger?.debug?.(text);
        return;
      }
      if (message.type === "activated" || message.type === "activationError") {
        const pluginId = typeof message.pluginId === "string" ? message.pluginId : "";
        const waiter = state.pendingActivations.get(pluginId);
        if (!waiter) return;
        state.pendingActivations.delete(pluginId);
        clearTimeout(waiter.timer);
        if (message.type === "activated") waiter.resolve();
        else waiter.reject(new Error(String(message.error ?? "Plugin activation failed")));
        return;
      }
      if (message.type === "capability") {
        const capabilityMessage = message as unknown as ExtensionCapabilityMessage;
        void handleCapability(
          capabilityMessage.pluginId,
          capabilityMessage.capability,
          capabilityMessage.params,
        )
          .then((value) => {
            if (child.stdin.destroyed) return;
            child.stdin.write(
              `${JSON.stringify({
                type: "capabilityResult",
                id: capabilityMessage.id,
                ok: true,
                value,
              })}\n`,
            );
          })
          .catch((error) => {
            if (child.stdin.destroyed) return;
            child.stdin.write(
              `${JSON.stringify({
                type: "capabilityResult",
                id: capabilityMessage.id,
                ok: false,
                error: toErrorMessage(error),
              })}\n`,
            );
          });
      }
    });
    child.stderr.on("data", (chunk: Buffer) => {
      options.logger?.warn?.(`[plugins] extension stderr: ${chunk.toString("utf8").slice(0, 500)}`);
    });
    child.on("exit", (code) => {
      for (const waiter of state.pendingActivations.values()) {
        clearTimeout(waiter.timer);
        waiter.reject(new Error(`Extension host exited before activation (code ${code ?? "?"})`));
      }
      state.pendingActivations.clear();
      if (code !== 0 && code !== null) {
        options.logger?.warn?.(`[plugins] extension host exited with code ${code}`);
      }
    });
    return state;
  };

  const activateIn = async (state: ExtensionProcessState, plugin: PluginMetadata): Promise<void> => {
    const entry = extensionEntryPath(plugin);
    if (!entry) {
      options.logger?.warn?.(`[plugins] invalid runtime entry for ${plugin.id}`);
      return;
    }
    try {
      const info = await stat(entry);
      if (!info.isFile()) throw new Error("runtime entry is not a file");
    } catch (error) {
      options.logger?.warn?.(
        `[plugins] runtime entry missing for ${plugin.id}: ${toErrorMessage(error)}`,
      );
      return;
    }
    await new Promise<void>((resolveActivation, rejectActivation) => {
      const timer = setTimeout(() => {
        state.pendingActivations.delete(plugin.id);
        rejectActivation(new Error("Plugin activation timed out"));
      }, EXTENSION_ACTIVATION_TIMEOUT_MS);
      state.pendingActivations.set(plugin.id, {
        resolve: resolveActivation,
        reject: rejectActivation,
        timer,
      });
      state.child.stdin.write(
        `${JSON.stringify({
          type: "activate",
          pluginId: plugin.id,
          entry: canonicalPermissionPath(entry),
          name: plugin.name,
          version: plugin.version ?? "0.0.0",
          rootPath: canonicalPermissionPath(plugin.rootPath),
          dataDir: canonicalPermissionPath(plugin.dataPath),
        })}\n`,
      );
    }).catch((error) => {
      options.logger?.warn?.(`[plugins] failed to activate ${plugin.id}: ${toErrorMessage(error)}`);
    });
  };

  // T1 官方/内置共享一个宿主；T2 社区共享一个；T3 每个本地插件独立进程。
  const groups: Array<{ plugins: PluginMetadata[]; tier: "T1" | "T2" | "T3" }> = [];
  const byTier = new Map<string, PluginMetadata[]>();
  for (const plugin of runtimePlugins) {
    const tier = extensionTier(plugin);
    if (tier === "T3") groups.push({ plugins: [plugin], tier });
    else {
      const key = tier;
      const list = byTier.get(key) ?? [];
      list.push(plugin);
      byTier.set(key, list);
    }
  }
  for (const [tier, plugins] of byTier) {
    groups.push({ plugins, tier: tier as "T1" | "T2" });
  }
  for (const group of groups) {
    let state: ExtensionProcessState;
    try {
      state = spawnHost(group.tier, group.plugins);
    } catch (error) {
      options.logger?.error?.(
        `[plugins] failed to spawn ${group.tier} extension host: ${toErrorMessage(error)}`,
      );
      continue;
    }
    producers.push(state);
    for (const plugin of group.plugins) {
      await activateIn(state, plugin);
    }
  }

  return {
    dispose: async () => {
      await Promise.all(
        producers.map(
          (state) =>
            new Promise<void>((resolveDispose) => {
              if (state.child.exitCode !== null || state.child.killed) {
                resolveDispose();
                return;
              }
              const timer = setTimeout(() => {
                state.child.kill();
                resolveDispose();
              }, 3_000);
              state.child.once("exit", () => {
                clearTimeout(timer);
                resolveDispose();
              });
              try {
                state.child.stdin.write(`${JSON.stringify({ type: "shutdown" })}\n`);
                state.child.stdin.end();
              } catch {
                clearTimeout(timer);
                state.child.kill();
                resolveDispose();
              }
            }),
        ),
      );
    },
  };
}
