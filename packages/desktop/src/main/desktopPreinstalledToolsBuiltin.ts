/**
 * 内置 catalog（随主包分发的构建期静态清单）的装配与可装区视图。
 *
 * 从 desktopPreinstalledTools.ts 拆出（单文件行数门禁 + 职责边界）：内置 catalog 是
 * 「可装什么」的随包静态事实，与本地清单（「装了什么」）和安装事务（落盘链路）分开。
 * JSON 经 tsup/esbuild 的 import attribute 内联进 main bundle——开发态与打包态同源，
 * 不需要 extraResources 或 process.resourcesPath 分支（NIBI 打包形态，与本仓库
 * provider/config 的 extraResources 惯例不同：catalog 是编译期常量而非运营配置）。
 */
import {
  preinstalledToolsBuiltinCatalogSchema,
  type PreinstalledToolInstallableViewState,
  type PreinstalledToolResource,
  type PreinstalledToolsBuiltinCatalog,
  type PreinstalledToolsCatalogFile,
} from "@nibi/shared/preinstalled-tools";
import builtinCatalogJson from "../preinstalled-tools/catalog.json" with { type: "json" };

/**
 * 内置 catalog 的进程内缓存（构建期静态数据，随包分发即信任源，解析失败 fail-safe 为
 * null：可装区为空、安装拒绝，不崩溃 Main）。
 */
let cachedBuiltinCatalog: PreinstalledToolsBuiltinCatalog | null | undefined;

/** 装配随包分发的内置 catalog（zod 校验，失败返回 null 并记录）。 */
export function loadBuiltinPreinstalledCatalog(): PreinstalledToolsBuiltinCatalog | null {
  if (cachedBuiltinCatalog !== undefined) return cachedBuiltinCatalog;
  try {
    cachedBuiltinCatalog =
      preinstalledToolsBuiltinCatalogSchema.parse(builtinCatalogJson satisfies unknown);
  } catch (error) {
    console.error(
      "[preinstalled-tools] builtin catalog failed to assemble; install disabled",
      error,
    );
    cachedBuiltinCatalog = null;
  }
  return cachedBuiltinCatalog;
}

/** 内置 catalog 里取当前平台/架构的资源；没有匹配资源返回 null（该工具不进可装区）。 */
export function matchBuiltinResource(
  tool: PreinstalledToolsBuiltinCatalog[number],
  platform: NodeJS.Platform,
  arch: string,
): PreinstalledToolResource | null {
  return (
    tool.resources.find((resource) =>
      resource.platforms.some(
        (candidate) => candidate.platform === platform && candidate.arch === arch,
      ),
    ) ?? null
  );
}

/** 可装区视图：内置 catalog（平台过滤后全部列出）× 本地清单安装状态比对。 */
export function computeInstallableViewState(
  catalog: PreinstalledToolsCatalogFile | null,
  builtinCatalog: PreinstalledToolsBuiltinCatalog,
  platform: NodeJS.Platform | undefined,
  arch: string | undefined,
): PreinstalledToolInstallableViewState[] {
  const platformName = platform ?? process.platform;
  const archName = arch ?? process.arch;
  const installed = new Map(catalog?.tools.map((tool) => [tool.toolId, tool]) ?? []);
  const view: PreinstalledToolInstallableViewState[] = [];
  for (const tool of builtinCatalog) {
    const resource = matchBuiltinResource(tool, platformName, archName);
    if (!resource) continue;
    const record = installed.get(tool.toolId);
    // 版本按字符串不等判定（版本号形态不全是 semver，如 TeX Live 的 "2026"）。
    const status = !record
      ? ("install" as const)
      : record.version !== resource.version
        ? ("update" as const)
        : ("upToDate" as const);
    view.push({
      toolId: tool.toolId,
      displayName: resource.displayName || tool.displayName,
      version: resource.version,
      resourceId: resource.resourceId,
      status,
      downloadSizeBytes: resource.download.sizeBytes,
      installedSizeBytes: resource.installedSizeBytes,
    });
  }
  return view;
}
