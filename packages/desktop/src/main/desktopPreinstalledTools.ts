/**
 * 预装工具管理面（帮助 → 预装工具）的 Main 侧数据源。
 *
 * 拆层（与上游 desktop/src/preinstalled-tools 对齐的职责切分，规模按 NIBI 现状收敛）：
 * - Main 只读取并装配**本地清单**（`<数据根>/preinstalled-tools/<release>/catalog.json`），
 *   不保存工具状态，不做下载/安装事务（CDN 下载与清单签名待运营者拍板，接口留位）。
 * - 清单由本地安装链路（env_doctor 等）登记写入；入口是记录的派生文件，写盘方负责生成，
 *   本模块只负责**按清单撤下归属入口**。
 * - fail-safe（照上游 catalog.ts 逐字语义）：清单装配失败返回 null —— 工具归属未知，
 *   管理面不得按清单回收任何入口或目录，也不把无主文件当作可清理对象。
 */
import { mkdir, readFile, readdir, rename, rm, writeFile } from "node:fs/promises";
import { randomUUID } from "node:crypto";
import { join } from "node:path";
import {
  preinstalledToolsCatalogFileSchema,
  preinstalledToolEntryFiles,
  resolvePreinstalledToolsPaths,
  type PreinstalledToolsCatalogFile,
  type PreinstalledToolsViewState,
  type PreinstalledToolRemovalResult,
  type PreinstalledToolsRelease,
} from "@nibi/shared/preinstalled-tools";

/** 单条清单登记在本发布身份目录里的文件名（与 shared 契约同源）。 */
const CATALOG_FILE_NAME = "catalog.json";

async function writeAtomically(directory: string, name: string, content: string): Promise<void> {
  await mkdir(directory, { recursive: true });
  const temporary = join(directory, `.${name}-${randomUUID()}`);
  try {
    await writeFile(temporary, content, { encoding: "utf8" });
    await rename(temporary, join(directory, name));
  } finally {
    await rm(temporary, { force: true });
  }
}

/**
 * 装配本地清单；任何读取/解析/校验失败都返回 null。
 * 修复原因（照上游 catalog.ts）：装配失败绝不能在调用方变成空列表 —— 空列表会被当成
 * 「全部工具已移出清单」，进而撤销入口、删除已装资源。这里在源头返回 null，调用方全部
 * 走 fail-safe 分支。
 */
export async function loadPreinstalledToolsCatalogFile(input: {
  dataRoot: string;
  release: PreinstalledToolsRelease;
}): Promise<PreinstalledToolsCatalogFile | null> {
  const { rootDir } = resolvePreinstalledToolsPaths(input);
  let raw: string;
  try {
    raw = await readFile(join(rootDir, CATALOG_FILE_NAME), "utf8");
  } catch {
    // 清单不存在 = 尚未登记过任何工具，是正常空态；与「损坏不可装配」一样按 null 走。
    return null;
  }
  try {
    return preinstalledToolsCatalogFileSchema.parse(JSON.parse(raw));
  } catch (error) {
    console.error("[preinstalled-tools] invalid local catalog; tool ownership unknown", error);
    return null;
  }
}

/** bin 目录实扫：只看文件名，不递归；隐藏文件（临时文件等）不算入口。 */
async function scanBinEntryNames(binDir: string): Promise<Set<string>> {
  let dirents;
  try {
    dirents = await readdir(binDir, { withFileTypes: true });
  } catch {
    return new Set();
  }
  return new Set(
    dirents
      .filter((entry) => entry.isFile() && !entry.name.startsWith("."))
      .map((entry) => entry.name),
  );
}

/** 读取管理面状态快照（Main → preload → Dialog）。清单不可用时 tools 为 null。 */
export async function readPreinstalledToolsState(input: {
  dataRoot: string;
  release: PreinstalledToolsRelease;
}): Promise<PreinstalledToolsViewState> {
  const { binDir } = resolvePreinstalledToolsPaths(input);
  const [catalog, binEntryNames] = await Promise.all([
    loadPreinstalledToolsCatalogFile(input),
    scanBinEntryNames(binDir),
  ]);
  if (!catalog) {
    // fail-safe：归属未知时不标注任何无主文件（不知道它们属于谁，也就不提供任何操作）。
    return { binDir, catalogAvailable: false, tools: null, unmanagedEntryNames: [] };
  }
  const claimed = new Set<string>();
  const tools = catalog.tools.map((tool) => {
    const entries = tool.entries.map((entry) => {
      const files = preinstalledToolEntryFiles(entry.name);
      for (const file of files) claimed.add(file);
      return {
        name: entry.name,
        target: entry.target,
        present: files.every((file) => binEntryNames.has(file)),
      };
    });
    return {
      toolId: tool.toolId,
      displayName: tool.displayName,
      version: tool.version,
      installDir: tool.installDir,
      entries,
      entryOutOfSync: entries.some((entry) => !entry.present),
    };
  });
  return {
    binDir,
    catalogAvailable: true,
    tools,
    unmanagedEntryNames: [...binEntryNames].filter((name) => !claimed.has(name)).sort(),
  };
}

export class PreinstalledToolsCatalogUnavailableError extends Error {
  constructor() {
    // 逐字语义（上游 CONTRACT）：清单不可用时工具归属未知，不回收任何入口或目录。
    super("预装工具清单不可用：工具归属未知，未回收任何入口或目录");
    this.name = "PreinstalledToolsCatalogUnavailableError";
  }
}

/**
 * 撤下一个工具的全部入口（管理面「移除入口」）。
 * - 清单不可用 → 抛 PreinstalledToolsCatalogUnavailableError，磁盘零改动；
 * - 只删清单归属本工具的入口文件（`preinstalledToolEntryFiles`），不碰其他文件、
 *   不删 bin 目录本身；
 * - 入口撤下后从清单里去掉该工具（原子写）；清单写失败时入口已撤但记录仍在，
 *   状态如实显示 entryOutOfSync，可重试（移除与清单过滤都是幂等的）。
 */
export async function removePreinstalledToolEntries(input: {
  dataRoot: string;
  release: PreinstalledToolsRelease;
  toolId: string;
}): Promise<PreinstalledToolRemovalResult> {
  const { rootDir, binDir } = resolvePreinstalledToolsPaths(input);
  const catalog = await loadPreinstalledToolsCatalogFile(input);
  if (!catalog) throw new PreinstalledToolsCatalogUnavailableError();
  const tool = catalog.tools.find((candidate) => candidate.toolId === input.toolId);
  if (!tool) throw new Error(`清单里没有这个工具：${input.toolId}`);

  const removedEntryNames: string[] = [];
  for (const entry of tool.entries) {
    for (const file of preinstalledToolEntryFiles(entry.name)) {
      await rm(join(binDir, file), { force: true });
    }
    removedEntryNames.push(entry.name);
  }

  const remaining = catalog.tools.filter((candidate) => candidate.toolId !== input.toolId);
  try {
    await writeAtomically(
      rootDir,
      CATALOG_FILE_NAME,
      `${JSON.stringify({ ...catalog, tools: remaining }, null, 2)}\n`,
    );
  } catch (error) {
    // 记录写失败不回滚已撤入口（入口是记录的派生文件，撤下即生效）；
    // 状态里以 entryOutOfSync 如实呈现，重试时剩余记录会被再次过滤（幂等）。
    console.error("[preinstalled-tools] failed to update local catalog after entry removal", error);
  }
  return { toolId: input.toolId, removedEntryNames };
}
