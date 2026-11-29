/**
 * 制品 3：Pandoc（win32-x64）。
 *
 * 来源：官方 GitHub Release（jgm/pandoc 3.13，与上游 win32-x64 资源同版本）windows zip。
 * 结构（NIBI 口径）：只取 pandoc.exe 与 COPYRIGHT.txt（上游口径：只提取 pandoc 与
 * COPYRIGHT；MANUAL.html 等文档不进资源）。GPL 源码归档的地址记进 SOURCES.json，
 * 发布阶段的源码存档归后续波次（上游同样不上传）。
 *
 * 条目：pandoc → pandoc.exe。运行检查：pandoc --version。
 */
import { cp, mkdir, rm } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { checkRequiredFiles, measureInstalledSizeBytes, packageResource, writeBuildState, writeResourceManifest, writeSourcesManifest } from "../common/assembly.mjs";
import { ensureRecipeInput, extractZip, freshDir, loadRecipe, singleTopLevelDir } from "../common/toolkit.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));

export const toolId = "pandoc";

export async function build(context, log) {
  const recipePath = join(HERE, "..", "recipes", "pandoc-win32-x64.json");
  const recipe = await loadRecipe(recipePath);
  const zip = await ensureRecipeInput({ recipe, recipePath, inputId: "pandoc-windows-zip", cacheDir: context.cacheDir, log });

  const workDir = await freshDir(join(context.workDir, toolId));
  const extractDir = join(workDir, "zip");
  await extractZip(zip.path, extractDir, log);
  const zipRoot = await singleTopLevelDir(extractDir);

  const stagingDir = join(workDir, "staging");
  await mkdir(join(stagingDir, "LICENSES", "pandoc"), { recursive: true });
  await cp(join(zipRoot, "pandoc.exe"), join(stagingDir, "pandoc.exe"), { force: true });
  await cp(join(zipRoot, "COPYRIGHT.txt"), join(stagingDir, "LICENSES", "pandoc", "COPYRIGHT.txt"), { force: true });
  log.info("pandoc.exe + COPYRIGHT.txt 已入 staging（MANUAL.html 不进资源）");

  const requiredFiles = ["pandoc.exe", "LICENSES/pandoc/COPYRIGHT.txt", "nibi-tool-resource.json", "SOURCES.json"];
  const resource = {
    toolId,
    displayName: "Pandoc",
    resourceId: "pandoc-3.13-win32-x64-r1",
    version: "3.13",
    platforms: [{ platform: "win32", arch: "x64" }],
    binaryArch: "x64",
    installedSizeBytes: await measureInstalledSizeBytes(stagingDir),
    requiredFiles,
    rewrite: [],
    entries: [{ name: "pandoc", target: "pandoc.exe", args: [], env: [] }],
    runtimeChecks: [
      { entry: "pandoc", args: ["--version"], expectedOutput: "pandoc 3.13", timeoutMs: 60000 },
    ],
  };

  await writeResourceManifest(stagingDir, resource);
  await writeSourcesManifest(stagingDir, [
    {
      component: "pandoc",
      url: zip.url,
      sha256: zip.sha256,
      licenses: ["LICENSES/pandoc/COPYRIGHT.txt"],
      note: "GPL-2.0+ / AGPL-3.0 许可见 COPYRIGHT.txt；随 GPL 资源的源码归档在发布阶段存档（https://hackage.haskell.org/package/pandoc-3.13/pandoc-3.13.tar.gz）",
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
  log.info(`pandoc 制作完成: ${archivePath} (验证: ${verification})`);
}
