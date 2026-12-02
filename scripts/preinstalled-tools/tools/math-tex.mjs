/**
 * 制品 7：nibi-math-tex（TeX 制品，win32-x64，新增）。
 *
 * 来源与做法（照数模 manifest L2 的清华 tlnet 路线）：
 * - install-tl.zip（清华 tlnet）→ profile 固定 scheme-basic、自管目录（TEXDIR/TEXMFLOCAL/
 *   TEXMFSYSCONFIG/TEXMFSYSVAR 都进 staging 树）、无文档无源码；
 * - tlmgr 从同一 tlnet 装 manifest L2.texPackages 的 36 项（去重后 35 个 tlmgr 包名，
 *   tools 出现 3 次对应 array.sty/bm.sty 等多个探针）；
 * - tlmgr update --self --all 整树同步（manifest 提示：装完宏包必须整树同步重建格式，
 *   否则撞「Mismatched LaTeX support files detected」）；
 * - 打包整个 TEXDIR 树（bin/windows + texmf-dist + texmf-var；kpathsea 按二进制相邻目录
 *   解析 texmf 树，移动安装无需 env）。
 *
 * 条目：xelatex / kpsewhich（数模插件探测的两个程序）→ bin/windows/*.exe。
 * 运行检查：36 个探针文件逐个 kpsewhich（输出包含探针文件名即通过）+ xelatex --version。
 */
import { readFile, rm, stat, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { runCommand } from "../common/exec.mjs";
import {
  checkRequiredFiles,
  measureInstalledSizeBytes,
  packageResource,
  writeBuildState,
  writeResourceManifest,
  writeSourcesManifest,
} from "../common/assembly.mjs";
import {
  ensureRecipeInput,
  extractZip,
  freshDir,
  loadRecipe,
  singleTopLevelDir,
} from "../common/toolkit.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
/** 数模插件 environment-manifest.json L2.texPackages 快照（package + 探针文件，只读参照）。 */
const TEX_PACKAGES = [
  { package: "ctex", probe: "ctex.sty" },
  { package: "geometry", probe: "geometry.sty" },
  { package: "longtable", probe: "longtable.sty" },
  { package: "tools", probe: "array.sty" },
  { package: "ragged2e", probe: "ragged2e.sty" },
  { package: "booktabs", probe: "booktabs.sty" },
  { package: "tabularx", probe: "tabularx.sty" },
  { package: "zhnumber", probe: "zhnumber.sty" },
  { package: "cprotect", probe: "cprotect.sty" },
  { package: "tocloft", probe: "tocloft.sty" },
  { package: "xecjk", probe: "xeCJK.sty" },
  { package: "fontspec", probe: "fontspec.sty" },
  { package: "pgf", probe: "tikz.sty" },
  { package: "cleveref", probe: "cleveref.sty" },
  { package: "amsmath", probe: "amsmath.sty" },
  { package: "amsfonts", probe: "amssymb.sty" },
  { package: "mathtools", probe: "mathtools.sty" },
  { package: "tools", probe: "bm.sty" },
  { package: "algorithm2e", probe: "algorithm2e.sty" },
  { package: "ifoddpage", probe: "ifoddpage.sty" },
  { package: "relsize", probe: "relsize.sty" },
  { package: "lastpage", probe: "lastpage.sty" },
  { package: "gbt7714", probe: "gbt7714.sty" },
  { package: "fandol", probe: "FandolKai-Regular.otf" },
  { package: "placeins", probe: "placeins.sty" },
  { package: "caption", probe: "caption.sty" },
  { package: "enumitem", probe: "enumitem.sty" },
  { package: "fancyhdr", probe: "fancyhdr.sty" },
  { package: "listings", probe: "listings.sty" },
  { package: "multirow", probe: "multirow.sty" },
  { package: "bigfoot", probe: "suffix.sty" },
  { package: "appendix", probe: "appendix.sty" },
  { package: "mdframed", probe: "mdframed.sty" },
  { package: "needspace", probe: "needspace.sty" },
  { package: "ulem", probe: "ulem.sty" },
  { package: "zref", probe: "zref-abspage.sty" },
];
/**
 * scheme-basic 不含 XeTeX（实测 2026-11-30：装完只有 105 个二进制，无 xelatex.exe），
 * 而数模链路是 XeLaTeX（manifest L2 用 xelatex + xeCJK）——在探针包之外补装 xetex 与
 * xdvipdfmx（上游 manifest 路线用的是 scheme-small，NIBI 按任务口径 scheme-basic + 补这两包）。
 */
const EXTRA_TLMGR_PACKAGES = ["xetex"];
/**
 * manifest 探针里这三个名字在 TL2026 的 tlnet 里不是独立 tlmgr 包（2026-11-30 实测
 * "package not present in repository"）：longtable.sty / tabularx.sty 都由 tools 包提供
 * （manifest 的探针表原本就把两个 bm.sty/数组写为 tools），xdvipdfmx 二进制已并入
 * xetex 包。探针（kpsewhich 找 .sty）保留不变，只从安装清单里剔除这三个名字。
 */
const NOT_A_PACKAGE_IN_TL2026 = ["longtable", "tabularx", "xdvipdfmx"];
const UNIQUE_TLMGR_PACKAGES = [
  ...new Set([...TEX_PACKAGES.map((item) => item.package), ...EXTRA_TLMGR_PACKAGES]),
].filter((name) => !NOT_A_PACKAGE_IN_TL2026.includes(name));

export const toolId = "nibi-math-tex";

export async function build(context, log) {
  const recipePath = join(HERE, "..", "recipes", "nibi-math-tex-win32-x64.json");
  const recipe = await loadRecipe(recipePath);
  const installer = await ensureRecipeInput({
    recipe,
    recipePath,
    inputId: "install-tl-zip",
    cacheDir: context.cacheDir,
    log,
  });

  const workDir = await freshDir(join(context.workDir, toolId));
  const unpackDir = join(workDir, "install-tl");
  await extractZip(installer.path, unpackDir, log);
  // tlnet 的 zip 解包成带日期的顶层目录（如 install-tl-20261129/），取唯一顶层目录。
  const installTlDir = await singleTopLevelDir(unpackDir);
  if (
    !(await stat(join(installTlDir, "install-tl"))
      .then((s) => s.isFile())
      .catch(() => false))
  ) {
    throw new Error(`install-tl.zip 解包结果缺少 install-tl: ${unpackDir}`);
  }

  const stagingDir = join(workDir, "staging");
  const texDir = join(stagingDir, "texlive");
  const profilePath = join(workDir, "nibi-math-tex.profile");
  // profile：scheme-basic + 自管树全进 staging；HOME/USER 目录也在包内，安装后即只读。
  const windowsPaths = [
    texDir,
    join(texDir, "texmf-local"),
    join(texDir, "texmf-config"),
    join(texDir, "texmf-var"),
    join(stagingDir, "tex-home"),
  ].map((p) => p.replace(/\//gu, "\\"));
  await writeFile(
    profilePath,
    [
      "selected_scheme scheme-basic",
      `TEXDIR ${windowsPaths[0]}`,
      `TEXMFLOCAL ${windowsPaths[1]}`,
      `TEXMFSYSCONFIG ${windowsPaths[2]}`,
      `TEXMFSYSVAR ${windowsPaths[3]}`,
      `TEXMFHOME ${windowsPaths[4]}`,
      "option_doc 0",
      "option_src 0",
      "option_adjustrepo 0",
      "option_w32_multi_user 0",
      "instopt_adjustpath 0",
      "instopt_adjustrepo 0",
      "instopt_write18_restricted 1",
      "portable 1",
      "",
    ].join("\n"),
  );
  log.info("install-tl 开始（scheme-basic + 0 文档/源码，约 3-8 分钟）…");
  // Windows 用发行包自带的 wrapper（内部解 tlperl），不经 shell。
  const wrapperCandidates = [
    join(installTlDir, "install-tl-windows.bat"),
    join(installTlDir, "install-tl-windows.exe"),
  ];
  let wrapper = null;
  for (const candidate of wrapperCandidates) {
    if (
      await stat(candidate)
        .then((s) => s.isFile())
        .catch(() => false)
    ) {
      wrapper = candidate;
      break;
    }
  }
  if (!wrapper) throw new Error("install-tl.zip 里没有 install-tl-windows 包装器");
  // install-tl 用 zip 自带的 tlperl 直跑（.bat 要经 cmd 引号转义，perl.exe 直调最稳）。
  const tlperl = join(installTlDir, "tlpkg", "tlperl", "bin", "perl.exe");
  if (
    !(await stat(tlperl)
      .then((s) => s.isFile())
      .catch(() => false))
  ) {
    throw new Error(`install-tl.zip 里没有自带 tlperl: ${tlperl}`);
  }
  await runCommand(
    tlperl,
    [
      join(installTlDir, "install-tl"),
      "--profile",
      profilePath,
      "--no-interaction",
      "--repository",
      recipe.tex.tlmgrRepository,
    ],
    {
      log,
      label: "install-tl-scheme-basic",
      timeout: 1800000,
      env: { ...process.env, PERL5LIB: join(installTlDir, "tlpkg", "tlperl", "lib") },
    },
  );
  const binDir = join(texDir, "bin", "windows");
  // scheme-basic 装完没有 xelatex（见 EXTRA_TLMGR_PACKAGES 注释）：xetex 由 tlmgr 补装后再检查。

  // tlmgr 装 36 项探针对应的 tlmgr 包（去重 35 个）+ xetex/xdvipdfmx，再整树同步重建格式。
  // 直调 tlperl + tlmgr.pl（等价于 tlmgr.bat 内部的调用；绕开 .bat 的 cmd 引号转义问题）。
  // PATH 需前置 tlperlin 与 bin\windows（tlmgr.pl 第 86 行检查 bindir 必须在 PATH 里）。
  const tlroot = texDir.replace(/\//gu, "\\");
  const runTlmgr = (args, label, timeout) =>
    runCommand(
      join(installTlDir, "tlpkg", "tlperl", "bin", "perl.exe"),
      [join(texDir, "texmf-dist", "scripts", "texlive", "tlmgr.pl"), ...args],
      {
        log,
        label,
        timeout,
        env: {
          ...process.env,
          PATH: `${tlroot}\\tlpkg\\tlperl\\bin;${tlroot}\\bin\\windows;${process.env.PATH ?? ""}`,
          PERL5LIB: `${tlroot}\\tlpkg\\tlperl\\lib`,
        },
      },
    );
  await runTlmgr(
    ["--repository", recipe.tex.tlmgrRepository, "install", ...UNIQUE_TLMGR_PACKAGES],
    "tlmgr-install-37-packages",
    1800000,
  );
  if (
    !(await stat(join(binDir, "xelatex.exe"))
      .then((s) => s.isFile())
      .catch(() => false))
  ) {
    throw new Error(`tlmgr 补装后仍没有 bin/windows/xelatex.exe: ${texDir}`);
  }
  log.info("tlmgr update --self --all（整树同步重建格式）…");
  await runTlmgr(["update", "--self", "--all"], "tlmgr-update-all", 3600000);

  // mktexlsr 已由 tlmgr 维护；fmtutil 在 update 时重建。给 xelatex 一个可用性冒烟。
  const version =
    (await readFile(join(texDir, "install-tl"), "utf8").catch(() => "")).match(
      /release\s*=\s*TeX Live (\d{4})/i,
    )?.[1] ?? String(new Date().getFullYear());
  log.info(`TeX Live 版本（install-tl 声明）: ${version}`);

  // 探针文件在包内的实际位置不定（texmf-dist/tex/... 或 fonts/opentype），构建期用
  // kpsewhich 逐个验证并把真实相对路径写进 requiredFiles（打包后验收再跑一遍 36 探针）。
  const kpsewhich = join(binDir, "kpsewhich.exe");
  const probeEvidence = [];
  for (const item of TEX_PACKAGES) {
    const probe = item.probe;
    const result = await runCommand(kpsewhich, [probe], {
      log: { info: () => {}, warn: () => {} },
      label: `kpsewhich ${probe}`,
      timeout: 30000,
    }).catch((error) => {
      throw new Error(
        `探针 ${probe}（tlmgr 包 ${item.package}）在打包前 kpsewhich 找不到: ${error.message.split("\n")[0]}`,
      );
    });
    const foundPath = result.stdout.trim().split(/\r?\n/)[0].replace(/\\/gu, "/");
    // kpsewhich 输出正斜杠形式且盘符可能小写；把 TEXDIR 前缀不区分大小写地剥掉。
    const texDirPosix = texDir.replace(/\\/gu, "/");
    const escaped = texDirPosix.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");
    const stripped = foundPath.replace(new RegExp(`^${escaped}/?`, "iu"), "").replace(/^\/+/, "");
    probeEvidence.push({ package: item.package, probe, foundAt: stripped });
  }
  log.info(`36 个探针全部通过 kpsewhich（tlmgr 包 ${UNIQUE_TLMGR_PACKAGES.length} 个去重）`);
  const requiredFilesFinal = [
    "texlive/bin/windows/xelatex.exe",
    "texlive/bin/windows/kpsewhich.exe",
    "texlive/install-tl",
    "nibi-tool-resource.json",
    "SOURCES.json",
    ...probeEvidence.map((item) => `texlive/${item.foundAt.replace(/^\/+/u, "")}`),
  ];

  const resource = {
    toolId,
    displayName: "数学建模 TeX Live",
    resourceId: `nibi-math-tex-${version}-win32-x64-r1`,
    version,
    platforms: [{ platform: "win32", arch: "x64" }],
    binaryArch: "x64",
    installedSizeBytes: 0,
    requiredFiles: requiredFilesFinal,
    rewrite: [],
    entries: [
      { name: "xelatex", target: "texlive/bin/windows/xelatex.exe", args: [], env: [] },
      { name: "kpsewhich", target: "texlive/bin/windows/kpsewhich.exe", args: [], env: [] },
    ],
    runtimeChecks: [
      ...TEX_PACKAGES.map((item) => ({
        entry: "kpsewhich",
        args: [item.probe],
        expectedOutput: item.probe,
        timeoutMs: 30000,
      })),
      { entry: "xelatex", args: ["--version"], expectedOutput: "XeTeX", timeoutMs: 60000 },
    ],
  };
  resource.installedSizeBytes = await measureInstalledSizeBytes(stagingDir);

  await writeResourceManifest(stagingDir, resource);
  await writeSourcesManifest(stagingDir, [
    {
      component: "texlive-install-tl",
      url: installer.url,
      sha256: installer.sha256,
      sizeBytes: installer.sizeBytes,
      licenses: ["texlive/LICENSE.CTAN", "texlive/install-tl"],
      note: "清华 tlnet 的 install-tl（TeX Live 自由软件许可集合）；tlmgr 包从同一 tlnet 安装（包清单见 nibi-tool-resource.json runtimeChecks 的 36 探针）",
    },
  ]);
  await checkRequiredFiles(stagingDir, requiredFilesFinal);
  const { entry, archivePath } = await packageResource({
    stagingDir,
    outputDir: context.outputDir,
    resource,
    log,
  });

  let verification = "not-run";
  if (context.verify) {
    const { verifyArchive } = await import("../common/verify.mjs");
    const evidence = await verifyArchive({ archivePath, entry, verifyDir: context.verifyDir });
    const failedProbeOutput = evidence.results.find((result) => !result.ok);
    if (failedProbeOutput)
      throw new Error(`验收探针失败: ${JSON.stringify(failedProbeOutput.args)}`);
    verification = `${evidence.results.length} 项运行检查全过（36 探针 + xelatex --version）`;
    await rm(evidence.unpackDir, { recursive: true, force: true });
  }
  await writeBuildState(context.outputDir, toolId, {
    resource: entry,
    inputs: [{ url: installer.url, sha256: installer.sha256, sizeBytes: installer.sizeBytes }],
    tlmgrPackages: UNIQUE_TLMGR_PACKAGES,
    probeEvidence,
    verification,
  });
  log.info(`nibi-math-tex 制作完成: ${archivePath} (验证: ${verification})`);
}
