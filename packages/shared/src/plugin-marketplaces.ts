export interface DefaultPluginMarketplace {
  id: string;
  source: string;
  name: string;
  description: string;
  pluginCount: number;
  lastUpdated?: string;
}

export const NIBI_OFFICIAL_PLUGIN_MARKETPLACE_ID = "nibi-official";

/**
 * NIBI 插件目录源：上游官方产品（抖音开放 CLI、Cloudflare、GitHub CLI 等）的目录，
 * 不是 NIBI 签名的官方市场。条目仍是 community 信任级；这个 id 只用于商店分段，
 * 让 `publisherClass = platform` 的条目能和 NIBI 官方条目一起出现在“公开”。
 */
export const NIBI_PLUGIN_CATALOG_MARKETPLACE_ID = "nibi-plugin-catalog";

/**
 * Claude Code 官方市场（GitHub git 源）。它不是 Nibi 的强依赖：GitHub 不可达时刷新必然失败，
 * 该失败不应作为错误提示打扰用户，UI 侧按此 id 静默处理其刷新失败（任何原因）。
 */
export const CLAUDE_OFFICIAL_PLUGIN_MARKETPLACE_ID = "claude-plugins-official";

/** Settings 三类资源发现共用；Bootstrap 单测与官方 definition 的 defaultEnabled 机械对照。 */
export const DEFAULT_ENABLED_OFFICIAL_PLUGIN_IDS: ReadonlySet<string> = new Set([
  "browser-use@nibi-official",
  "design@nibi-official",
  "documents@nibi-official",
  "pdf@nibi-official",
  "presentations@nibi-official",
  "spreadsheets@nibi-official",
  // node_repl 宿主：不进市场、不对用户露出，也不贡献任何 skill/command/subagent，但必须
  // 始终可用 —— node_repl 的注册门禁是「Browser Use 或 Computer Use 任一启用」，宿主自己
  // 不参与那个判断。Browser Use 默认开着，宿主若默认关就等于它上来就没有宿主。
  "node-repl-host@nibi-official",
  "skill-creator@nibi-official",
  "plugin-creator@nibi-official",
  "nibi-guide@nibi-official",
  // 上游新增：visualize（交互视图）随 UI 插件合入时 CLI 定义已标 defaultEnabled，但这里漏加，
  // Settings 会把它当成默认关闭，与 CLI 实际启用状态不一致。
  "visualize@nibi-official",
  // 电脑控制回退为默认关闭，故 computer-use 不在此名单内。
  // 该集合必须与 official-plugin-definitions.ts 里标了 defaultEnabled 的插件逐一对应，
  // bootstrap 的「Settings 默认启用集合与 CLI 的官方插件声明一致」单测机械对照两者。
]);

/**
 * **暂时隐藏的默认市场**（NIBI fork，2026-10-17 用户决定 3）。
 *
 * 上游为兼容 Claude Code 生态带进来一个 git 源市场（`anthropics/claude-plugins-official`）。
 * NIBI 客户端**只保留自己的市场**（用户明确不要"打开插件市场看到好几个市场"的形态），
 * 所以这条默认条目暂不启用：不再 seed，已存在的、且**来源与我们这条默认定义一致**的记录也会被摘掉
 * （判据比来源形状，不比 id 名字——用户手工添加的同名源不受影响）。
 *
 * 后续有精力再决定收编 / 过滤 / 保留：**重新启用只需把这个 id 从这里删掉**，下面的定义保持原样。
 */
export const HIDDEN_DEFAULT_PLUGIN_MARKETPLACE_IDS: ReadonlySet<string> = new Set([
  CLAUDE_OFFICIAL_PLUGIN_MARKETPLACE_ID,
]);

const ALL_DEFAULT_PLUGIN_MARKETPLACES: readonly DefaultPluginMarketplace[] = [
  {
    // NIBI 官方唯一市场：本地 seed 分片与远端清单分片在 Agent storage 内合并。
    // 远端 manifest 的 name 必须与该 canonical id 一致；清单与配套 .sig 由 NIBI 服务端发布。
    id: NIBI_OFFICIAL_PLUGIN_MARKETPLACE_ID,
    source: "https://api.nibistudio.cn/plugins/marketplace.json",
    name: NIBI_OFFICIAL_PLUGIN_MARKETPLACE_ID,
    description: "NIBI 官方插件市场：内置与社区插件。",
    pluginCount: 0,
  },
  {
    // NIBI 插件目录：上游官方 CLI / 工具（抖音开放 CLI、Cloudflare、GitHub CLI 等）的
    // 收录源。它不是 NIBI 签名的官方市场，安装件按 community 信任级处理；来源清单与
    // 适配器由 NIBI 维护，产品本体由上游维护。
    id: NIBI_PLUGIN_CATALOG_MARKETPLACE_ID,
    source: "Ebonyhtx/nibi-plugin-catalog",
    name: NIBI_PLUGIN_CATALOG_MARKETPLACE_ID,
    description: "NIBI 插件目录：上游官方 CLI 与工具入口。",
    pluginCount: 0,
  },
  {
    id: CLAUDE_OFFICIAL_PLUGIN_MARKETPLACE_ID,
    source: "anthropics/claude-plugins-official",
    name: CLAUDE_OFFICIAL_PLUGIN_MARKETPLACE_ID,
    description:
      "Directory of popular Claude Code extensions including development tools, productivity plugins, and MCP integrations",
    // 只内置官方 catalog 来源，不把远端 manifest 快照打包进仓库；首次刷新前数量未知。
    pluginCount: 0,
  },
];

/** 对外的默认清单：过滤掉被隐藏的条目（见 HIDDEN_DEFAULT_PLUGIN_MARKETPLACE_IDS）。 */
export const DEFAULT_PLUGIN_MARKETPLACES: DefaultPluginMarketplace[] =
  ALL_DEFAULT_PLUGIN_MARKETPLACES.filter(
    (marketplace) => !HIDDEN_DEFAULT_PLUGIN_MARKETPLACE_IDS.has(marketplace.id),
  );

/**
 * 隐藏条目的完整定义（含 source）。
 * 消费方用它判断"磁盘上这条记录要不要摘"：id 相同 **且** 来源与我们定义一致才摘，
 * 这样用户手工添加的同名源不会被误删。
 */
export function hiddenDefaultPluginMarketplaces(): readonly DefaultPluginMarketplace[] {
  return ALL_DEFAULT_PLUGIN_MARKETPLACES.filter((marketplace) =>
    HIDDEN_DEFAULT_PLUGIN_MARKETPLACE_IDS.has(marketplace.id),
  );
}

// 商店「公开/社区」由 NIBI 官方市场 + NIBI 插件目录共同承载；前者是 NIBI 签名市场，
// 后者是上游官方产品目录。两者都不是用户自加源，来源管理里作为受管来源处理。
export const PUBLIC_STORE_MARKETPLACE_IDS = [
  NIBI_OFFICIAL_PLUGIN_MARKETPLACE_ID,
  NIBI_PLUGIN_CATALOG_MARKETPLACE_ID,
] as const;

export function isPublicStoreMarketplaceId(id: string): boolean {
  return (PUBLIC_STORE_MARKETPLACE_IDS as readonly string[]).includes(id);
}

// ── 插件清单目录（包格式） ─────────────────────────────────────────────────
//
// 插件包 = 一个目录，根 `plugin.json` 是 Agent Plugins 1.0.0 清单；NIBI 自己的组件声明
// 放在 `extensions["com.nibistudio.nibi"]`。旧 `.claude-plugin`/`.codex-plugin`/`.zcode-plugin`
// 目录仍由适配器**只读**识别（外部插件、用户自选目录），不迁移、不改写。
export const NIBI_PLUGIN_MANIFEST_FILE = "plugin.json";
export const NIBI_PLUGIN_EXTENSION_KEY = "com.nibistudio.nibi";

/**
 * 发现清单的固定顺序：根清单优先，其余按生态特异性排列。
 * 写入路径永远只写根 `plugin.json`；这里只用于读取。
 */
export const PLUGIN_MANIFEST_RELATIVE_PATHS = [
  NIBI_PLUGIN_MANIFEST_FILE,
  ".claude-plugin/plugin.json",
  ".codex-plugin/plugin.json",
  ".zcode-plugin/plugin.json",
] as const;

/**
 * 把 Agent Plugins 清单摊平成 NIBI 内部字段：NIBI 组件声明在扩展命名空间里，
 * 但设置页/服务层一直按根字段读取。没有扩展时原样返回。
 */
export function flattenPluginManifest(raw: unknown): Record<string, unknown> | null {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return null;
  const manifest = raw as Record<string, unknown>;
  const extensions =
    typeof manifest.extensions === "object" &&
    manifest.extensions !== null &&
    !Array.isArray(manifest.extensions)
      ? (manifest.extensions as Record<string, unknown>)
      : null;
  const extension = extensions?.[NIBI_PLUGIN_EXTENSION_KEY];
  if (typeof extension !== "object" || extension === null || Array.isArray(extension)) {
    return manifest;
  }
  const fields = extension as Record<string, unknown>;
  return {
    ...fields,
    name: manifest.name,
    version: manifest.version,
    description: manifest.description,
    author: manifest.author,
    homepage: manifest.homepage,
    repository: manifest.repository,
    license: manifest.license,
    keywords: manifest.keywords,
    ...(typeof fields.descriptionI18n === "object" && fields.descriptionI18n !== null
      ? { description_i18n: fields.descriptionI18n }
      : {}),
  };
}
