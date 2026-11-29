/**
 * 制品 5：LibreOffice（win32-x64）。
 *
 * 来源：TUNA 镜像的官方 MSI（stable 26.8.3 win x86-64；上游用 26.8.1，该版本已移出
 * stable 目录，NIBI 取同一稳定线的当前补丁版）。制作方式照上游 Windows 路线：MSI
 * 管理解包（msiexec /a，无需管理员、不运行安装脚本）→ 整理目录 → 保留完整 LibreOffice
 * 树（上游 installedSizeBytes 1.6GB = 完整安装；requiredFiles 只有最小集）→ tar.gz。
 *
 * 裁剪口径（上游 win32-x64-r3 的 requiredFiles 反推）：完整 LibreOffice 树全保留
 * （program/、share/fonts/truetype/ 的 Noto CJK、program/ 内 VC 运行库 DLL 均在内）；
 * MSI 解包产生的中间目录层去掉，树根对齐到 LibreOffice/。
 *
 * 条目：nibi-soffice → LibreOffice/program/soffice.com（上游 zcode-soffice 的 NIBI 口径）。
 * 运行检查：-env:UserInstallation=${CHECK_TEMP_URL}/profile --headless --norestore --version。
 */
import { cp, mkdir, readdir, rename, rm, stat } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { runCommand } from "../common/exec.mjs";
import { checkRequiredFiles, measureInstalledSizeBytes, packageResource, writeBuildState, writeResourceManifest, writeSourcesManifest } from "../common/assembly.mjs";
import { ensureRecipeInput, freshDir, loadRecipe } from "../common/toolkit.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));

export const toolId = "libreoffice";

/** 在解包目录里找 program/soffice.bin 所在的根（MSI 解包目录表可能多一层壳）。 */
async function findLibreOfficeRoot(extractDir) {
  const stack = [extractDir];
  for (let depth = 0; stack.length && depth < 4; depth += 1) {
    const next = [];
    for (const current of stack) {
      const probe = join(current, "program", "soffice.bin");
      if (await stat(probe).then((s) => s.isFile()).catch(() => false)) return current;
      for (const entry of await readdir(current, { withFileTypes: true })) {
        if (entry.isDirectory()) next.push(join(current, entry.name));
      }
    }
    stack.push(...next);
  }
  throw new Error(`MSI 解包结果里找不到 program/soffice.bin: ${extractDir}`);
}

export async function build(context, log) {
  const recipePath = join(HERE, "..", "recipes", "libreoffice-win32-x64.json");
  const recipe = await loadRecipe(recipePath);
  const msi = await ensureRecipeInput({ recipe, recipePath, inputId: "libreoffice-msi", cacheDir: context.cacheDir, log });
  const notoSans = await ensureRecipeInput({ recipe, recipePath, inputId: "noto-sans-cjk-sc-regular", cacheDir: context.cacheDir, log });
  const notoSerif = await ensureRecipeInput({ recipe, recipePath, inputId: "noto-serif-cjk-sc-regular", cacheDir: context.cacheDir, log });

  const workDir = await freshDir(join(context.workDir, toolId));
  const extractDir = join(workDir, "msi-extract");
  await mkdir(extractDir, { recursive: true });
  // MSI 管理解包（admin extract）：解 CAB 里的文件，不运行安装脚本，不需要管理员。
  // msiexec 对混合斜杠路径会报 1619（打不开安装包），这里全部换成原生反斜杠路径。
  const nativeMsi = msi.path.replace(/\//gu, "\\");
  const nativeExtractDir = extractDir.replace(/\//gu, "\\");
  log.info("msiexec /a 管理解包（约 1-3 分钟）…");
  await runCommand(
    "C:/Windows/System32/msiexec.exe",
    ["/a", nativeMsi, "/qn", `TARGETDIR=${nativeExtractDir}`],
    { log, label: "msiexec-admin-extract", timeout: 600000 },
  );
  const sourceRoot = await findLibreOfficeRoot(extractDir);
  log.info(`LibreOffice 树根: ${sourceRoot}`);

  // staging 形态对齐上游 requiredFiles：<staging>/LibreOffice/program/...，
  // 不管 MSI 解包有没有多一层目录壳，统一把树内容收进 LibreOffice/。
  const stagingDir = join(workDir, "staging");
  const stagingLibreOffice = join(stagingDir, "LibreOffice");
  await mkdir(stagingLibreOffice, { recursive: true });
  for (const entry of await readdir(sourceRoot, { withFileTypes: true })) {
    // msiexec /a 会把 .msi 本体复制进 TARGETDIR 根（缓存文件按 sha256 命名、无扩展名），
    // 这份 376MB 的重复体不进资源。
    if (entry.isFile() && entry.name === msi.sha256) continue;
    await rename(join(sourceRoot, entry.name), join(stagingLibreOffice, entry.name));
  }
  await rm(extractDir, { recursive: true, force: true });

  // ---- 管理解包的目录表重定位（照上游 Win 路线整理）----
  // 1) WindowsFolder 组件（Fonts/）→ share/fonts/truetype/：便携树里 LibreOffice 直接可用的字体；
  // 2) System64Folder 的 x64 VC 运行库 → program/（exe 目录优先解析，上游 program/ 内 VC DLL 同款）；
  // 3) System/（32 位运行库）不进资源（x64 资源）。
  const windowsFonts = join(stagingLibreOffice, "Fonts");
  if (await stat(windowsFonts).then((s) => s.isDirectory()).catch(() => false)) {
    const fontsTarget = join(stagingLibreOffice, "share", "fonts", "truetype");
    await mkdir(fontsTarget, { recursive: true });
    for (const entry of await readdir(windowsFonts, { withFileTypes: true })) {
      await rename(join(windowsFonts, entry.name), join(fontsTarget, entry.name));
    }
    await rm(windowsFonts, { recursive: true, force: true });
    log.info(`Fonts/（WindowsFolder 组件）已并入 share/fonts/truetype`);
  }
  const system64 = join(stagingLibreOffice, "System64");
  const x64RuntimeDlls = [
    "concrt140.dll", "msvcp140.dll", "msvcp140_1.dll", "msvcp140_2.dll", "msvcp140_atomic_wait.dll",
    "msvcp140_codecvt_ids.dll", "vccorlib140.dll", "vcruntime140.dll", "vcruntime140_1.dll", "vcruntime140_threads.dll",
  ];
  for (const dll of x64RuntimeDlls) {
    const source = join(system64, dll);
    const present = await stat(source).then((s) => s.isFile()).catch(() => false);
    if (!present) throw new Error(`System64 缺少 VC 运行库 ${dll}（MSI 组件布局与预期不符）`);
    await rename(source, join(stagingLibreOffice, "program", dll));
  }
  await rm(system64, { recursive: true, force: true });
  await rm(join(stagingLibreOffice, "System"), { recursive: true, force: true });
  log.info(`x64 VC 运行库 ${x64RuntimeDlls.length} 个已入 program/（System/ 32 位不进资源）`);

  // Noto CJK 字体为显式补充输入（26.8.x MSI 不再捆绑，见 recipe provenance）。
  const fontsTarget = join(stagingLibreOffice, "share", "fonts", "truetype");
  await mkdir(fontsTarget, { recursive: true });
  for (const fontInput of [notoSans, notoSerif]) {
    await cp(fontInput.path, join(fontsTarget, fontInput.filename), { force: true });
  }
  log.info(`Noto CJK 补充字体已入 share/fonts/truetype: ${notoSans.filename}, ${notoSerif.filename}`);

  const version = "26.8.3";
  const requiredFiles = [
    "LibreOffice/program/soffice.com",
    "LibreOffice/program/soffice.bin",
    "LibreOffice/program/fundamental.ini",
    "LibreOffice/program/version.ini",
    "LibreOffice/share/fonts/truetype/NotoSansCJKsc-Regular.otf",
    "LibreOffice/share/fonts/truetype/NotoSerifCJKsc-Regular.otf",
    "LibreOffice/program/msvcp140.dll",
    "LibreOffice/program/vcruntime140.dll",
    "LibreOffice/program/vcruntime140_1.dll",
    "nibi-tool-resource.json",
    "SOURCES.json",
  ];
  const resource = {
    toolId,
    displayName: "LibreOffice",
    resourceId: `libreoffice-${version}-win32-x64-r1`,
    version,
    platforms: [{ platform: "win32", arch: "x64" }],
    binaryArch: "x64",
    installedSizeBytes: await measureInstalledSizeBytes(stagingDir),
    requiredFiles,
    rewrite: [],
    entries: [{ name: "nibi-soffice", target: "LibreOffice/program/soffice.com", args: [], env: [] }],
    runtimeChecks: [
      {
        entry: "nibi-soffice",
        args: ["-env:UserInstallation=${CHECK_TEMP_URL}/profile", "--headless", "--norestore", "--version"],
        expectedOutput: `LibreOffice ${version}`,
        timeoutMs: 60000,
      },
    ],
  };

  await writeResourceManifest(stagingDir, resource);
  await writeSourcesManifest(stagingDir, [
    {
      component: "libreoffice",
      url: msi.url,
      sha256: msi.sha256,
      sizeBytes: msi.sizeBytes,
      licenses: ["LibreOffice/LICENSE.html"],
      note: "MPL-2.0（LibreOffice 主体）+ LibreOffice NOTICE/CREDITS；MSI 官方来源（TUNA 镜像的 download.documentfoundation.org 同名文件）",
    },
    {
      component: "noto-sans-cjk-sc",
      url: notoSans.url,
      sha256: notoSans.sha256,
      sizeBytes: notoSans.sizeBytes,
      licenses: ["share/fonts/truetype/NotoSansCJKsc-Regular.otf"],
      note: "显式补充输入：notofonts/noto-cjk 固定提交（原样字体，未修改），补齐 26.8.x MSI 不再捆绑的 CJK 字体",
    },
    {
      component: "noto-serif-cjk-sc",
      url: notoSerif.url,
      sha256: notoSerif.sha256,
      sizeBytes: notoSerif.sizeBytes,
      licenses: ["share/fonts/truetype/NotoSerifCJKsc-Regular.otf"],
      note: "显式补充输入：notofonts/noto-cjk 固定提交（原样字体，未修改）",
    },
  ]);
  await checkRequiredFiles(stagingDir, requiredFiles);
  const { entry, archivePath } = await packageResource({ stagingDir, outputDir: context.outputDir, resource, log });

  let verification = "not-run";
  if (context.verify) {
    const { verifyArchive } = await import("../common/verify.mjs");
    const evidence = await verifyArchive({ archivePath, entry, verifyDir: context.verifyDir });
    verification = evidence.results.map((result) => `soffice --version -> ok (${result.durationMs}ms)`).join("; ");
    await rm(evidence.unpackDir, { recursive: true, force: true });
  }
  await writeBuildState(context.outputDir, toolId, {
    resource: entry,
    inputs: [msi, notoSans, notoSerif].map((item) => ({ url: item.url, sha256: item.sha256, sizeBytes: item.sizeBytes })),
    verification,
  });
  log.info(`libreoffice 制作完成: ${archivePath} (验证: ${verification})`);
}
