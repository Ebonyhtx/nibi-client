/**
 * 制品 2：qpdf（win32-x64）。
 *
 * 来源：官方 GitHub Release（qpdf/qpdf v12.4.2）msvc64.zip，zip 摘要按官方 PGP 签名清单
 * qpdf-12.4.2.sha256 逐字节核对；许可文本取自同一 release 的官方源码归档。
 * 结构（NIBI 口径）：bin/ 只保留运行必需的 exe+dll（上游口径：不带头文件、静态库、
 * 文档或额外命令进资源——include/ 与 share/doc/ 全部不进）。
 *
 * 条目：qpdf → bin/qpdf.exe。运行检查：qpdf --version。
 */
import { cp, mkdir, readdir, rm } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { checkRequiredFiles, measureInstalledSizeBytes, packageResource, writeBuildState, writeResourceManifest, writeSourcesManifest } from "../common/assembly.mjs";
import { ensureRecipeInput, extractTarGz, extractZip, freshDir, loadRecipe, singleTopLevelDir } from "../common/toolkit.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));

/** bin 里必须保留的文件（qpdf.exe 的导入闭包 + 官方 zip 自带的运行时）。 */
const KEEP_BIN = [
  "qpdf.exe",
  "qpdf30.dll",
  "fix-qdf.exe",
  "zlib-flate.exe",
  "concrt140.dll",
  "msvcp140.dll",
  "msvcp140_1.dll",
  "msvcp140_2.dll",
  "msvcp140_atomic_wait.dll",
  "msvcp140_codecvt_ids.dll",
  "vcruntime140.dll",
  "vcruntime140_1.dll",
];

export const toolId = "qpdf";

export async function build(context, log) {
  const recipePath = join(HERE, "..", "recipes", "qpdf-win32-x64.json");
  const recipe = await loadRecipe(recipePath);
  const zip = await ensureRecipeInput({ recipe, recipePath, inputId: "qpdf-msvc64-zip", cacheDir: context.cacheDir, log });
  const sourceTar = await ensureRecipeInput({ recipe, recipePath, inputId: "qpdf-source-tar-gz", cacheDir: context.cacheDir, log });

  const workDir = await freshDir(join(context.workDir, toolId));
  const extractDir = join(workDir, "zip");
  await extractZip(zip.path, extractDir, log);
  const zipRoot = await singleTopLevelDir(extractDir);

  // 官方源码归档只取许可文本（GPL/Artistic）。
  const licenseDir = join(workDir, "source");
  await extractTarGz(sourceTar.path, licenseDir, log);
  const sourceRoot = await singleTopLevelDir(licenseDir);

  const stagingDir = join(workDir, "staging");
  await mkdir(join(stagingDir, "bin"), { recursive: true });
  await mkdir(join(stagingDir, "LICENSES", "qpdf"), { recursive: true });

  const binEntries = await readdir(join(zipRoot, "bin"), { withFileTypes: true });
  const kept = [];
  for (const entry of binEntries) {
    if (!entry.isFile() || !KEEP_BIN.includes(entry.name)) continue;
    await cp(join(zipRoot, "bin", entry.name), join(stagingDir, "bin", entry.name), { force: true });
    kept.push(`bin/${entry.name}`);
  }
  const missingBin = KEEP_BIN.filter((name) => !kept.includes(`bin/${name}`));
  if (missingBin.length) {
    throw new Error(`官方 zip 的 bin 里缺少预期文件: ${missingBin.join(", ")}`);
  }
  log.info(`bin 保留 ${kept.length} 个文件（include/ 与 share/doc/ 不进资源）`);

  // 许可：qpdf 主许可（Artistic-2.0 等）+ 源码树里的第三方许可文件。
  const licenseCollected = [];
  for (const name of (await readdir(sourceRoot, { withFileTypes: true }))) {
    if (!name.isFile()) continue;
    if (/^(licen[cs]e|copying|notice|authors|copyright|readme\.md)/i.test(name.name) === false) continue;
    if (/^readme\.md$/i.test(name.name)) continue;
    await cp(join(sourceRoot, name.name), join(stagingDir, "LICENSES", "qpdf", name.name), { force: true });
    licenseCollected.push(`LICENSES/qpdf/${name.name}`);
  }
  if (!licenseCollected.some((path) => /licen[cs]e/i.test(path))) {
    throw new Error("qpdf 源码归档里没有找到许可文件");
  }
  log.info(`许可收集: ${licenseCollected.join(", ")}`);

  const requiredFiles = [...kept, ...licenseCollected, "nibi-tool-resource.json", "SOURCES.json"];
  const resource = {
    toolId,
    displayName: "qpdf",
    resourceId: "qpdf-12.4.2-win32-x64-r1",
    version: "12.4.2",
    platforms: [{ platform: "win32", arch: "x64" }],
    binaryArch: "x64",
    installedSizeBytes: await measureInstalledSizeBytes(stagingDir),
    requiredFiles,
    rewrite: [],
    entries: [{ name: "qpdf", target: "bin/qpdf.exe", args: [], env: [] }],
    runtimeChecks: [
      { entry: "qpdf", args: ["--version"], expectedOutput: "qpdf version 12.4.2", timeoutMs: 10000 },
    ],
  };

  await writeResourceManifest(stagingDir, resource);
  await writeSourcesManifest(stagingDir, [
    { component: "qpdf", url: zip.url ?? recipe.inputs[0].url, sha256: zip.sha256, licenses: licenseCollected.filter((path) => path.startsWith("LICENSES/qpdf/")) },
    { component: "qpdf-source", url: recipe.inputs[1].url, sha256: sourceTar.sha256, licenses: [], note: "许可文本来源（不进运行载荷）" },
  ]);
  await checkRequiredFiles(stagingDir, requiredFiles);
  const { entry, archivePath } = await packageResource({ stagingDir, outputDir: context.outputDir, resource, log });

  let verification = "not-run";
  if (context.verify) {
    const { verifyArchive } = await import("../common/verify.mjs");
    const evidence = await verifyArchive({ archivePath, entry: JSON.parse(JSON.stringify(entry)), verifyDir: context.verifyDir });
    verification = evidence.results.map((result) => `${result.args.join(" ")} -> ok (${result.durationMs}ms)`).join("; ");
    await rm(evidence.unpackDir, { recursive: true, force: true });
  }
  await writeBuildState(context.outputDir, toolId, { resource: entry, inputs: [zip, sourceTar].map((item) => ({ url: item.url, sha256: item.sha256, sizeBytes: item.sizeBytes })), verification });
  log.info(`qpdf 制作完成: ${archivePath} (验证: ${verification})`);
}
