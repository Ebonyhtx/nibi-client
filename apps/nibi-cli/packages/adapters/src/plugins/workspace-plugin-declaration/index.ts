// ============================================================
// 工作区目录插件的声明摘要（上游 docs/plugins/workspace-plugin-dir-trust.md 语义移植）。
// 摘要覆盖插件清单与 Hook/MCP 声明文件的原文；这些文件任一变化，用户域信任记录就不再命中，
// 插件回到「待信任」。脚本、技能正文等其它文件不进入摘要。
// 启动发现与设置页信任写入共用本文件，保证两处对同一插件算出同一摘要。
//
// NIBI 与上游的差异（均为对齐 NIBI 加载口径的必要 adaptation）：
// - manifest 查找顺序按 NIBI 的 PLUGIN_MANIFEST_CANDIDATES：native 根 plugin.json 优先，
//   其次 .claude-plugin / .codex-plugin / .zcode-plugin；DSH 组合包（package.json 声明
//   dsh.bundle）没有独立清单，同样以 package.json 原文作为摘要输入（复用 findPluginManifest）。
// - MCP 声明文件同时覆盖根 `mcp.json`（Agent Plugins 固定根）与旧 `.mcp.json`：
//   loadPluginMcpServerDefinitions 两个文件都读，摘要必须与加载口径一致。
// - 换行统一 `\n`、缺失记 null、按路径码点排序（不用 localeCompare，!3742 SG-03）、
//   manifest hooks/mcpServers 路径引用递归展开嵌套数组（!3742 CR-01）、`version:1` 进哈希：
//   与上游逐字一致。
// ============================================================

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join, relative, resolve, sep } from "node:path";
import type { PluginManifest } from "@nibi/contracts";
import { STANDARD_HOOKS_PATH } from "../hook-sources.js";
import {
  findPluginManifest,
  parsePluginManifest,
  readPluginManifestDocument,
  resolveInside,
} from "../helpers.js";
import type {
  PluginCandidate,
  PluginWorkspaceTrust,
  LoadedPlugin,
  WorkspacePluginDiscoveryInput,
} from "../types.js";

const DIGEST_VERSION = 1;
/** Agent Plugins 固定根（NIBI loader 先读）与旧过渡文件，两个都进摘要。 */
const MCP_DECLARATION_PATHS = ["mcp.json", ".mcp.json"] as const;
/** 与插件发现相同的 manifest 查找顺序（PLUGIN_MANIFEST_CANDIDATES）：第一个存在的生效。 */
const MANIFEST_PATHS = [
  "plugin.json",
  join(".claude-plugin", "plugin.json"),
  join(".codex-plugin", "plugin.json"),
  join(".zcode-plugin", "plugin.json"),
] as const;

/** 同步文本读取器：文件不存在或读不出时返回 undefined（摘要里记 null）。 */
export type WorkspacePluginTextReader = (path: string) => string | undefined;

/** 插件根相对工作区目录的键，统一用 `/`；受管 worktree 与源仓库因此得到同一个键。 */
export function workspacePluginRootKey(workspaceRoot: string, rootPath: string): string {
  const key = relative(resolve(workspaceRoot), resolve(rootPath)).split(sep).join("/");
  return key === "" ? "." : key;
}

/**
 * 与插件发现相同的 manifest 查找：MANIFEST_PATHS 第一个存在的生效；都没有时按 DSH
 * 组合包规则读 package.json（findPluginManifest 单点，避免两处查找顺序漂移）。
 * 没有任何清单形态时返回 null。
 */
export function findWorkspacePluginManifestPath(rootPath: string): string | null {
  return findPluginManifest(rootPath)?.path ?? null;
}

function readTextIfExists(path: string): string | undefined {
  try {
    return readFileSync(path, "utf8");
  } catch {
    return undefined;
  }
}

export function computeWorkspacePluginDeclarationDigest(input: {
  pluginRoot: string;
  rootPath: string;
  manifestPath: string;
  manifest: PluginManifest;
  readText: WorkspacePluginTextReader;
}): string {
  const paths = new Set<string>([
    input.manifestPath,
    join(input.rootPath, STANDARD_HOOKS_PATH),
    ...MCP_DECLARATION_PATHS.map((path) => join(input.rootPath, path)),
    ...referencedPaths(input.rootPath, input.manifest.hooks),
    ...referencedPaths(input.rootPath, input.manifest.mcpServers),
  ]);
  const files = [...paths].map((path) => {
    const text = input.readText(path);
    return {
      path: relative(input.rootPath, path).split(sep).join("/"),
      // 统一换行，避免同一份声明在不同 checkout 换行设置下摘要不同。
      text: text === undefined ? null : text.replace(/\r\n/gu, "\n"),
    };
  });
  // 修复原因（!3742 SG-03）：localeCompare 依赖进程 locale，同一插件在不同语言设置下摘要会不同。
  files.sort((left, right) => (left.path < right.path ? -1 : left.path > right.path ? 1 : 0));
  return createHash("sha256")
    .update(JSON.stringify({ version: DIGEST_VERSION, pluginRoot: input.pluginRoot, files }))
    .digest("hex");
}

/**
 * 从插件根目录现场重算声明摘要（设置页信任写入用）：manifest 查找、解析与摘要算法
 * 与发现层走同一单点。清单缺失或解析失败时返回 null——声明已经变化到不可解析，
 * 绝不能按「可信任」放行。
 */
export function computeWorkspacePluginDeclarationDigestFromRoot(input: {
  pluginRoot: string;
  rootPath: string;
  readText?: WorkspacePluginTextReader;
}): string | null {
  const detected = findPluginManifest(input.rootPath);
  if (!detected) return null;
  let manifest: PluginManifest;
  try {
    const document = readPluginManifestDocument(detected.path, detected.adapterId);
    manifest = parsePluginManifest(document.manifest);
  } catch {
    return null;
  }
  return computeWorkspacePluginDeclarationDigest({
    pluginRoot: input.pluginRoot,
    rootPath: input.rootPath,
    manifestPath: detected.path,
    manifest,
    readText: input.readText ?? readTextIfExists,
  });
}

// 修复原因（!3742 CR-01）：MCP 加载按 loadMcpServersFromSpec 递归展开嵌套数组，这里曾只看一层，
// 嵌套数组引用的声明文件不进摘要，改动后插件不回到待信任。展开口径必须与加载一致。
function referencedPaths(rootPath: string, spec: unknown): string[] {
  if (Array.isArray(spec)) return spec.flatMap((item) => referencedPaths(rootPath, item));
  if (typeof spec !== "string") return [];
  const path = resolveInside(rootPath, spec);
  return path ? [path] : [];
}

/**
 * 工作区目录插件的准入：摘要与 manifest 读自同一批发现材料（NIBI 发现全程同步，
 * loadPlugin 与本判定之间没有 await 边界，声明在发现中途变化是不存在的时序），
 * 所以准入判定的声明就是随后被解析执行的声明。非工作区候选返回 undefined。
 */
export function trustOf(
  workspacePlugins: WorkspacePluginDiscoveryInput | undefined,
  candidate: PluginCandidate,
  loaded: LoadedPlugin,
): PluginWorkspaceTrust | undefined {
  if (!candidate.workspace || !workspacePlugins) return undefined;
  const pluginRoot = workspacePluginRootKey(workspacePlugins.workspaceRoot, loaded.rootPath);
  const declarationDigest = computeWorkspacePluginDeclarationDigest({
    pluginRoot,
    rootPath: loaded.rootPath,
    manifestPath: loaded.manifestPath,
    manifest: loaded.manifest,
    readText: readTextIfExists,
  });
  const trusted = workspacePlugins.trusted.some(
    (record) =>
      record.pluginRoot === pluginRoot && record.declarationDigest === declarationDigest,
  );
  return { state: trusted ? "trusted" : "pending", pluginRoot, declarationDigest };
}
