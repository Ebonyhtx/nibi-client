import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import type {
  CustomCommandRoot,
  HookConfig,
  HookMatcherConfig,
  HookPluginContext,
  PluginAcceptanceContract,
  PluginAcceptanceParseResult,
  PluginCapabilityProfile,
  PluginConfig,
  PluginDiagnostic,
  PluginDiscoverRequest,
  PluginHookDetail,
  PluginHookEventName,
  PluginLoadOutcome,
  PluginManifest,
  PluginPermission,
  PluginRuntimeDeclaration,
  PluginUiSurfaceDefinition,
  PluginMetadata,
  PluginOperationOptions,
  PluginPort,
  SkillRoot,
} from "@nibi/contracts";
import {
  HookMatcherConfigSchema,
  NIBI_INLINE_PLUGIN_MARKETPLACE,
  NIBI_OFFICIAL_PLUGIN_MARKETPLACE,
  isPluginAcceptanceUsable,
  isPluginHookEventName,
  isRunnablePluginHookEvent,
  parsePluginAcceptance,
  resolvePluginHookEventSupport,
  resolvePluginOrigin,
} from "@nibi/contracts";
import {
  createCanonicalPlugin,
  directoryExists,
  ensurePluginDataDir,
  fileExists,
  findPluginManifest,
  isMissingPath,
  isNotFoundError,
  isRecord,
  parsePathList,
  parsePluginManifest,
  pluginConsentCovers,
  pluginGrantsCover,
  pluginManifestName,
  readPluginConsents,
  readPluginGrants,
  readPluginManifestDocument,
  resolveInside,
  resolvePluginCapabilities,
  resolvePluginContentTrust,
  resolvePluginRuntime,
  resolveRequiredPluginPermissions,
  sanitizePluginId,
  sensitivePluginCapabilityGrants,
  throwIfAborted,
} from "./helpers.js";
import type { DetectedPluginManifest, ParsedPluginManifestDocument } from "./helpers.js";
import { checkPluginNativeModules, scanBundledNodeBinaries } from "./native-modules.js";
import { materializePluginViewRootSync } from "./view-root.js";
import { checkPluginRevocation } from "./plugin-revocations.js";
import { scanSkillFilesUnderRootSync } from "../skills/scan.js";
import { loadPluginMcpServerDefinitions, resolvePluginMcpServers } from "./mcp.js";
import { parsePluginUiSurfaces } from "./ui-surfaces.js";
import { listPluginHookSources } from "./hook-sources.js";
import { enumeratePluginComponents } from "./plugin-components.js";
import {
  listInstalledPluginRecords,
  normalizeAuthorValue,
  resolveInstalledPluginRoot,
} from "./marketplace.js";
import { createBuiltinPaidPluginGate } from "./paid-plugin-discovery-gate.js";
import { loadBundledOfficialPluginRootsSync } from "./official-marketplace.js";
import { trustOf } from "./workspace-plugin-declaration/index.js";
import type {
  LoadedPlugin,
  PluginAbortOptions,
  PluginCandidate,
  PluginComponents,
  PluginWorkspaceTrust,
} from "./types.js";

export {
  addMarketplace,
  applyClaudePluginIcons,
  assertMarketplaceRevisionNotRolledBack,
  describeMarketplacePlugin,
  enrichCachedClaudeMarketplaceIcons,
  ensureDefaultPluginMarketplaces,
  ensureMarketplaceManifestAvailable,
  evaluateInstalledPluginRevocation,
  getPluginDataDir,
  installMarketplacePlugin,
  listInstalledPluginRecords,
  loadInstalledPluginsStateSync,
  loadKnownMarketplacesSync,
  loadMarketplaceManifestSync,
  MARKETPLACE_SCHEMA_VERSION_MAX,
  MARKETPLACE_SCHEMA_VERSION_MIN,
  normalizeAuthorValue,
  parseEntryStoreListing,
  parsePluginIconSources,
  parseMarketplaceSourceInput,
  pruneRemovedPluginRecords,
  readPluginSourceIdentityPin,
  readPluginSourceSha,
  removeMarketplace,
  uninstallMarketplacePlugin,
  updateMarketplace,
  validateMarketplacePlugin,
  validateLocalPluginPath,
  validateMarketplaceSource,
  type DescribeMarketplacePluginResult,
  type InstalledPluginRecord,
  type KnownMarketplaceRecord,
  type MarketplacePluginDeclaration,
  type MarketplaceSource,
  type PluginComponentGroup,
  type PluginComponentItem,
  type PluginComponentKind,
  type PluginManifestDisplayMetadata,
  type PluginMarketplaceEntry,
  type PluginMarketplaceManifest,
} from "./marketplace.js";

export {
  writeBundledOfficialMarketplacePartitionSync,
  writeCdnOfficialMarketplacePartitionSync,
} from "./official-marketplace.js";

export { getPluginSourceDiagnosticCode } from "./source-errors.js";

export {
  PLUGIN_AUDIT_FILE,
  PLUGIN_AUDIT_RETENTION_DAYS,
  PLUGIN_CONSENT_FILE,
  PLUGIN_GRANTS_FILE,
  appendPluginAuditEvent,
  backfillPluginConsentHash,
  ensurePluginDataDir,
  isSensitivePluginCapability,
  pluginConsentCovers,
  pluginGrantsCover,
  prunePluginAuditEvents,
  readPluginConsents,
  readPluginGrants,
  readRecentPluginAuditEvents,
  resetPluginAuditPruneThrottleForTests,
  resolvePluginCapabilities,
  resolvePluginContentTrust,
  resolvePluginRuntime,
  resolveRequiredPluginPermissions,
  revokePluginConsent,
  revokePluginGrants,
  sensitivePluginCapabilityGrants,
  writePluginConsent,
  writePluginGrants,
  type PluginAuditEvent,
  type PluginAuditEventType,
  type PluginConsentFile,
  type PluginConsentRecord,
  type PluginContentTrustResult,
  type PluginGrantFile,
  type PluginGrantRecord,
} from "./helpers.js";

export {
  PLUGIN_PACKAGE_HASH_PREFIX,
  PluginPackageHashError,
  computePluginPackageHash,
  isPluginPackageHash,
  type ComputePluginPackageHashOptions,
} from "./package-hash.js";

export {
  PLUGIN_REVOCATIONS_FETCH_TIMEOUT_MS,
  PLUGIN_REVOCATIONS_FILE,
  PLUGIN_REVOCATIONS_REFRESH_ENV,
  PLUGIN_REVOCATIONS_REFRESH_META_FILE,
  PLUGIN_REVOCATIONS_REFRESH_TTL_MS,
  PLUGIN_REVOCATIONS_SIGNATURE_FILE,
  PLUGIN_REVOCATIONS_URL,
  checkPluginRevocation,
  evaluatePluginRevocation,
  maybeRefreshPluginRevocations,
  parsePluginRevocations,
  readPluginRevocations,
  readPluginRevocationsRefreshMeta,
  refreshPluginRevocations,
  type MaybeRefreshPluginRevocationsInput,
  type MaybeRefreshPluginRevocationsResult,
  type PluginRevocationAction,
  type PluginRevocationDocument,
  type PluginRevocationEntry,
  type PluginRevocationMatch,
  type PluginRevocationsRefreshMeta,
  type RefreshPluginRevocationsInput,
  type RefreshPluginRevocationsResult,
} from "./plugin-revocations.js";

export {
  assertPluginNativeModulesDeclared,
  assertPluginRuntimeNotBundled,
  checkPluginNativeModules,
  isPluginRootDirectory,
  PluginBundledRuntimeError,
  PluginNativeModuleInstallError,
  scanBundledNodeBinaries,
  scanPluginNativeModules,
  type NativeModuleCheckInput,
  type NativeModuleScanResult,
  type NativeModuleVerdict,
} from "./native-modules.js";

export {
  NIBI_LICENSE_DEVICE_ID_KEY,
  NIBI_LICENSE_STATE_KEY,
  NIBI_LICENSE_TOKEN_KEY,
  PaidPluginMembershipError,
  licenseCoversPlugin,
  readNibiDeviceIdSync,
  readNibiLicenseRefusalSync,
  readNibiLicenseTokenSync,
  resolvePaidPluginAccess,
  resolvePaidPluginAccessFromToken,
  verifyNibiLicenseToken,
  type PaidPluginDenyReason,
  type PaidPluginAccess,
} from "./paid-plugin-access.js";

export { createBuiltinPaidPluginGate } from "./paid-plugin-discovery-gate.js";

export {
  comparePluginUpdate,
  comparePluginVersions,
  type PluginUpdateStatus,
} from "./version-compare.js";

export {
  PLUGIN_VIEWS_DIR,
  getPluginViewRoot,
  listPluginViewRoots,
  materializePluginViewRoot,
  removePluginViewRoot,
  type MaterializePluginViewRootInput,
} from "./view-root.js";

// 工作区目录插件的声明摘要与信任准入：启动发现与设置页信任写入共用同一实现，
// 保证两处对同一插件算出同一摘要（上游 workspace-plugin-dir-trust 语义）。
export {
  computeWorkspacePluginDeclarationDigest,
  computeWorkspacePluginDeclarationDigestFromRoot,
  findWorkspacePluginManifestPath,
  trustOf,
  workspacePluginRootKey,
  type WorkspacePluginTextReader,
} from "./workspace-plugin-declaration/index.js";
export type {
  PluginWorkspaceTrust,
  WorkspacePluginDiscoveryInput,
  WorkspacePluginTrustRecord,
} from "./types.js";

const DEFAULT_VERSION = "0.0.0";
const FIRST_PLUGIN_PRIORITY = 1_000;
const PRIORITY_STEP = 10;
const UNSUPPORTED_COMPONENT_KEYS = ["channels", "lspServers", "outputStyles", "settings"] as const;

interface PluginHookInspection {
  details: PluginHookDetail[];
  events: Partial<Record<PluginHookEventName, HookMatcherConfig[]>>;
}

export interface NodePluginAdapterOptions {
  storageRoot: string;
}

export class NodePluginAdapter implements PluginPort {
  constructor(private readonly options: NodePluginAdapterOptions) {}

  async discoverPlugins(
    request: PluginDiscoverRequest,
    options?: PluginOperationOptions,
  ): Promise<PluginLoadOutcome> {
    return this.discoverPluginsSync(request, options);
  }

  discoverPluginsSync(
    request: PluginDiscoverRequest,
    options?: PluginAbortOptions,
  ): PluginLoadOutcome {
    if (!request.config.enabled) return emptyOutcome();

    const diagnostics: PluginDiagnostic[] = [];
    const dataRoot = join(request.storageRoot || this.options.storageRoot, "data");
    const pluginConsents = readPluginConsents(request.storageRoot);
    const pluginGrants = readPluginGrants(request.storageRoot);
    const candidates = this.resolveCandidates(request, diagnostics, options);
    // 未显式提供门禁时使用内置 license 门禁（fail-closed）：任何调用方都无法
    // 通过"忘记传门禁"让付费插件绕过会员校验。
    const paidGate =
      request.paidPluginGate ??
      createBuiltinPaidPluginGate({
        env: request.env,
        storageRoot: request.storageRoot,
      });
    const commandRoots: CustomCommandRoot[] = [];
    const hooks: PluginLoadOutcome["hooks"] = {};
    const mcpServers: PluginLoadOutcome["mcpServers"] = {};
    const plugins: PluginMetadata[] = [];
    const seen = new Set<string>();
    // 每个已接受插件用的目录：内置源（official）与商店安装记录（cache）常常解析到**同一个**
    // cache 目录（内置件也曾从商店装过时），那不是真重复 —— 同目录只算一份，否则管理页会挂
    // 一串 plugin_duplicate_id 警告（实测 11 个内置件全中）。
    const acceptedRoots = new Map<string, string>();
    const skillRoots: SkillRoot[] = [];
    let priority = FIRST_PLUGIN_PRIORITY;

    for (const candidate of candidates) {
      throwIfAborted(options);
      const loaded = loadPlugin(candidate, diagnostics);
      if (!loaded) continue;
      // 已安装插件（Host 自己缓存的包）优先读视图根：宿主用自己的、规范化的只读视图
      // 作为运行时输入，而不是直接读缓存目录。物化不出来（文件系统不支持链接且复制
      // 校验不过）就退回源目录并报诊断——回退后功能完整，只是少了隔离。
      if (loaded.source === "cache") {
        const viewRoot = resolveInstalledViewRoot({
          diagnostics,
          loaded,
          packageHash: candidate.packageHash,
          storageRoot: request.storageRoot,
        });
        if (viewRoot) loaded.rootPath = viewRoot;
      }
      // 内置（官方）插件被「卸载」后只在 user config 写 suppressedBuiltins 标记。这里在发现层
      // 用插件的权威 id（manifest 名 @ marketplace）过滤，不依赖缓存文件是否已被物理删除——
      // 这样即便 app 升级遗留了旧版本缓存目录、或会话内 facade 持有过时配置，被卸载的内置插件
      // 也不会被重新发现。仅作用于 official 源，inline/cache（市场安装）不受影响。
      if (loaded.source === "official" && request.config.suppressedBuiltins.includes(loaded.id)) {
        continue;
      }
      if (seen.has(loaded.id)) {
        if (acceptedRoots.get(pluginRootKey(loaded.rootPath)) === loaded.id) {
          continue;
        }
        diagnostics.push({
          code: "plugin_duplicate_id",
          message: `Duplicate plugin ignored: ${loaded.id}`,
          path: loaded.rootPath,
          pluginId: loaded.id,
          severity: "warning",
        });
        continue;
      }
      seen.add(loaded.id);
      acceptedRoots.set(pluginRootKey(loaded.rootPath), loaded.id);
      warnUnsupportedComponents(loaded, diagnostics);

      // candidate.defaultEnabled 在 candidate 构造时无法访问 plugin id,
      // 这里再叠加 bootstrap 提供的 "默认开" 名单 (按 `<name>@<marketplace>` 匹配)。
      const candidateDefaultEnabled =
        candidate.defaultEnabled ||
        (request.officialPluginsEnabledByDefault?.has(loaded.id) ?? false);
      // 待信任的工作区目录插件强制停用（目录插件默认不加载，用户在设置页逐个信任后
      // 才在新会话生效）：不解析 Hook、MCP、技能、命令（emptyComponents 路径），后续
      // 付费/同意门禁也不再触发。已信任插件在本次发现里重新计算摘要——声明变了
      // （例如 git pull 拉到新版本）就回到 pending；只改脚本/技能正文不影响摘要。
      // 摘要与 manifest 读自同一批发现材料（发现全程同步，无 await 边界）。
      const workspaceTrust = trustOf(request.workspacePlugins, candidate, loaded);
      // 付费门禁在发现层执行（默认内置 license 门禁）：被拒插件按未启用处理，
      // 其 mcp/hooks/skill/command 能力根全部不进入发现结果——这是运行时门禁，
      // 商店里的"已停用"必须与它一致。
      const configuredEnabled =
        workspaceTrust?.state !== "pending" &&
        resolveEnabled(
          request.config,
          loaded.id,
          candidateDefaultEnabled,
        );
      let enabled = configuredEnabled;
      let blockedReason: { code: PluginDiagnostic["code"]; message: string } | undefined;
      // 撤销名单是最外层的安全决定：命中 block 时不论用户怎么配置都不加载，
      // 也不能被本地信任覆盖（计划 §7.4「撤销不可被用户覆盖」）。
      const revocation = checkPluginRevocation({
        pluginId: loaded.id,
        storageRoot: request.storageRoot,
        ...(candidate.packageHash
          ? { sha256: candidate.packageHash.replace(/^sha256:/u, "") }
          : {}),
        ...(loaded.manifest.version ? { version: loaded.manifest.version } : {}),
      });
      if (revocation?.action === "block") {
        enabled = false;
        blockedReason = {
          code: "plugin_revoked",
          message: revocation.reason
            ? `Plugin has been revoked: ${revocation.reason}`
            : "Plugin has been revoked",
        };
        diagnostics.push({
          ...blockedReason,
          path: loaded.manifestPath,
          pluginId: loaded.id,
          severity: "error",
        });
      } else if (revocation?.action === "warn") {
        // 续用但要让用户/日志知道：发布链用它表达「已知问题但仍可用」。
        // 用独立的 code：plugin_revoked 在 UI 里等同于「已停用」，warn 必须不触发它。
        diagnostics.push({
          code: "plugin_revocation_warning",
          message: revocation.reason
            ? `Plugin is flagged by the revocation list: ${revocation.reason}`
            : "Plugin is flagged by the revocation list",
          path: loaded.manifestPath,
          pluginId: loaded.id,
          severity: "warning",
        });
      }
      if (configuredEnabled && !blockedReason) {
        const gate = paidGate({
          id: loaded.id,
          marketplace: candidate.marketplace,
          name: loaded.manifest.name,
        });
        if (!gate.allowed) {
          enabled = false;
          blockedReason = {
            code: gate.code ?? "plugin_membership_required",
            message: gate.message ?? "Plugin requires an active NIBI membership",
          };
          diagnostics.push({
            ...blockedReason,
            path: loaded.manifestPath,
            pluginId: loaded.id,
            severity: "error",
          });
        }
      }
      // 原生模块门禁：挡的是**代码面**（扩展代码、MCP server、hooks），声明式组件照常可用（计划 §8.4）。
      // 不能只看 `loaded.runtime`：只有 MCP/hook 的包同样会起子进程加载 `.node`，
      // 漏扫会让 ABI 不匹配在运行时炸成底层 NODE_MODULE_VERSION 错误。
      let codeBlockedReason: { code: PluginDiagnostic["code"]; message: string } | undefined;
      const declaresCodeSurface =
        loaded.runtime !== undefined ||
        Object.keys(loaded.manifest.mcpServers ?? {}).length > 0 ||
        loaded.manifest.hooks !== undefined ||
        existsSync(join(loaded.rootPath, "mcp.json")) ||
        existsSync(join(loaded.rootPath, ".mcp.json"));
      if (!blockedReason && declaresCodeSurface) {
        const nativeVerdict = checkPluginNativeModules({
          rootPath: loaded.rootPath,
          runtime: loaded.runtime,
        });
        if (nativeVerdict.status === "undeclared") {
          codeBlockedReason = {
            code: "plugin_native_module_blocked",
            message: `Plugin ships native modules without declaring runtime.native: ${nativeVerdict.files
              .slice(0, 3)
              .join(", ")}`,
          };
        } else if (
          nativeVerdict.status === "platform_unsupported" ||
          nativeVerdict.status === "abi_unsupported"
        ) {
          codeBlockedReason = {
            code: "plugin_runtime_abi_mismatch",
            message:
              nativeVerdict.status === "platform_unsupported"
                ? `Plugin native modules do not support this platform (${nativeVerdict.platform})`
                : nativeVerdict.reason,
          };
        }
        if (codeBlockedReason) {
          diagnostics.push({
            ...codeBlockedReason,
            path: loaded.manifestPath,
            pluginId: loaded.id,
            severity: "error",
          });
        }
      }
      // 官方/内置插件自带 Node 运行时：计划 §8.5 禁止。已经装好的包只挡代码面，
      // 声明式组件仍可用；新安装由 assertPluginRuntimeNotBundled 在安装期直接拒绝。
      if (
        codeBlockedReason === undefined &&
        (loaded.canonical.trust === "builtin" || loaded.canonical.trust === "official")
      ) {
        const bundledNode = scanBundledNodeBinaries(loaded.rootPath);
        if (bundledNode.length > 0) {
          codeBlockedReason = {
            code: "plugin_bundled_runtime_forbidden",
            message: `Official and built-in plugins must not bundle a Node runtime: ${bundledNode.join(", ")}`,
          };
          diagnostics.push({
            ...codeBlockedReason,
            path: loaded.manifestPath,
            pluginId: loaded.id,
            severity: "error",
          });
        }
      }
      const dataPath = join(dataRoot, sanitizePluginId(loaded.id));
      // 只从启用后解析出的 component.mcpServers 生成 mcpServerNames，
      // 未启用插件的内置 MCP 就会在管理页完全不可见。这里先读取声明名给 UI 只读展示，
      // 实际 runtime 注入仍只使用 enabled 分支解析出的 component.mcpServers。
      const mcpServerDefinitions = loadPluginMcpServerDefinitions({ diagnostics, loaded });
      const hooksRunnable = canRunPluginHooks(loaded);
      const hookInspection = inspectPluginHooks({
        dataPath,
        diagnostics,
        loaded,
        runnable: hooksRunnable,
      });
      const declaredMcpServerNames = Object.keys(mcpServerDefinitions);
      const adapterId = loaded.canonical.adapter.adapterId;
      const hasCode = Boolean(
        loaded.runtime && (adapterId === "native" || adapterId === "agent-plugins"),
      );
      const requiredPermissions = resolveRequiredPluginPermissions(loaded.manifest, {
        // 只有真正会注入 runtime 的事件才算要执行子进程；enum-only 详情不算。
        // 代码面被原生模块门禁挡住时，不再为它要求 code/network/process 同意。
        hasCode: hasCode && codeBlockedReason === undefined,
        hasHooks:
          codeBlockedReason === undefined && Object.keys(hookInspection.events).length > 0,
        hasMcp: codeBlockedReason === undefined && declaredMcpServerNames.length > 0,
        trust: loaded.canonical.trust,
      });
      const capabilityResult = resolvePluginCapabilities(
        loaded.manifest,
        loaded.canonical.trust,
      );
      if (enabled && capabilityResult.problems.length > 0) {
        enabled = false;
        for (const problem of capabilityResult.problems) {
          diagnostics.push({
            code: "plugin_capability_unsupported",
            message: problem,
            path: loaded.manifestPath,
            pluginId: loaded.id,
            severity: "error",
          });
        }
      }
      const sensitiveCapabilities = sensitivePluginCapabilityGrants(capabilityResult.profile);
      const capabilityCovered = pluginGrantsCover(
        pluginGrants.plugins[loaded.id],
        loaded.manifest.version ?? DEFAULT_VERSION,
        sensitiveCapabilities,
      );
      if (
        enabled &&
        (loaded.canonical.trust === "community" || loaded.canonical.trust === "local") &&
        sensitiveCapabilities.length > 0 &&
        !capabilityCovered
      ) {
        enabled = false;
        diagnostics.push({
          code: "plugin_capability_consent_required",
          message: `Plugin requires capability consent: ${sensitiveCapabilities
            .map((grant) => grant.id)
            .join(", ")}`,
          path: loaded.manifestPath,
          pluginId: loaded.id,
          severity: "warning",
        });
      }
      const capabilityProfile: PluginCapabilityProfile = {
        granted:
          loaded.canonical.trust === "builtin" ||
          loaded.canonical.trust === "official" ||
          capabilityCovered
            ? capabilityResult.profile.requested
            : capabilityResult.profile.requested.filter(
                (grant) => !sensitiveCapabilities.some((wanted) => wanted.id === grant.id),
              ),
        requested: capabilityResult.profile.requested,
      };
      // 社区/本地插件的 hooks 与 MCP 会启动子进程，必须逐版本显式同意；
      // builtin/official 沿用签名/内置信任，不要求用户再点一次。
      //
      // 缓存安装件还要把同意绑定到**包 hash**（计划 §7.5 的等价实现）：同版本原地换内容
      // 在 consent 只比版本/权限时是看不出来的。目录扫描的本地插件（inline）没有安装记录、
      // 也就没有 hash——它们由本地信任覆盖，仍按版本/权限判断，不因此拦死开发流程。
      if (
        enabled &&
        (loaded.canonical.trust === "community" || loaded.canonical.trust === "local") &&
        requiredPermissions.length > 0
      ) {
        const pluginVersion = loaded.manifest.version ?? DEFAULT_VERSION;
        const contentTrust = candidate.packageHash
          ? resolvePluginContentTrust({
              packageHash: candidate.packageHash,
              pluginId: loaded.id,
              record: pluginConsents.plugins[loaded.id],
              requiredPermissions,
              requireHashBound: true,
              storageRoot: request.storageRoot,
              version: pluginVersion,
            })
          : pluginConsentCovers(
                pluginConsents.plugins[loaded.id],
                pluginVersion,
                requiredPermissions,
              )
            ? { allowed: true as const }
            : { allowed: false as const, reason: "consent_missing" as const };
        if (!contentTrust.allowed) {
          enabled = false;
          const message =
            contentTrust.reason === "hash_mismatch"
              ? "Plugin content changed since consent was granted; re-approve to run the new code"
              : contentTrust.reason === "hash_missing"
                ? "Plugin code is not bound to a package hash; re-approve to establish trust"
                : `Plugin requires permission consent: ${requiredPermissions.join(", ")}`;
          diagnostics.push({
            code:
              contentTrust.reason === "hash_mismatch"
                ? "plugin_package_hash_mismatch"
                : contentTrust.reason === "hash_missing"
                  ? "plugin_trust_required"
                  : "plugin_consent_required",
            message,
            path: loaded.manifestPath,
            pluginId: loaded.id,
            severity: "warning",
          });
        }
      }
      const component = enabled
        ? resolveEnabledComponents({
            dataPath,
            diagnostics,
            env: request.env ?? {},
            hookEvents:
              hooksRunnable && codeBlockedReason === undefined ? hookInspection.events : {},
            hookDetails: hookInspection.details,
            loaded,
            // 代码面被原生模块门禁挡住：不注入 MCP（它同样是会加载 .node 的子进程）。
            mcpServerDefinitions: codeBlockedReason === undefined ? mcpServerDefinitions : {},
            options: request.config.options[loaded.id] ?? {},
            priority,
            workingDirectory: request.workingDirectory,
          })
        : emptyComponents(hookInspection.details);
      priority += PRIORITY_STEP;

      Object.assign(mcpServers, component.mcpServers);
      mergeHookEvents(hooks, component.hooks);
      skillRoots.push(...component.skillRoots);
      commandRoots.push(...component.commandRoots);
      plugins.push(
        createPluginMetadata(
          loaded,
          component,
          dataPath,
          enabled,
          declaredMcpServerNames,
          request.config.options[loaded.id] ?? {},
          // 插件 UI 面板入口（A5）：与启用态无关地解析，禁用插件的入口由 listUiSurfaces 过滤。
          parsePluginUiSurfaces({ loaded, declaredMcpServerNames, diagnostics }),
          requiredPermissions,
          capabilityProfile,
          loaded.runtime,
          {
            blockedReason,
            codeBlockedReason,
            packageHash: candidate.packageHash,
            // 信任判定随元数据下发：UI 据此展示待信任徽标与信任入口，信任后新会话生效。
            workspaceTrust,
          },
        ),
      );
    }

    return pruneCapabilityLeakForDisabledPlugins({
      commandRoots,
      diagnostics,
      hooks,
      mcpServers,
      plugins,
      skillRoots,
    });
  }

  private resolveCandidates(
    request: Pick<
      PluginDiscoverRequest,
      "config" | "officialPluginRoots" | "storageRoot" | "workspacePlugins"
    >,
    diagnostics: PluginDiagnostic[],
    options?: PluginAbortOptions,
  ): PluginCandidate[] {
    const candidates: PluginCandidate[] = [];
    // 工作区层 plugins.dirs 的根集合（规范化比较）：命中者带 workspace 标记，
    // 走声明信任准入；用户层 dirs 与其他来源直接纳纳，不受目录信任约束。
    const workspaceRoots = new Set(
      (request.workspacePlugins?.roots ?? []).map(
        (rootPath) => pluginRootKey(resolve(rootPath)),
      ),
    );
    for (const rootPath of request.config.dirs) {
      const resolvedRoot = resolve(rootPath);
      candidates.push({
        defaultEnabled: true,
        marketplace: NIBI_INLINE_PLUGIN_MARKETPLACE,
        rootPath: resolvedRoot,
        source: "inline",
        trust: "local",
        ...(workspaceRoots.has(pluginRootKey(resolvedRoot)) ? { workspace: true } : {}),
      });
    }
    for (const rootPath of request.officialPluginRoots ?? []) {
      candidates.push({
        defaultEnabled: false,
        marketplace: NIBI_OFFICIAL_PLUGIN_MARKETPLACE,
        rootPath: resolve(rootPath),
        source: "official",
        trust: "builtin",
      });
    }
    candidates.push(
      ...scanOfficialCache(request.storageRoot, diagnostics, options).map((rootPath) => ({
        defaultEnabled: false,
        marketplace: NIBI_OFFICIAL_PLUGIN_MARKETPLACE,
        rootPath,
        source: "official" as const,
        trust: "official" as const,
      })),
    );
    for (const installed of listInstalledPluginRecords(request.storageRoot)) {
      candidates.push({
        defaultEnabled: false,
        marketplace: installed.marketplace,
        rootPath: resolveInstalledPluginRoot(request.storageRoot, installed),
        source: "cache",
        // 官方市场安装件沿用官方信任；其余第三方市场一律按 community 起步。
        trust:
          installed.marketplace === NIBI_OFFICIAL_PLUGIN_MARKETPLACE ? "official" : "community",
        ...(installed.packageHash ? { packageHash: installed.packageHash } : {}),
      });
    }
    return candidates;
  }
}

export function createNodePluginAdapter(options: NodePluginAdapterOptions): NodePluginAdapter {
  return new NodePluginAdapter(options);
}

export function discoverNodePluginsSync(
  request: PluginDiscoverRequest,
  options?: PluginAbortOptions,
): PluginLoadOutcome {
  return createNodePluginAdapter({ storageRoot: request.storageRoot }).discoverPluginsSync(
    request,
    options,
  );
}

/**
 * 防御性自检：未启用插件（含付费被拒）不得在任何能力根中留有贡献。
 *
 * 门禁在发现层按"未启用"裁剪，这条不变量由构造保证；这里再兜底一次——若未来
 * 有人改回"只翻 enabled 标志"的后处理实现，此处会把泄漏的能力根剪掉并报错诊断，
 * 而不是把付费插件的 MCP/hooks/skills/commands 悄悄交给运行时。
 */
function pruneCapabilityLeakForDisabledPlugins(outcome: PluginLoadOutcome): PluginLoadOutcome {
  const disabledByName = new Set(
    outcome.plugins.filter((plugin) => !plugin.enabled).map((plugin) => plugin.name),
  );
  const disabledById = new Set(
    outcome.plugins.filter((plugin) => !plugin.enabled).map((plugin) => plugin.id),
  );
  if (disabledByName.size === 0) return outcome;

  const leakedMcp = Object.keys(outcome.mcpServers).filter((serverName) => {
    const match = /^plugin:([^:]+):/.exec(serverName);
    return match?.[1] ? disabledByName.has(match[1]) : false;
  });
  const leakedSkillRoots = outcome.skillRoots.filter(
    (root) => root.pluginId !== undefined && disabledById.has(root.pluginId),
  );
  const leakedCommandRoots = outcome.commandRoots.filter(
    (root) => root.plugin?.id !== undefined && disabledById.has(root.plugin.id),
  );
  const leakedHookMatchers = Object.entries(outcome.hooks).filter(([, matchers]) =>
    (matchers ?? []).some((matcher) =>
      matcher.hooks.some(
        (hook) => hook.plugin?.id !== undefined && disabledById.has(hook.plugin.id),
      ),
    ),
  );

  if (
    leakedMcp.length === 0 &&
    leakedSkillRoots.length === 0 &&
    leakedCommandRoots.length === 0 &&
    leakedHookMatchers.length === 0
  ) {
    return outcome;
  }

  const diagnostics = [...outcome.diagnostics];
  const report = (pluginId: string, kind: string) => {
    diagnostics.push({
      code: "plugin_capability_leak_pruned",
      message: `Disabled plugin "${pluginId}" contributed ${kind}; the contribution was pruned.`,
      pluginId,
      severity: "error",
    });
  };
  const mcpServers = { ...outcome.mcpServers };
  for (const serverName of leakedMcp) {
    const name = /^plugin:([^:]+):/.exec(serverName)?.[1] ?? serverName;
    delete mcpServers[serverName];
    const pluginId =
      outcome.plugins.find((plugin) => plugin.name === name && !plugin.enabled)?.id ?? name;
    report(pluginId, `MCP server "${serverName}"`);
  }
  const skillRoots = outcome.skillRoots.filter(
    (root) => !(root.pluginId !== undefined && disabledById.has(root.pluginId)),
  );
  for (const root of leakedSkillRoots) report(root.pluginId!, "skill root");
  const commandRoots = outcome.commandRoots.filter(
    (root) => !(root.plugin?.id !== undefined && disabledById.has(root.plugin.id)),
  );
  for (const root of leakedCommandRoots) report(root.plugin!.id, "command root");
  const hooks: PluginLoadOutcome["hooks"] = {};
  for (const [eventName, matchers] of Object.entries(outcome.hooks)) {
    const keptMatchers = (matchers ?? []).flatMap((matcher) => {
      const keptHooks = matcher.hooks.filter(
        (hook) => !(hook.plugin?.id !== undefined && disabledById.has(hook.plugin.id)),
      );
      if (keptHooks.length === matcher.hooks.length) return [matcher];
      for (const leaked of matcher.hooks.filter(
        (hook) => hook.plugin?.id !== undefined && disabledById.has(hook.plugin.id),
      )) {
        report(leaked.plugin!.id, `hook for event "${eventName}"`);
      }
      return keptHooks.length > 0 ? [{ ...matcher, hooks: keptHooks }] : [];
    });
    if (keptMatchers.length > 0) hooks[eventName as PluginHookEventName] = keptMatchers;
  }
  return { ...outcome, commandRoots, diagnostics, hooks, mcpServers, skillRoots };
}

/**
 * 为已安装插件物化视图根，成功时返回应使用的根目录。
 *
 * 只在 `source === "cache"`（Host 自己的安装缓存）上做：内置插件位于应用资源内，
 * 直接读只读资源即可；用户配置目录（inline）按既定决策「只读加载，不复制、不改写」，
 * 不在这里接管。
 */
function resolveInstalledViewRoot(input: {
  diagnostics: PluginDiagnostic[];
  loaded: LoadedPlugin;
  packageHash?: string;
  storageRoot: string;
}): string | null {
  const { loaded } = input;
  const relativeManifestPath = relative(loaded.rootPath, loaded.manifestPath)
    .split(sep)
    .join("/");
  const result = materializePluginViewRootSync({
    manifest: loaded.manifest as unknown as Record<string, unknown>,
    ...(relativeManifestPath && !relativeManifestPath.startsWith("..")
      ? { manifestRelativePath: relativeManifestPath }
      : {}),
    origin: resolvePluginOrigin(loaded.canonical.trust, loaded.canonical.adapter.adapterId),
    ...(input.packageHash ? { packageHash: input.packageHash } : {}),
    pluginId: loaded.id,
    rootPath: loaded.rootPath,
    storageRoot: input.storageRoot,
    ...(loaded.manifest.version ? { version: loaded.manifest.version } : {}),
  });
  if (!result) {
    // 回退是安全的（继续读源目录），但必须留下痕迹：否则「视图根生效了吗」无法判断。
    input.diagnostics.push({
      code: "plugin_view_root_unavailable",
      message: `Plugin view root could not be materialized; reading the installed source directory instead: ${loaded.id}`,
      path: loaded.rootPath,
      pluginId: loaded.id,
      severity: "warning",
    });
    return null;
  }
  return result.viewRoot;
}

function createPluginMetadata(
  loaded: LoadedPlugin,
  component: PluginComponents,
  dataPath: string,
  enabled: boolean,
  declaredMcpServerNames: string[],
  configuredOptions: Record<string, string | number | boolean>,
  uiSurfaces: PluginUiSurfaceDefinition[],
  requiredPermissions: PluginPermission[],
  capabilities: PluginCapabilityProfile,
  runtime: PluginRuntimeDeclaration | undefined,
  gate: {
    blockedReason?: { code: PluginDiagnostic["code"]; message: string };
    codeBlockedReason?: { code: PluginDiagnostic["code"]; message: string };
    packageHash?: string;
    workspaceTrust?: PluginWorkspaceTrust;
  } = {},
): PluginMetadata {
  // manifest 的 author/homepage 作为详情页信息区的回退来源（商店 listing 优先）。
  const author = normalizeAuthorValue(loaded.manifest.author);
  const homepage =
    typeof loaded.manifest.homepage === "string" && loaded.manifest.homepage.trim().length > 0
      ? loaded.manifest.homepage
      : undefined;
  return {
    ...(loaded.acceptance ? { acceptance: loaded.acceptance } : {}),
    ...(loaded.acceptanceDiagnostics
      ? { acceptanceDiagnostics: loaded.acceptanceDiagnostics }
      : {}),
    adapter: loaded.canonical.adapter,
    ...(author?.name ? { author: author.name } : {}),
    ...(author?.url ? { authorUrl: author.url } : {}),
    ...(homepage ? { homepage } : {}),
    ...(gate.blockedReason ? { blockedReason: gate.blockedReason } : {}),
    ...(gate.codeBlockedReason ? { codeBlockedReason: gate.codeBlockedReason } : {}),
    ...(gate.packageHash ? { packageHash: gate.packageHash } : {}),
    ...(gate.workspaceTrust ? { workspaceTrust: gate.workspaceTrust } : {}),
    commandRootCount: component.commandRoots.length,
    // 详情 UI 过去靠 plugin.skillCount（权威计数）+ 一条 UI 侧 join（按 pluginName 过滤
    // skillsService 结果）拿名称，二者数据源分离。停用插件走 emptyComponents() 使 skillCount=0、
    // 且 UI join 对停用插件不产出名称（skillsService 里 `if (!enabled) continue`），导致：停用时
    // 整个技能分组消失、启用时只有数量没有名称。这里改为对插件根目录做权威枚举（与启用态无关），
    // 直接把名称+描述随 list 下发，UI 不再需要脆弱的 join。
    components: enumeratePluginComponents(loaded.rootPath, loaded.manifest, { loaded }),
    configuredOptions,
    dataPath,
    declaredMcpServerNames,
    description: loaded.manifest.description,
    enabled,
    id: loaded.id,
    manifestPath: loaded.manifestPath,
    marketplace: loaded.marketplace,
    mcpServerNames: Object.keys(component.mcpServers),
    name: loaded.manifest.name,
    hookDetails: component.hookDetails,
    permissions: {
      ...loaded.canonical.permissions,
      required: requiredPermissions,
    },
    capabilities,
    ...(runtime ? { runtime } : {}),
    rootPath: loaded.rootPath,
    skillCount: component.skillCount,
    skillRootCount: component.skillRoots.length,
    source: loaded.source,
    // 派生来源：信任等级优先，外来生态适配器附加 `external:<adapterId>`；不参与身份与门禁。
    origin: resolvePluginOrigin(loaded.canonical.trust, loaded.canonical.adapter.adapterId),
    trust: loaded.canonical.trust,
    ...(uiSurfaces.length > 0 ? { uiSurfaces } : {}),
    userConfig: loaded.manifest.userConfig,
    version: loaded.manifest.version,
  };
}

function resolveEnabledComponents(input: {
  dataPath: string;
  diagnostics: PluginDiagnostic[];
  env: Record<string, string | undefined>;
  hookDetails: PluginHookDetail[];
  hookEvents: Partial<Record<PluginHookEventName, HookMatcherConfig[]>>;
  loaded: LoadedPlugin;
  mcpServerDefinitions: Record<string, unknown>;
  options: Record<string, string | number | boolean>;
  priority: number;
  workingDirectory: string;
}): PluginComponents {
  ensurePluginDataDir(input.dataPath);

  const skillRoots = resolveSkillRoots(input, input.priority);
  return {
    commandRoots: resolveCommandRoots(input, input.priority + 1),
    hooks: input.hookEvents,
    hookDetails: input.hookDetails,
    mcpServers: resolvePluginMcpServers({
      ...input,
      definitions: input.mcpServerDefinitions,
    }),
    // 插件页要展示真实技能数量。之前只统计 skills root 数，
    // document-skills 这种一个 root 下有多个 SKILL.md 的插件会被显示成 1。
    skillCount: countSkillFiles(skillRoots),
    skillRoots,
  };
}

function canRunPluginHooks(_loaded: LoadedPlugin): boolean {
  // 三方 marketplace 插件 hook 默认放行（与内置/官方一致）。
  // 上限：放弃了「仅官方可执行 hook」的信任边界，三方插件 hook 会直接执行；
  // 升级路径：需要逐插件 trust（如 user config 白名单）时，把判断收回这里。
  return true;
}

function warnUnsupportedComponents(loaded: LoadedPlugin, diagnostics: PluginDiagnostic[]): void {
  for (const key of UNSUPPORTED_COMPONENT_KEYS) {
    if (key in loaded.manifest) {
      diagnostics.push({
        code: "plugin_unsupported_component",
        message: `Plugin component is diagnostic-only in this Nibi runtime: ${key}`,
        path: loaded.manifestPath,
        pluginId: loaded.id,
        severity: "warning",
      });
    }
  }
}

function resolveSkillRoots(
  input: { diagnostics: PluginDiagnostic[]; loaded: LoadedPlugin },
  priority: number,
): SkillRoot[] {
  warnEmptyDeclaredSkillRoots(input);
  return resolveComponentRoots("skills", input, priority);
}

/**
 * manifest 显式声明的 skills 路径没有可用技能时发出诊断，避免路径配置错误静默失败。
 * 声明集合独立于 roots 列表计算，默认 skills/ 目录为空时不误报；路径缺失、目录为空和
 * 符号链接越界分别保留可操作的诊断信息，权限错误交给实际扫描链路报告。
 */
function warnEmptyDeclaredSkillRoots(input: {
  diagnostics: PluginDiagnostic[];
  loaded: LoadedPlugin;
}): void {
  const declared = parsePathList(input.loaded.manifest.skills);
  if (declared.length === 0) return;
  const seenPaths = new Set<string>();
  for (const rawPath of declared) {
    const resolved = resolveInside(input.loaded.rootPath, rawPath);
    if (!resolved || seenPaths.has(resolved)) continue;
    seenPaths.add(resolved);
    // 路径缺失判定只认 ENOENT/ENOTDIR（statSync 精确分类），EACCES 等权限
    // 错误不得误报成「不存在」——此时没有证据下结论，跳过告警，由 skill adapter
    // 扫描同一目录时发 skill_scan_failed。
    // message 按原因区分：「路径不存在」是 manifest 配错，「存在但没有技能」
    // 是内容问题，「symlink 逃逸出插件根」是安全拒绝，三者修复方式不同；
    // code 保持单一，UI 无需感知分类。
    if (isMissingPath(resolved)) {
      input.diagnostics.push({
        code: "plugin_skill_root_empty",
        message: `Plugin skills path does not exist: ${rawPath}`,
        path: resolved,
        pluginId: input.loaded.id,
        severity: "warning",
      });
      continue;
    }
    // 信任边界：声明路径是插件内容，扫描不跟随符号链接（目录级/文件级逃逸
    // 一并拒绝，含 Windows junction）。链接根/链接 SKILL.md 扫描为空后落入下方
    // 「没有任何技能」告警，不误报「不存在」（词法路径本身存在）。
    let skillFiles: string[];
    try {
      skillFiles = scanSkillFilesUnderRootSync(resolved, { followSymbolicLinks: false });
    } catch {
      continue;
    }
    if (skillFiles.length > 0) continue;
    input.diagnostics.push({
      code: "plugin_skill_root_empty",
      message: `Plugin skills path does not contain any skills: ${rawPath}`,
      path: resolved,
      pluginId: input.loaded.id,
      severity: "warning",
    });
  }
}

function resolveCommandRoots(
  input: { dataPath: string; diagnostics: PluginDiagnostic[]; loaded: LoadedPlugin },
  priority: number,
): CustomCommandRoot[] {
  const roots = resolveComponentRoots<CustomCommandRoot>(
    "commands",
    input,
    priority,
    createHookPluginContext(input.loaded, input.dataPath),
  );
  const generatedRoot = materializeCommandMetadataRoot(input, priority + 1);
  if (generatedRoot) roots.push(generatedRoot);
  return roots;
}

function inspectPluginHooks(input: {
  dataPath: string;
  diagnostics: PluginDiagnostic[];
  loaded: LoadedPlugin;
  runnable: boolean;
}): PluginHookInspection {
  const inspection = emptyHookInspection();
  for (const source of listPluginHookSources({
    diagnostics: input.diagnostics,
    loaded: input.loaded,
  })) {
    const loaded = parsePluginHookEvents({
      diagnostics: input.diagnostics,
      loaded: input.loaded,
      pluginDataPath: input.dataPath,
      rawHooks: source.rawHooks,
      runnable: input.runnable,
      sourcePath: source.sourcePath,
      wrapper: source.wrapper,
    });
    mergeHookInspection(inspection, loaded);
  }

  return inspection;
}

function parsePluginHookEvents(input: {
  diagnostics: PluginDiagnostic[];
  loaded: LoadedPlugin;
  pluginDataPath: string;
  rawHooks: unknown;
  runnable: boolean;
  sourcePath: string;
  wrapper: boolean;
}): PluginHookInspection {
  const hooksRoot = input.wrapper
    ? isRecord(input.rawHooks)
      ? input.rawHooks.hooks
      : undefined
    : input.rawHooks;
  const inspection = emptyHookInspection();
  if (!isRecord(hooksRoot)) {
    input.diagnostics.push({
      code: "plugin_hook_invalid",
      message: input.wrapper
        ? "Plugin hooks file must contain a hooks object"
        : "Plugin manifest hooks entry must be an object, a path, or an array",
      path: input.sourcePath,
      pluginId: input.loaded.id,
      severity: "error",
    });
    return inspection;
  }

  const plugin = createHookPluginContext(input.loaded, input.pluginDataPath, input.sourcePath);
  for (const [eventName, matcherConfigs] of Object.entries(hooksRoot)) {
    if (!isPluginHookEventName(eventName)) {
      input.diagnostics.push({
        code: "plugin_hook_unsupported_event",
        message: `Plugin hook event is not supported by this Nibi runtime: ${eventName}`,
        path: input.sourcePath,
        pluginId: input.loaded.id,
        severity: "warning",
      });
      continue;
    }
    // 33 个事件都可声明；只有 14 个有 producer。enum-only 事件保留详情（runnable=false），
    // 让详情页能显示「不会触发」，但不能进入 runtime 配置假装已接线。
    const eventRunnable = isRunnablePluginHookEvent(eventName);
    if (!eventRunnable) {
      // 原因来自契约的支持度登记表（计划 §9.5），与 hook-sources 的诊断同源。
      const reason = resolvePluginHookEventSupport(eventName)?.reason;
      input.diagnostics.push({
        code: "plugin_hook_unsupported_event",
        message: `Plugin hook event is declared but will never trigger in this Nibi runtime: ${eventName}${reason ? ` (${reason})` : ""}`,
        path: input.sourcePath,
        pluginId: input.loaded.id,
        severity: "warning",
      });
    }
    if (!Array.isArray(matcherConfigs)) {
      input.diagnostics.push({
        code: "plugin_hook_invalid",
        message: `Plugin hook event must be an array: ${eventName}`,
        path: input.sourcePath,
        pluginId: input.loaded.id,
        severity: "error",
      });
      continue;
    }

    const event = eventName;
    for (const matcherConfig of matcherConfigs) {
      const validation = HookMatcherConfigSchema.safeParse(matcherConfig);
      if (!validation.success) {
        input.diagnostics.push({
          code: "plugin_hook_invalid",
          message: `Invalid plugin hook matcher for ${eventName}: ${validation.error.issues
            .map((issue) => `${issue.path.join(".")}: ${issue.message}`)
            .join("; ")}`,
          path: input.sourcePath,
          pluginId: input.loaded.id,
          severity: "error",
        });
        continue;
      }
      const withPlugin: HookMatcherConfig = {
        ...validation.data,
        hooks: validation.data.hooks.map((hook) => attachPluginToHook(hook, plugin)),
      };
      if (eventRunnable) {
        (inspection.events[event] ??= []).push(withPlugin);
      }
      for (const hook of validation.data.hooks) {
        inspection.details.push(
          toPluginHookDetail({
            event,
            hook,
            ...(validation.data.matcher !== undefined ? { matcher: validation.data.matcher } : {}),
            runnable: input.runnable && eventRunnable,
            sourcePath: input.sourcePath,
          }),
        );
      }
    }
  }

  return inspection;
}

function toPluginHookDetail(input: {
  event: PluginHookEventName;
  hook: HookConfig;
  matcher?: string;
  runnable: boolean;
  sourcePath: string;
}): PluginHookDetail {
  const detail: PluginHookDetail = {
    command: input.hook.command,
    event: input.event,
    runnable: input.runnable,
    sourcePath: input.sourcePath,
    type: input.hook.type,
  };
  if (input.matcher !== undefined) detail.matcher = input.matcher;
  if (input.hook.statusMessage !== undefined) detail.statusMessage = input.hook.statusMessage;
  if (input.hook.timeoutMs !== undefined) detail.timeoutMs = input.hook.timeoutMs;
  if (input.hook.type === "process") {
    if (input.hook.args !== undefined) detail.args = input.hook.args;
    return detail;
  }
  if (input.hook.async !== undefined) detail.async = input.hook.async;
  if (input.hook.shell !== undefined) detail.shell = input.hook.shell;
  if (input.hook.timeout !== undefined) detail.timeout = input.hook.timeout;
  return detail;
}

function createHookPluginContext(
  loaded: LoadedPlugin,
  dataPath: string,
  sourcePath?: string,
): HookPluginContext {
  return {
    dataPath,
    id: loaded.id,
    name: loaded.manifest.name,
    rootPath: loaded.rootPath,
    ...(sourcePath ? { sourcePath } : {}),
  };
}

function attachPluginToHook(hook: HookConfig, plugin: HookPluginContext): HookConfig {
  return {
    ...hook,
    plugin,
  };
}

function mergeHookEvents(
  target: Partial<Record<PluginHookEventName, HookMatcherConfig[]>>,
  source: Partial<Record<PluginHookEventName, HookMatcherConfig[]>>,
): void {
  for (const [eventName, matchers] of Object.entries(source) as Array<
    [PluginHookEventName, HookMatcherConfig[]]
  >) {
    if (matchers.length > 0) {
      (target[eventName] ??= []).push(...matchers);
    }
  }
}

function mergeHookInspection(target: PluginHookInspection, source: PluginHookInspection): void {
  mergeHookEvents(target.events, source.events);
  target.details.push(...source.details);
}

function emptyHookInspection(): PluginHookInspection {
  return {
    details: [],
    events: {},
  };
}

function countSkillFiles(skillRoots: SkillRoot[]): number {
  // 技能识别规则收敛到共享 scan helper（根自身含
  // SKILL.md 时根自身是一个技能）；同时声明根与
  // 默认 skills/ 根会命中同一个 SKILL.md，必须按文件路径去重，否则计数翻倍。
  // 顺带修正漂移：只认 isDirectory() 会漏掉 symlink 技能子目录，统一 helper 后一并计入。
  // helper 只吞 ENOENT；权限错误（EACCES 等）会抛出，这里按原语义把该根计 0，
  // 真正的 skill_scan_failed 诊断由 skill adapter 在运行时扫描同一目录时发出。
  // 信任边界：这里只消费 plugin roots（resolveSkillRoots 产物），不跟随符号链接。
  const seenFiles = new Set<string>();
  for (const skillRoot of skillRoots) {
    try {
      for (const file of scanSkillFilesUnderRootSync(skillRoot.path, {
        followSymbolicLinks: skillRoot.source !== "plugin",
      })) {
        seenFiles.add(file);
      }
    } catch {
      // 概览计数降级为 0；扫描诊断由 skill adapter 负责。
    }
  }
  return seenFiles.size;
}

function resolveComponentRoots<T extends CustomCommandRoot | SkillRoot>(
  key: "commands" | "skills",
  input: { diagnostics: PluginDiagnostic[]; loaded: LoadedPlugin },
  priority: number,
  plugin?: HookPluginContext,
): T[] {
  const paths = parsePathList(input.loaded.manifest[key]);
  const defaultPath = join(input.loaded.rootPath, key);
  if (directoryExists(defaultPath)) {
    paths.unshift(key);
  }
  const roots: T[] = [];
  const seenPaths = new Set<string>();
  for (const rawPath of paths) {
    const path = resolveInside(input.loaded.rootPath, rawPath);
    if (!path) {
      input.diagnostics.push({
        code: "plugin_component_path_invalid",
        message: `Plugin ${key} path escapes plugin root: ${rawPath}`,
        path: input.loaded.manifestPath,
        pluginId: input.loaded.id,
        severity: "error",
      });
      continue;
    }
    if (seenPaths.has(path)) continue;
    seenPaths.add(path);
    roots.push({
      path,
      ...(plugin ? { plugin } : {}),
      ...(key === "skills" ? { pluginId: input.loaded.id } : {}),
      priority,
      scope: input.loaded.source === "official" ? "system" : "user",
      source: "plugin",
    } as T);
  }
  return roots;
}

function materializeCommandMetadataRoot(
  input: { dataPath: string; diagnostics: PluginDiagnostic[]; loaded: LoadedPlugin },
  priority: number,
): CustomCommandRoot | null {
  const spec = input.loaded.manifest.commands;
  if (!isRecord(spec)) return null;

  const generatedRoot = join(input.dataPath, "generated-commands");
  let wroteCommand = false;
  mkdirSync(generatedRoot, { recursive: true });

  for (const [rawName, rawMetadata] of Object.entries(spec)) {
    if (!isRecord(rawMetadata)) {
      input.diagnostics.push({
        code: "plugin_manifest_invalid",
        message: `Plugin command metadata must be an object: ${rawName}`,
        path: input.loaded.manifestPath,
        pluginId: input.loaded.id,
        severity: "error",
      });
      continue;
    }

    const name = normalizeGeneratedCommandName(rawName);
    if (!name) {
      input.diagnostics.push({
        code: "plugin_manifest_invalid",
        message: `Invalid plugin command name: ${rawName}`,
        path: input.loaded.manifestPath,
        pluginId: input.loaded.id,
        severity: "error",
      });
      continue;
    }

    const source = typeof rawMetadata.source === "string" ? rawMetadata.source : undefined;
    const content = typeof rawMetadata.content === "string" ? rawMetadata.content : undefined;
    if ((source && content) || (!source && !content)) {
      input.diagnostics.push({
        code: "plugin_manifest_invalid",
        message: `Plugin command '${rawName}' must provide exactly one of source or content`,
        path: input.loaded.manifestPath,
        pluginId: input.loaded.id,
        severity: "error",
      });
      continue;
    }

    let markdown = content;
    if (source) {
      const sourcePath = resolveInside(input.loaded.rootPath, trimRelativePrefix(source));
      if (!sourcePath) {
        input.diagnostics.push({
          code: "plugin_component_path_invalid",
          message: `Plugin command source escapes plugin root: ${source}`,
          path: input.loaded.manifestPath,
          pluginId: input.loaded.id,
          severity: "error",
        });
        continue;
      }
      if (!fileExists(sourcePath)) {
        input.diagnostics.push({
          code: "plugin_component_path_invalid",
          message: `Plugin command source file not found: ${source}`,
          path: sourcePath,
          pluginId: input.loaded.id,
          severity: "error",
        });
        continue;
      }
      markdown = readFileSync(sourcePath, "utf8");
    }
    if (markdown === undefined) continue;

    // 市场清单支持 commands object mapping 和 inline content。
    // Nibi 的 custom command loader 只扫描 markdown 根目录，因此把低风险命令内容
    // materialize 到插件 data 目录；生成路径不在 plugin root 外暴露，也不执行命令本身。
    writeFileSync(
      join(generatedRoot, `${name}.md`),
      applyCommandMetadataFrontmatter(markdown, rawMetadata),
      "utf8",
    );
    wroteCommand = true;
  }

  return wroteCommand
    ? {
        path: generatedRoot,
        plugin: createHookPluginContext(input.loaded, input.dataPath),
        priority,
        scope: input.loaded.source === "official" ? "system" : "user",
        source: "plugin",
      }
    : null;
}

function normalizeGeneratedCommandName(name: string): string | null {
  const normalized = name.trim().replace(/^\/+/, "").toLowerCase();
  if (!/^[a-z0-9][a-z0-9_:-]{0,63}$/.test(normalized)) return null;
  return normalized;
}

function trimRelativePrefix(path: string): string {
  return path.replace(/^\.\//, "");
}

function applyCommandMetadataFrontmatter(
  markdown: string,
  metadata: Record<string, unknown>,
): string {
  const frontmatter = new Map<string, string>();
  if (typeof metadata.description === "string" && metadata.description.trim()) {
    frontmatter.set("description", metadata.description.trim());
  }
  if (typeof metadata.argumentHint === "string" && metadata.argumentHint.trim()) {
    frontmatter.set("argument-hint", metadata.argumentHint.trim());
  }
  if (typeof metadata.model === "string" && metadata.model.trim()) {
    frontmatter.set("model", metadata.model.trim());
  }
  if (Array.isArray(metadata.allowedTools)) {
    const allowedTools = metadata.allowedTools
      .filter((tool): tool is string => typeof tool === "string" && tool.trim().length > 0)
      .map((tool) => tool.trim());
    if (allowedTools.length > 0) frontmatter.set("allowed-tools", allowedTools.join(", "));
  }
  if (frontmatter.size === 0) return markdown;
  const body = stripMarkdownFrontmatter(markdown).trimStart();
  return `---\n${Array.from(frontmatter, ([key, value]) => `${key}: ${value}`).join("\n")}\n---\n\n${body}`;
}

function stripMarkdownFrontmatter(markdown: string): string {
  const normalized = markdown.replace(/^\uFEFF/, "");
  if (!normalized.startsWith("---")) return markdown;
  const lines = normalized.split(/\r?\n/);
  if (lines[0]?.trim() !== "---") return markdown;
  const endIndex = lines.findIndex((line, index) => index > 0 && line.trim() === "---");
  return endIndex > 0 ? lines.slice(endIndex + 1).join("\n") : markdown;
}

/**
 * 目录比较键：Windows 路径大小写不敏感，同一次扫描里两条候选可能一个是 `C:\…` 一个是 `c:\…`。
 * 只用于"是不是同一个目录"的判断，不参与任何展示。
 */
export function pluginRootKey(rootPath: string): string {
  const resolved = resolve(rootPath);
  return process.platform === "win32" ? resolved.toLowerCase() : resolved;
}

/**
 * bundled 分片是**写入时刻**的权威清单：它按插件定义里的版本钉住 cachePath。
 * 商店升级换的是版本目录，分片不会跟着变 —— 于是升级过的插件会被加载旧版本
 * （实测：商店把四个文档包从 1.0.0 更到 1.0.1，加载器仍报 1.0.0）。
 * **安装记录才是权威**：记录指向的版本目录存在时以它为准，其余保持分片原样。
 */
export function resolveBundledRootsAgainstInstalledRecords(
  storageRoot: string,
  bundledRoots: string[],
): string[] {
  try {
    const byPluginName = new Map<string, string>();
    for (const record of listInstalledPluginRecords(storageRoot)) {
      const versionDir = join(
        storageRoot,
        "cache",
        NIBI_OFFICIAL_PLUGIN_MARKETPLACE,
        record.name,
        record.version,
      );
      if (directoryExists(versionDir)) byPluginName.set(record.name, versionDir);
    }
    if (byPluginName.size === 0) return bundledRoots;
    return bundledRoots.map((rootPath) => {
      // cachePath 形状：<storageRoot>/cache/<marketplace>/<name>/<version>
      const pinnedName = basename(dirname(rootPath));
      const recordDir = byPluginName.get(pinnedName);
      if (!recordDir) return rootPath;
      return dirname(recordDir) === dirname(rootPath) || basename(recordDir) !== basename(rootPath)
        ? recordDir
        : rootPath;
    });
  } catch {
    // 记录读不出来时保持原行为（分片 pin），不要让插件加载整条链断在这里。
    return bundledRoots;
  }
}

function scanOfficialCache(
  storageRoot: string,
  diagnostics: PluginDiagnostic[],
  options?: PluginAbortOptions,
): string[] {
  // 官方插件升级会保留旧版本缓存目录；若遍历全部目录再按插件 id
  // “先到先得”，旧版本会抢在 bundled marketplace 指向的当前版本前被加载。
  // bundled 分片是当前随应用发布资产的权威清单；存在时只加载其 cachePath。
  // 不能简单选择最高 semver，否则官方回滚版本时仍会错误加载旧缓存。
  const bundledRoots = loadBundledOfficialPluginRootsSync(storageRoot);
  if (bundledRoots !== undefined) {
    for (const _rootPath of bundledRoots) {
      throwIfAborted(options);
    }
    return resolveBundledRootsAgainstInstalledRecords(storageRoot, bundledRoots);
  }

  const cacheRoot = join(storageRoot, "cache", NIBI_OFFICIAL_PLUGIN_MARKETPLACE);
  try {
    const roots: string[] = [];
    for (const pluginEntry of readdirSync(cacheRoot, { withFileTypes: true })) {
      throwIfAborted(options);
      if (!pluginEntry.isDirectory()) continue;
      const pluginDir = join(cacheRoot, pluginEntry.name);
      for (const versionEntry of readdirSync(pluginDir, { withFileTypes: true })) {
        if (versionEntry.isDirectory()) roots.push(join(pluginDir, versionEntry.name));
      }
    }
    return roots;
  } catch (error) {
    if (isNotFoundError(error)) return [];
    diagnostics.push({
      code: "plugin_root_not_found",
      message: error instanceof Error ? error.message : `Failed to scan ${cacheRoot}`,
      path: cacheRoot,
      severity: "warning",
    });
    return [];
  }
}

function loadPlugin(
  candidate: PluginCandidate,
  diagnostics: PluginDiagnostic[],
): LoadedPlugin | null {
  if (!directoryExists(candidate.rootPath)) {
    diagnostics.push({
      code: "plugin_root_not_found",
      message: `Plugin root does not exist: ${candidate.rootPath}`,
      path: candidate.rootPath,
      severity: "warning",
    });
    return null;
  }

  const detected = findManifest(candidate.rootPath);
  if (!detected) {
    diagnostics.push({
      code: "plugin_manifest_not_found",
      message: `Plugin manifest not found: ${candidate.rootPath}`,
      path: candidate.rootPath,
      severity: "error",
    });
    return null;
  }

  const read = readManifest(detected, candidate, diagnostics);
  if (!read) return null;
  const { canonical, manifest } = read;
  const manifestPath = detected.path;
  const runtimeResult = resolvePluginRuntime(manifest);
  if (runtimeResult.problem) {
    diagnostics.push({
      code: "plugin_runtime_invalid",
      message: `Plugin runtime declaration is invalid: ${runtimeResult.problem}`,
      path: manifestPath,
      pluginId: `${manifest.name}@${candidate.marketplace}`,
      severity: "error",
    });
  }
  const acceptance = resolvePluginAcceptance(manifest, manifestPath, diagnostics);
  return {
    ...(acceptance.contract ? { acceptance: acceptance.contract } : {}),
    acceptanceDiagnostics: acceptance.diagnostics,
    canonical,
    id: `${manifest.name}@${candidate.marketplace}`,
    manifest,
    manifestPath,
    marketplace: candidate.marketplace,
    rootPath: candidate.rootPath,
    ...(runtimeResult.runtime ? { runtime: runtimeResult.runtime } : {}),
    source: candidate.source,
  };
}

function resolvePluginAcceptance(
  manifest: PluginManifest,
  manifestPath: string,
  diagnostics: PluginDiagnostic[],
): { contract?: PluginAcceptanceContract; diagnostics?: PluginAcceptanceParseResult } {
  if (manifest.acceptance === undefined || manifest.acceptance === null) return {};
  const parsed = parsePluginAcceptance(manifest.acceptance);
  for (const problem of parsed.problems) {
    diagnostics.push({
      code: "plugin_acceptance_invalid",
      message: problem,
      path: manifestPath,
      pluginId: manifest.name,
      severity: "error",
    });
  }
  for (const warning of parsed.warnings) {
    diagnostics.push({
      code: "plugin_acceptance_weak",
      message: warning,
      path: manifestPath,
      pluginId: manifest.name,
      severity: "warning",
    });
  }
  // 校验没过的合同不生效：宁可让插件退回宿主的通用完成判定（并留下 error 诊断），
  // 也不要按一份自己都没读懂的门禁去拦人——那会把插件的 bug 变成用户的死锁。
  if (!isPluginAcceptanceUsable(parsed)) return { diagnostics: parsed };
  return { contract: parsed.contract, diagnostics: parsed };
}

function findManifest(rootPath: string): DetectedPluginManifest | null {
  return findPluginManifest(rootPath);
}

function readManifest(
  detected: DetectedPluginManifest,
  candidate: PluginCandidate,
  diagnostics: PluginDiagnostic[],
): { canonical: ReturnType<typeof createCanonicalPlugin>; manifest: PluginManifest } | null {
  let document: ParsedPluginManifestDocument | undefined;
  try {
    document = readPluginManifestDocument(detected.path, detected.adapterId);
    // MCP 配置加载消费的 manifest 与这里是同一份解析取舍（单点契约）。
    const manifest = parsePluginManifest(document.manifest);
    return {
      canonical: createCanonicalPlugin({
        adapterId: document.adapterId,
        manifest,
        manifestPath: detected.path,
        rootPath: candidate.rootPath,
        trust: candidate.trust,
      }),
      manifest,
    };
  } catch (error) {
    // 名字还能认出来时带上 pluginId，让 UI 能把诊断归到具体插件。
    const name = document === undefined ? undefined : pluginManifestName(document.manifest);
    const pluginId = name === undefined ? undefined : `${name}@${candidate.marketplace}`;
    diagnostics.push({
      code: "plugin_manifest_invalid",
      ...(pluginId ? { pluginId } : {}),
      message: error instanceof Error ? error.message : `Invalid plugin manifest: ${detected.path}`,
      path: detected.path,
      severity: "error",
    });
    return null;
  }
}

function emptyOutcome(): PluginLoadOutcome {
  return {
    commandRoots: [],
    diagnostics: [],
    hooks: {},
    mcpServers: {},
    plugins: [],
    skillRoots: [],
  };
}

function emptyComponents(hookDetails: PluginHookDetail[] = []): PluginComponents {
  return {
    commandRoots: [],
    hooks: {},
    hookDetails,
    mcpServers: {},
    skillCount: 0,
    skillRoots: [],
  };
}

function resolveEnabled(config: PluginConfig, id: string, defaultEnabled: boolean): boolean {
  return config.enabledPlugins[id] ?? defaultEnabled;
}
