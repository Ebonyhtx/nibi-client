/**
 * 制品 4：Poppler（win32-x64）。
 *
 * 来源：poppler-windows 社区 Release（oschwartz10612，官方 Windows 构建的社区分发；
 * 数模 manifest 的 foreign.githubPoppler 指向同一仓库）。上游 win32 用 conda-forge 的
 * 26.10.0，NIBI 取社区最新 26.09.0（版本差异记入 recipe provenance）。
 * 结构（对齐上游 win32 资源形态）：Library/bin（入口 + 全部运行时 DLL，含官方 zip 自带的
 * api-ms-* CRT shim）+ share/poppler（poppler-data 的运行数据四目录）+ LICENSES。
 * include/（开发头文件）与 share/man（手册页）不进资源。
 *
 * 条目：pdftoppm/pdftotext/pdfimages/pdfinfo（四个入口与上游一致），env 注入
 * POPPLER_DATADIR 指向包内 share/poppler（不依赖编译期路径）。运行检查用 -v
 * （上游语义：合并 stdout/stderr 取输出）。
 */
import { cp, mkdir, rm } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { checkRequiredFiles, measureInstalledSizeBytes, packageResource, writeBuildState, writeResourceManifest, writeSourcesManifest } from "../common/assembly.mjs";
import { ensureRecipeInput, extractZip, freshDir, loadRecipe, singleTopLevelDir } from "../common/toolkit.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));

export const toolId = "poppler";

const ENTRY_EXES = ["pdftoppm.exe", "pdftotext.exe", "pdfimages.exe", "pdfinfo.exe"];
const POPPLER_DATA_SUBDIRS = ["cMap", "cidToUnicode", "nameToUnicode", "unicodeMap"];

export async function build(context, log) {
  const recipePath = join(HERE, "..", "recipes", "poppler-win32-x64.json");
  const recipe = await loadRecipe(recipePath);
  const zip = await ensureRecipeInput({ recipe, recipePath, inputId: "poppler-windows-zip", cacheDir: context.cacheDir, log });

  const workDir = await freshDir(join(context.workDir, toolId));
  const extractDir = join(workDir, "zip");
  await extractZip(zip.path, extractDir, log);
  const zipRoot = await singleTopLevelDir(extractDir);

  const stagingDir = join(workDir, "staging");
  await mkdir(join(stagingDir, "Library", "bin"), { recursive: true });
  await cp(join(zipRoot, "Library", "bin"), join(stagingDir, "Library", "bin"), { recursive: true, force: true });
  for (const name of ENTRY_EXES) {
    const present = await (await import("node:fs/promises")).stat(join(zipRoot, "Library", "bin", name)).catch(() => null);
    if (!present) throw new Error(`官方 zip 缺少入口 ${name}`);
  }
  // poppler-data：只取运行数据四目录 + 许可文本（CMakeLists/Makefile/pc 等构建文件不进）。
  const dataRoot = join(zipRoot, "share", "poppler");
  const licensesDir = join(stagingDir, "LICENSES", "poppler-data");
  await mkdir(licensesDir, { recursive: true });
  const dataCollected = [];
  for (const subdir of POPPLER_DATA_SUBDIRS) {
    await cp(join(dataRoot, subdir), join(stagingDir, "share", "poppler", subdir), { recursive: true, force: true });
    dataCollected.push(`share/poppler/${subdir}`);
  }
  for (const name of ["COPYING", "COPYING.adobe", "COPYING.gpl2", "COPYING.gpl3"]) {
    await cp(join(dataRoot, name), join(licensesDir, name), { force: true }).catch(() => {
      log.warn(`poppler-data 许可文件缺失（不阻塞）：${name}`);
    });
  }
  log.info(`poppler-data 四目录已入 staging: ${dataCollected.join(", ")}`);

  const requiredFiles = [
    "Library/bin/pdfinfo.exe",
    "Library/bin/pdftotext.exe",
    "Library/bin/pdftoppm.exe",
    "Library/bin/pdfimages.exe",
    "share/poppler/cMap/Adobe-GB1/UniGB-UCS2-H",
    "share/poppler/cidToUnicode/Adobe-GB1",
    "share/poppler/nameToUnicode/Greek",
    "share/poppler/unicodeMap/GBK",
    "nibi-tool-resource.json",
    "SOURCES.json",
  ];
  const version = "26.09.0";
  const popplerDataDirEnv = { name: "POPPLER_DATADIR", action: "set", value: "${INSTALL_DIR}/share/poppler" };
  const resource = {
    toolId,
    displayName: "Poppler",
    resourceId: `poppler-${version}-win32-x64-r1`,
    version,
    platforms: [{ platform: "win32", arch: "x64" }],
    binaryArch: "x64",
    installedSizeBytes: await measureInstalledSizeBytes(stagingDir),
    requiredFiles,
    rewrite: [],
    entries: ENTRY_EXES.map((exe) => ({
      name: exe.replace(/\.exe$/u, ""),
      target: `Library/bin/${exe}`,
      args: [],
      env: [popplerDataDirEnv],
    })),
    runtimeChecks: [
      { entry: "pdftoppm", args: ["-v"], expectedOutput: `pdftoppm version ${version}`, timeoutMs: 60000 },
      { entry: "pdftotext", args: ["-v"], expectedOutput: `pdftotext version ${version}`, timeoutMs: 60000 },
      { entry: "pdfinfo", args: ["-v"], expectedOutput: `pdfinfo version ${version}`, timeoutMs: 60000 },
      { entry: "pdfimages", args: ["-v"], expectedOutput: `pdfimages version ${version}`, timeoutMs: 60000 },
    ],
  };

  await writeResourceManifest(stagingDir, resource);
  await writeSourcesManifest(stagingDir, [
    {
      component: "poppler",
      url: zip.url,
      sha256: zip.sha256,
      licenses: [],
      note: "poppler GPL-2.0/GPL-3.0 许可与 poppler-data 许可随资源分发（LICENSES/poppler-data/）；源码在发布阶段存档",
    },
  ]);
  await checkRequiredFiles(stagingDir, requiredFiles);
  const { entry, archivePath } = await packageResource({ stagingDir, outputDir: context.outputDir, resource, log });

  let verification = "not-run";
  if (context.verify) {
    const { verifyArchive } = await import("../common/verify.mjs");
    const evidence = await verifyArchive({ archivePath, entry, verifyDir: context.verifyDir });
    verification = evidence.results.map((result) => `${result.args.join(" ")} -> ok (${result.durationMs}ms)`).join("; ");
    await rm(evidence.unpackDir, { recursive: true, force: true });
  }
  await writeBuildState(context.outputDir, toolId, { resource: entry, inputs: [{ url: zip.url, sha256: zip.sha256, sizeBytes: zip.sizeBytes }], verification });
  log.info(`poppler 制作完成: ${archivePath} (验证: ${verification})`);
}
