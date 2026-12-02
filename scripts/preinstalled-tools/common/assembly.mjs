/**
 * 预装工具制作管线 —— 装配公共层（NIBI 版）。
 *
 * 职责对应上游 package.mjs / provenance.mjs 的 NIBI 子集：
 * - staging 树的必备文件门禁（requiredFiles 逐项在位）与安装体积实测；
 * - 包内资源描述 `nibi-tool-resource.json`（上游 zcode-tool-resource.json 的 NIBI 口径）
 *   与来源清单 `SOURCES.json`、许可汇总 `LICENSES/`；
 * - 归档产出（确定性 tar.gz）+ 未发布描述（entry.json，含 download 元数据）。
 * 上游的 Mach-O/ELF/PE 结构门禁、conda 闭包、路径门禁全套未移植（NIBI 本批为
 * win32-x64 资源先行，二进制全部来自官方发行物原样使用）；差异在 README 说明。
 */
import { copyFile, mkdir, mkdtemp, readFile, readdir, rm, stat, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { packTarGz } from "./tar.mjs";
import { archiveCdnPath, parseResourceEntry } from "./schema.mjs";

export async function makeWorkDir(root, prefix) {
  await mkdir(root, { recursive: true });
  return mkdtemp(join(root, prefix));
}

/** 实测安装体积：staging 树全部普通文件的字节数总和（跟随点：不含符号链接目标）。 */
export async function measureInstalledSizeBytes(rootPath) {
  let total = 0;
  const stack = [rootPath];
  while (stack.length) {
    const current = stack.pop();
    const entries = await readdir(current, { withFileTypes: true });
    for (const entry of entries) {
      const child = join(current, entry.name);
      if (entry.isDirectory()) {
        stack.push(child);
        continue;
      }
      if (entry.isFile()) total += (await stat(child)).size;
    }
  }
  return total;
}

/** requiredFiles 门禁：逐项必须是 staging 树内的普通文件/目录。 */
export async function checkRequiredFiles(stagingDir, requiredFiles) {
  const missing = [];
  for (const relativePath of requiredFiles) {
    const target = join(stagingDir, ...relativePath.split("/"));
    const exists = await stat(target)
      .then((s) => s.isFile() || s.isDirectory())
      .catch(() => false);
    if (!exists) missing.push(relativePath);
  }
  if (missing.length) {
    throw new Error(
      `必备文件缺失 (${missing.length}/${requiredFiles.length}):\n  ${missing.join("\n  ")}`,
    );
  }
}

/**
 * 把 wheel dist-info 里的许可文件收集进 <staging>/LICENSES/<dist>.dist-info/...
 * （上游 python 资源的 LICENSES 形态）。返回收集到的相对路径列表。
 */
export async function collectWheelLicenses(sitePackagesDir, licensesDir) {
  const collected = [];
  const distInfos = (await readdir(sitePackagesDir, { withFileTypes: true }))
    .filter((entry) => entry.isDirectory() && entry.name.endsWith(".dist-info"))
    .map((entry) => entry.name);
  for (const distInfo of distInfos) {
    const sourceDir = join(sitePackagesDir, distInfo);
    const candidates = [];
    // licenses/ 子树整体 + 顶层 LICENSE*/COPYING*/NOTICE*/AUTHORS* 文件。
    const licensesSubdir = join(sourceDir, "licenses");
    const licensesSubdirEntries = await readdir(licensesSubdir, { withFileTypes: true }).catch(
      () => [],
    );
    for (const entry of licensesSubdirEntries) {
      // 只收普通文件（个别 wheel 的 licenses/ 里有符号链接，PBS 环境里目标可能不存在）。
      if (!entry.isFile()) continue;
      candidates.push({ path: join("licenses", entry.name), isDir: false });
    }
    for (const entry of await readdir(sourceDir, { withFileTypes: true })) {
      if (!entry.isFile()) continue;
      if (/^(licen[cs]e|copying|notice|authors|copyright)/i.test(entry.name)) {
        candidates.push({ path: entry.name, isDir: false });
      }
    }
    for (const candidate of candidates) {
      const source = join(sourceDir, ...candidate.path.split("/"));
      const target = join(licensesDir, distInfo, ...candidate.path.split("/"));
      if (candidate.isDir) continue; // 子目录不递归（wheel licenses 子树都是普通文件）
      await mkdir(dirnameOf(target), { recursive: true });
      await copyFile(source, target);
      collected.push(`LICENSES/${distInfo}/${candidate.path.replace(/\\/gu, "/")}`);
    }
  }
  return collected;
}

function dirnameOf(path) {
  // join() 在 Windows 上产出反斜杠路径；统一用 path.dirname（两种分隔符都认）。
  return dirname(path);
}

/**
 * 产出归档与未发布条目描述（上游 packageResource + publish.mjs 的 NIBI 子集）：
 * - 打 staging 树为确定性 tar.gz 到 `<outputDir>/preinstalled-tools/<toolId>/<resourceId>.tar.gz`；
 * - 校验资源条目 schema（zod，与共享 download 字段对齐）；
 * - 写 `<outputDir>/preinstalled-tools/<toolId>/entry.json`（含 download 元数据与制作记录）。
 * 归档已存在时直接拒绝（照上游：工具拒绝覆盖已有归档；重跑请先清输出目录或用 --resume）。
 */
export async function packageResource({ stagingDir, outputDir, resource, log = () => {} }) {
  // 先过 schema（不含 download：download 由本函数实测产出）。
  parseResourceEntry({
    ...resource,
    download: {
      format: "tar.gz",
      sizeBytes: 1,
      sha256: "0".repeat(64),
      path: archiveCdnPath(resource.toolId, resource.resourceId),
    },
  });
  const archiveDir = join(outputDir, "preinstalled-tools", resource.toolId);
  await mkdir(archiveDir, { recursive: true });
  const archivePath = join(archiveDir, `${resource.resourceId}.tar.gz`);
  const existing = await stat(archivePath)
    .then((s) => s.isFile())
    .catch(() => false);
  if (existing) {
    if (process.env.NIBI_PREINSTALLED_ALLOW_OVERWRITE === "1") {
      await rm(archivePath, { force: true });
    } else {
      throw new Error(
        `归档已存在，拒绝覆盖（重跑请清输出目录或设 NIBI_PREINSTALLED_ALLOW_OVERWRITE=1）: ${archivePath}`,
      );
    }
  }
  log.info(`开始打包归档: ${archivePath}`);
  const archive = await packTarGz({ sourcePath: stagingDir, outputPath: archivePath, log });
  log.info(
    `归档完成: ${archive.sizeBytes} bytes sha256=${archive.sha256} entries=${archive.entryCount}`,
  );

  const download = {
    format: "tar.gz",
    sizeBytes: archive.sizeBytes,
    sha256: archive.sha256,
    path: archiveCdnPath(resource.toolId, resource.resourceId),
  };
  const entry = parseResourceEntry({ ...resource, download });
  const entryPath = join(archiveDir, "entry.json");
  await writeFile(
    entryPath,
    JSON.stringify({ ...entry, provenance: resource.provenance ?? null }, null, 2) + "\n",
  );
  return { entry, entryPath, archivePath, archive };
}

/** 包内资源描述文件（nibi-tool-resource.json）：归档内的自描述，含 requiredFiles 等门禁信息。 */
export async function writeResourceManifest(stagingDir, resource) {
  const { download: _download, provenance: _provenance, ...manifest } = resource;
  await writeFile(
    join(stagingDir, "nibi-tool-resource.json"),
    JSON.stringify(manifest, null, 2) + "\n",
  );
}

/** 包内 SOURCES.json：组件 → 固定来源 URL / sha256 / 包内许可路径。 */
export async function writeSourcesManifest(stagingDir, components) {
  await writeFile(join(stagingDir, "SOURCES.json"), JSON.stringify(components, null, 2) + "\n");
}

/** 记录每步制作状态（幂等 / 复跑依据，写输出目录不进仓）。 */
export async function writeBuildState(outputDir, toolId, state) {
  const path = join(outputDir, "preinstalled-tools", toolId, "build-state.json");
  await mkdir(dirnameOf(path), { recursive: true });
  await writeFile(
    path,
    JSON.stringify({ ...state, writtenAt: new Date().toISOString() }, null, 2) + "\n",
  );
  return path;
}

/** 读回归档目录里的 entry.json（catalog 汇总用）。 */
export async function readEntryJson(outputDir, toolId) {
  const path = join(outputDir, "preinstalled-tools", toolId, "entry.json");
  return JSON.parse(await readFile(path, "utf8"));
}
