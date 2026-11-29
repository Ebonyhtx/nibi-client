// ============================================================
// 工作区目录插件信任（上游 docs/plugins/workspace-plugin-dir-trust.md 语义移植）。
// 项目 `.nibi/config.json` 的 `plugins.dirs` 只产生候选；只有用户在设置页逐个信任、
// 记录写进用户域存储后，插件发现才会启用它。记录键是工作区身份（与 Hook/MCP 信任
// 同一 resolver：workspaceIdentity?.trim() || resolve(workspacePath)）+ 插件根相对
// 路径 + 声明摘要。仓库文件不能写入或伪造这里的记录。
//
// 存储位置照 MCP 信任惯例：`<存储根>/security/workspace-plugin-trust-v1.json`
// （存储根 = configResult.config.storage.dir，缺省 ~/.nibi，与 services 侧
// workspace-mcp-trust-v1.json 同一 resolver 顺序）。损坏的存储绝不能被覆盖重写。
// ============================================================

import { readFileSync, writeFileSync } from "node:fs";
import { mkdir, readFile, rename, rm } from "node:fs/promises";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import type { Logger, WorkspacePluginTrustRecord } from "@nibi/contracts";
import type { ConfigResult } from "@nibi/adapters/config";
import { resolvePath } from "@nibi/adapters/config";
import type { WorkspacePluginDiscoveryInput } from "@nibi/adapters/plugins";

export const WORKSPACE_PLUGIN_TRUST_STORE_FILE = "workspace-plugin-trust-v1.json";
const SECURITY_DIRECTORY = "security";
const DIGEST_PATTERN = /^[a-f0-9]{64}$/u;

export class WorkspacePluginTrustStoreCorruptError extends Error {
  constructor(readonly storePath: string) {
    super("workspace_plugin_trust_store_corrupt");
    this.name = "WorkspacePluginTrustStoreCorruptError";
  }
}

/** 工作区身份 resolver：与 Hook 信任 / MCP 信任同一约定（identity 优先，缺省用绝对路径）。 */
export function resolveWorkspacePluginTrustIdentity(input: {
  workspacePath: string;
  workspaceIdentity?: string;
}): string {
  return input.workspaceIdentity?.trim() || resolve(input.workspacePath);
}

export function resolveWorkspacePluginTrustStorePath(storageRoot: string): string {
  return join(resolvePath(storageRoot), SECURITY_DIRECTORY, WORKSPACE_PLUGIN_TRUST_STORE_FILE);
}

interface ParsedTrustStore {
  schemaVersion: number;
  records: Array<{
    workspaceIdentity: string;
    pluginRoot: string;
    declarationDigest: string;
  }>;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** strict 解析：未知顶层键、字段类型不符都判损坏（fail-safe 的前提是坏文件不被静默吞掉）。 */
function parseWorkspacePluginTrustStoreContent(content: string): ParsedTrustStore | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(content) as unknown;
  } catch {
    return null;
  }
  if (!isRecord(parsed)) return null;
  if (parsed.schemaVersion !== 1) return null;
  if (!Array.isArray(parsed.records)) return null;
  const records: ParsedTrustStore["records"] = [];
  for (const entry of parsed.records) {
    if (!isRecord(entry)) return null;
    const { workspaceIdentity, pluginRoot, declarationDigest } = entry;
    if (typeof workspaceIdentity !== "string" || workspaceIdentity.length === 0) return null;
    if (typeof pluginRoot !== "string" || pluginRoot.length === 0) return null;
    if (typeof declarationDigest !== "string" || !DIGEST_PATTERN.test(declarationDigest)) {
      return null;
    }
    records.push({ workspaceIdentity, pluginRoot, declarationDigest });
  }
  return { schemaVersion: 1, records };
}

export type WorkspacePluginTrustStoreLoad =
  | { status: "ok"; records: ParsedTrustStore["records"] }
  | { status: "missing" }
  | { status: "corrupt" };

/** 同步读入（发现链是 sync 的）：读不出/损坏按「没有信任」fail-safe，绝不抛错、不覆盖。 */
export function readWorkspacePluginTrustStoreSync(
  storePath: string,
): WorkspacePluginTrustStoreLoad {
  let content: string;
  try {
    content = readFileSync(storePath, "utf8");
  } catch (error) {
    if (isNodeError(error, "ENOENT")) return { status: "missing" };
    return { status: "corrupt" };
  }
  const parsed = parseWorkspacePluginTrustStoreContent(content);
  if (!parsed) return { status: "corrupt" };
  return { status: "ok", records: parsed.records };
}

/**
 * 为插件发现准备工作区插件信任上下文。没有工作区层 dirs 时返回 undefined。
 * 存储读不出或损坏时按「没有信任」处理：候选仍展示为待信任，但都不会启用。
 */
export function resolveWorkspacePluginDiscovery(input: {
  configResult: ConfigResult;
  workingDirectory: string;
  workspaceIdentity?: string;
  logger?: Logger;
}): WorkspacePluginDiscoveryInput | undefined {
  const roots = input.configResult.sources.plugins.dirs.workspace;
  if (roots.length === 0) return undefined;
  const workspaceRoot = resolve(input.workingDirectory);
  const identity = resolveWorkspacePluginTrustIdentity({
    workspacePath: workspaceRoot,
    ...(input.workspaceIdentity !== undefined ? { workspaceIdentity: input.workspaceIdentity } : {}),
  });
  let trusted: WorkspacePluginTrustRecord[] = [];
  try {
    const loaded = readWorkspacePluginTrustStoreSync(
      resolveWorkspacePluginTrustStorePath(input.configResult.config.storage.dir),
    );
    trusted = (loaded.status === "ok" ? loaded.records : [])
      .filter((record) => record.workspaceIdentity === identity)
      .map(({ pluginRoot, declarationDigest }) => ({ pluginRoot, declarationDigest }));
  } catch (error) {
    input.logger?.warn("Workspace plugin trust store unreadable; project plugins stay pending", {
      error: error instanceof Error ? error.message : String(error),
    });
  }
  return { workspaceRoot, roots, trusted };
}

/**
 * 写入或撤销一条信任（调用方负责在文件锁内调用）。信任时只保留同一插件根的最新一条：
 * 声明更新后重新信任会替换旧摘要；撤销删掉该根的全部记录（不要求摘要一致）。
 * 损坏的存储不能被覆盖成只剩这一条：保留原文件让用户或支持人员排查。
 */
export async function writeWorkspacePluginTrustDecision(input: {
  storePath: string;
  workspaceIdentity: string;
  pluginRoot: string;
  declarationDigest?: string;
  trusted: boolean;
}): Promise<void> {
  await mkdir(dirname(input.storePath), { recursive: true });
  let current: ParsedTrustStore | null;
  let currentRaw: Record<string, unknown> = {};
  let exists = true;
  try {
    const content = await readFile(input.storePath, "utf8");
    currentRaw = (JSON.parse(content) as unknown) as Record<string, unknown>;
    current = parseWorkspacePluginTrustStoreContent(JSON.stringify(currentRaw));
  } catch (error) {
    if (isNodeError(error, "ENOENT")) {
      exists = false;
      current = null;
    } else {
      // 读失败（权限等）与内容损坏同等对待：不能确认现有内容就绝不覆盖。
      throw new WorkspacePluginTrustStoreCorruptError(input.storePath);
    }
  }
  if (exists && !current) {
    throw new WorkspacePluginTrustStoreCorruptError(input.storePath);
  }
  const records = (current?.records ?? []).filter(
    (record) =>
      !(
        record.workspaceIdentity === input.workspaceIdentity &&
        record.pluginRoot === input.pluginRoot
      ),
  );
  if (input.trusted) {
    records.push({
      workspaceIdentity: input.workspaceIdentity,
      pluginRoot: input.pluginRoot,
      declarationDigest: input.declarationDigest ?? "",
    });
  }
  const next = { schemaVersion: 1, records };
  // 临时文件 + rename 原子替换；损坏路径在上面已经拒绝，走到这里才允许落盘。
  const temporaryPath = `${input.storePath}.${process.pid}.${Date.now()}.${Math.random()
    .toString(16)
    .slice(2)}.tmp`;
  try {
    writeStoreFileSync(temporaryPath, `${JSON.stringify(next, null, 2)}\n`);
    await renameWithRetry(temporaryPath, input.storePath);
  } catch (error) {
    try {
      await rm(temporaryPath, { force: true });
    } catch {
      // 清理失败不影响错误语义。
    }
    throw error;
  }
}

function writeStoreFileSync(path: string, content: string): void {
  writeFileSync(path, content, { encoding: "utf8", mode: 0o600 });
}

// Windows 杀软/索引器可能短暂占用目标文件，单次 rename 可能 EPERM/EACCES：
// 与 workspace-hook-trust-store 同一重试节奏。
const RENAME_RETRY_DELAYS_MS = [0, 25, 100] as const;

async function renameWithRetry(from: string, to: string): Promise<void> {
  let lastError: unknown;
  for (const delay of RENAME_RETRY_DELAYS_MS) {
    if (delay > 0) await sleep(delay);
    try {
      await rename(from, to);
      return;
    } catch (error) {
      lastError = error;
    }
  }
  throw lastError;
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolveSleep) => setTimeout(resolveSleep, ms));
}

function isNodeError(error: unknown, code: string): boolean {
  return (
    typeof error === "object" &&
    error !== null &&
    "code" in error &&
    (error as { code?: unknown }).code === code
  );
}

/** 供信任写入路径使用：绝对插件根 → 相对键（越界返回 null，工作区根本身返回 "."）。 */
export function toWorkspacePluginRootKey(workspaceRoot: string, rootPath: string): string | null {
  if (!isAbsolute(rootPath)) return null;
  const resolvedRoot = resolve(workspaceRoot);
  const resolved = resolve(rootPath);
  const rel = relative(resolvedRoot, resolved);
  if (rel === "") return ".";
  if (rel === ".." || rel.startsWith(`..${sep}`) || isAbsolute(rel)) return null;
  return rel.split(sep).join("/");
}
