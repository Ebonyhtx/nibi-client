/**
 * 预装工具管理面（帮助 → 预装工具）的 Main 侧数据源（本地清单机械 + 状态装配 + 移除）。
 *
 * 拆层（与上游 desktop/src/preinstalled-tools 对齐的职责切分，规模按 NIBI 现状收敛）：
 * - Main 读取并装配**本地清单**（`<数据根>/preinstalled-tools/<release>/catalog.json`）；
 *   CDN 下载事务在 desktopPreinstalledToolsDownload.ts，CDN **安装事务**在
 *   desktopPreinstalledToolsInstall.ts，内置 catalog（可装区）在
 *   desktopPreinstalledToolsBuiltin.ts——本模块装配状态与撤下归属入口。
 * - 清单由两条链路登记写入：本地安装链路（env_doctor 等）与 Main 的 CDN 安装事务
 *   （内置 catalog 条目 → 下载 → 解包 → 改写 → 发布 → 验收 → 入口 → 登记）。
 *   入口是记录的派生文件，写盘方负责生成（script 或 shim 形态按清单记录的 form），
 *   本模块负责**按清单撤下归属入口**（并把入口维护的文件级机械供给安装事务复用）。
 * - 清单完整性（sha256 sidecar）：写方每次更新 catalog.json 后同步写 `catalog.json.sha256`；
 *   本模块读取时校验，不匹配按清单不可用（fail-safe），sidecar 缺席按无签名清单接受。
 * - fail-safe（照上游 catalog.ts 逐字语义）：清单装配失败返回 null —— 工具归属未知，
 *   管理面不得按清单回收任何入口或目录，也不把无主文件当作可清理对象；安装事务面对
 *   损坏清单同样拒绝登记（不重建、不合并）。
 */
import { randomUUID } from "node:crypto";
import { mkdir, readFile, readdir, rename, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import {
  computePreinstalledToolsCatalogChecksum,
  PREINSTALLED_TOOLS_CATALOG_CHECKSUM_SUFFIX,
  PREINSTALLED_TOOLS_CATALOG_SIGNATURE_SUFFIX,
  preinstalledToolsCatalogFileSchema,
  preinstalledToolEntryFiles,
  preinstalledToolEntryRemovalFiles,
  resolvePreinstalledToolsPaths,
  verifyPreinstalledToolsCatalogIntegrity,
  verifyPreinstalledToolsCatalogSignature,
  type PreinstalledToolsCatalogFile,
  type PreinstalledToolsViewState,
  type PreinstalledToolRemovalResult,
  type PreinstalledToolsRelease,
} from "@nibi/shared/preinstalled-tools";
import { resolvePreinstalledToolsCdnBaseUrls } from "./desktopPreinstalledToolsDownload.js";
import {
  computeInstallableViewState,
  loadBuiltinPreinstalledCatalog,
} from "./desktopPreinstalledToolsBuiltin.js";

/** 单条清单登记在本发布身份目录里的文件名（与 shared 契约同源）。 */
export const CATALOG_FILE_NAME = "catalog.json";

/** 被撤下但仍在运行、暂时删不掉的 shim 副本（上游 RETIRED_DIR 同名语义）。 */
const RETIRED_DIR = ".retired";

export async function writeAtomically(directory: string, name: string, content: string): Promise<void> {
  await mkdir(directory, { recursive: true });
  const temporary = join(directory, `.${name}-${randomUUID()}`);
  try {
    await writeFile(temporary, content, { encoding: "utf8" });
    await rename(temporary, join(directory, name));
  } finally {
    await rm(temporary, { force: true });
  }
}

/** 尽力删除已撤下的 shim 副本；仍在运行的留给下次入口维护，失败不影响入口状态。 */
export async function cleanRetiredPreinstalledEntries(binDir: string): Promise<void> {
  let names: string[];
  try {
    names = await readdir(join(binDir, RETIRED_DIR));
  } catch {
    return;
  }
  await Promise.all(
    names.map((name) => rm(join(binDir, RETIRED_DIR, name), { force: true }).catch(() => {})),
  );
}

/**
 * Windows 上运行中的 .exe 不能删除也不能被 rename 覆盖，但可以改名移走（本机实测与
 * 上游 13 号票一致）。改名后新调用立即找不到入口；正在运行的调用照常跑完并返回目标
 * 的退出码。改名后立即尝试删除（多数入口并未在运行）；删不掉的留给下次维护。
 */
export async function retirePreinstalledExecutable(binDir: string, file: string): Promise<void> {
  const retired = join(binDir, RETIRED_DIR, `${file.replace(/\.exe$/i, "")}-${randomUUID()}.exe`);
  await mkdir(join(binDir, RETIRED_DIR), { recursive: true });
  try {
    await rename(join(binDir, file), retired);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return;
    throw error;
  }
  await rm(retired, { force: true }).catch(() => {});
}

/** 撤下一个 bin 文件；Windows 上的 .exe 先改名移走，其他文件（.shim 配置、sh 脚本）直接删除。 */
export async function removePreinstalledEntryFile(binDir: string, file: string): Promise<void> {
  if (process.platform === "win32" && /\.exe$/i.test(file))
    return retirePreinstalledExecutable(binDir, file);
  await rm(join(binDir, file), { force: true });
}

/**
 * 写清单 + 同步维护 sha256 sidecar。sidecar 写失败时**删掉**旧 sidecar：本地清单的
 * 降级语义是「无 sidecar 接受」，宁可降级也不留一个与新内容不符的旧校验值把读取方
 * 锁死在清单不可用状态。
 */
export async function writeCatalogWithIntegrity(
  rootDir: string,
  content: string,
  log: { error(...args: unknown[]): void },
): Promise<void> {
  await writeAtomically(rootDir, CATALOG_FILE_NAME, content);
  try {
    await writeAtomically(
      rootDir,
      `${CATALOG_FILE_NAME}${PREINSTALLED_TOOLS_CATALOG_CHECKSUM_SUFFIX}`,
      `${computePreinstalledToolsCatalogChecksum(content)}\n`,
    );
  } catch (error) {
    log.error("[preinstalled-tools] failed to write catalog checksum sidecar; degrading", error);
    await rm(join(rootDir, `${CATALOG_FILE_NAME}${PREINSTALLED_TOOLS_CATALOG_CHECKSUM_SUFFIX}`), {
      force: true,
    });
  }
}

/**
 * 完整性/签名校验：sidecar 与签名文件的读取按 errno 分流——ENOENT = 该保护层缺席，
 * 按降级语义接受；其他读错误（EPERM 等）按清单不可用处理（fail-closed，归属未知）。
 * writer 先写 catalog.json 再写 sidecar/sig，两文件无法原子同换；校验不匹配时整体
 * 重读一次再下结论，吸收跨文件更新的竞态窗口（仍不匹配才是真篡改/真错位）。
 */
async function readCatalogGuard(
  rootDir: string,
  raw: string,
): Promise<{ status: "ok" | "degraded" | "rejected"; reason?: string }> {
  const readGuardFile = async (suffix: string): Promise<string | null> => {
    try {
      return await readFile(join(rootDir, `${CATALOG_FILE_NAME}${suffix}`), "utf8");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return null;
      throw error;
    }
  };
  const verifyOnce = async () => {
    const checksumSidecar = await readGuardFile(PREINSTALLED_TOOLS_CATALOG_CHECKSUM_SUFFIX);
    if (checksumSidecar !== null) {
      const rejected = verifyPreinstalledToolsCatalogIntegrity(raw, checksumSidecar);
      if (rejected) return { status: "rejected" as const, reason: rejected };
    }
    const signature = await readGuardFile(PREINSTALLED_TOOLS_CATALOG_SIGNATURE_SUFFIX);
    if (signature !== null) {
      const outcome = verifyPreinstalledToolsCatalogSignature(raw, signature);
      if (outcome.status === "rejected")
        return { status: "rejected" as const, reason: outcome.reason };
      if (outcome.status === "unavailable")
        // 签名在场但公钥未配置（运营面未接入）：不假称通过，按无签名清单降级并记录。
        return {
          status: "degraded" as const,
          reason: "catalog signature present but public key not configured",
        };
    }
    return checksumSidecar === null && signature === null
      ? ({ status: "degraded" as const, reason: "no integrity guard files present" } as const)
      : ({ status: "ok" as const } as const);
  };
  const first = await verifyOnce();
  if (first.status !== "rejected") return first;
  const second = await verifyOnce();
  return second;
}

/**
 * 装配本地清单；任何读取/解析/校验失败都返回 null。
 * 修复原因（照上游 catalog.ts）：装配失败绝不能在调用方变成空列表 —— 空列表会被当成
 * 「全部工具已移出清单」，进而撤销入口、删除已装资源。这里在源头返回 null，调用方全部
 * 走 fail-safe 分支。
 *
 * 完整性语义：`catalog.json.sha256` 在场就校验，不匹配（重读一次确认）返回 null；
 * sidecar 缺席按「无签名清单」降级接受（上游无清单签名语义，查证后按此实现）。
 * `catalog.json.sig` 在场且公钥已配置时验签，拒绝同样返回 null；公钥未配置按降级接受
 * 并记录（骨架期常态）。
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
  let guard: { status: "ok" | "degraded" | "rejected"; reason?: string };
  try {
    guard = await readCatalogGuard(rootDir, raw);
  } catch (error) {
    console.error("[preinstalled-tools] catalog guard file unreadable; ownership unknown", error);
    return null;
  }
  if (guard.status === "rejected") {
    console.error(`[preinstalled-tools] catalog integrity check failed: ${guard.reason}`);
    return null;
  }
  if (guard.status === "degraded")
    console.warn(`[preinstalled-tools] catalog integrity degraded: ${guard.reason}`);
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
  env?: NodeJS.ProcessEnv;
  platform?: NodeJS.Platform;
  arch?: string;
}): Promise<PreinstalledToolsViewState> {
  const { binDir } = resolvePreinstalledToolsPaths(input);
  const [catalog, binEntryNames, builtinCatalog] = await Promise.all([
    loadPreinstalledToolsCatalogFile(input),
    scanBinEntryNames(binDir),
    // 内置 catalog 装配失败只影响可装区（如实为空），不影响已装区与 fail-safe 分支。
    Promise.resolve(loadBuiltinPreinstalledCatalog()),
  ]);
  const installable = builtinCatalog
    ? computeInstallableViewState(catalog, builtinCatalog, input.platform, input.arch)
    : [];
  if (!catalog) {
    // fail-safe：归属未知时不标注任何无主文件（不知道它们属于谁，也就不提供任何操作）。
    // 可装区照常给出（内置 catalog 是随包静态数据，可信；点安装会被安装事务拒绝）。
    return {
      binDir,
      catalogAvailable: false,
      cdnConfigured: resolvePreinstalledToolsCdnBaseUrls(input.env ?? process.env).length > 0,
      tools: null,
      installable,
      unmanagedEntryNames: [],
    };
  }
  const claimed = new Set<string>();
  const tools = catalog.tools.map((tool) => {
    const entries = tool.entries.map((entry) => {
      const files = preinstalledToolEntryFiles(entry.name, entry.form);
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
      downloadable: tool.download !== undefined,
    };
  });
  return {
    binDir,
    catalogAvailable: true,
    cdnConfigured: resolvePreinstalledToolsCdnBaseUrls(input.env ?? process.env).length > 0,
    tools,
    installable,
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
 * - 只删清单归属本工具的入口文件（各形态并集 `preinstalledToolEntryRemovalFiles`），
 *   不碰其他文件、不删 bin 目录本身；
 * - 入口撤下后从清单里去掉该工具（原子写 + 同步维护 sha256 sidecar）；清单写失败时
 *   入口已撤但记录仍在，状态如实显示 entryOutOfSync，可重试（移除与清单过滤都是幂等的）。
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
    for (const file of preinstalledToolEntryRemovalFiles(entry.name)) {
      // Windows 运行中的 .exe 改名移走（.retired），新调用立即找不到入口；正在运行的
      // 调用照常跑完。配置与 sh 脚本不被锁定，直接删。
      await removePreinstalledEntryFile(binDir, file);
    }
    removedEntryNames.push(entry.name);
  }
  // 尽力清理 .retired：失败不影响本次移除结果（仍在运行的副本留给下次入口维护）。
  await cleanRetiredPreinstalledEntries(binDir);

  const remaining = catalog.tools.filter((candidate) => candidate.toolId !== input.toolId);
  try {
    await writeCatalogWithIntegrity(
      rootDir,
      `${JSON.stringify({ ...catalog, tools: remaining }, null, 2)}\n`,
      console,
    );
  } catch (error) {
    // 记录写失败不回滚已撤入口（入口是记录的派生文件，撤下即生效）；
    // 状态里以 entryOutOfSync 如实呈现，重试时剩余记录会被再次过滤（幂等）。
    console.error("[preinstalled-tools] failed to update local catalog after entry removal", error);
  }
  return { toolId: input.toolId, removedEntryNames };
}
