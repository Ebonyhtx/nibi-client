/**
 * 制品 6：nibi-math-venv（数模专用 venv，win32-x64，新增）。
 *
 * - 解释器：python.org 官方安装器 3.12.10（对齐数模锁的生成解释器：environment-manifest.json
 *   lockInterpreter "3.12.10"，tools/requirements-3.12.lock 头注「生成解释器：CPython 3.12.10
 *   (win-amd64)」），静默按用户安装进 staging/python（Include_doc/test/launcher/dev 关闭，
 *   不动系统 PATH/注册表全局项）。
 * - 依赖：数模插件 tools/requirements-3.12.lock（--require-hashes 逐 wheel 哈希核对，TUNA PyPI），
 *   装进 staging/venv（--system-site-packages --without-pip 的 venv，pip 借 base 的）。
 * - 结构与制品 1 同款：python/（base 解释器+EXTERNALLY-MANAGED）+ venv/（附加区形态）+
 *   nibi/constraints.txt + pyvenv.cfg 占位改写（/__nibi_math_venv_install__）。
 * - runtimeChecks：manifest L1 modules 逐包 import（17 个 import 名）+ pip --version。
 *
 * 条目：nibi-math-python → venv/Scripts/python.exe。
 */
import { copyFile, mkdir, readFile, readdir, rm, stat, writeFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { runCommand } from "../common/exec.mjs";
import { checkRequiredFiles, collectWheelLicenses, measureInstalledSizeBytes, packageResource, writeBuildState, writeResourceManifest, writeSourcesManifest } from "../common/assembly.mjs";
import { compileallUncheckedHash, removeScriptsExe, removeTestsDirs, removeFromRecords } from "../common/python-tree.mjs";
import { ensureRecipeInput, freshDir, loadRecipe } from "../common/toolkit.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const TUNA_PYPI = "https://pypi.tuna.tsinghua.edu.cn/simple";
/** 数模插件 environment-manifest.json L1.modules 的 import 名快照（只读参照，2026-11-30）。 */
const L1_MODULES = "numpy, pandas, scipy, sklearn, statsmodels, networkx, matplotlib, seaborn, scienceplots, adjustText, openpyxl, xlrd, docx, PIL, pypdf, sympy, pymoo";
/**
 * 数模插件 tools/requirements-3.12.lock 的路径（只读参照）。
 * 锁属于数模插件仓、不在本仓，所以不写死本机路径：由 NIBI_MATH_LOCK 指定，缺失即 fail-closed
 * （避免误用别的锁，或静默跳过 --require-hashes 的逐 wheel 哈希核对）。
 */
const MATH_LOCK_ENV = "NIBI_MATH_LOCK";

function resolveMathLockPath() {
  const configured = process.env[MATH_LOCK_ENV]?.trim();
  if (!configured) {
    throw new Error(
      `未配置数模锁文件：设置 ${MATH_LOCK_ENV} 指向数模插件 tools/requirements-3.12.lock（依赖按 --require-hashes 安装）`,
    );
  }
  return resolve(configured);
}

export const toolId = "nibi-math-venv";

export async function build(context, log) {
  const recipePath = join(HERE, "..", "recipes", "nibi-math-venv-win32-x64.json");
  const recipe = await loadRecipe(recipePath);
  const mathLockPath = resolveMathLockPath();
  const installer = await ensureRecipeInput({ recipe, recipePath, inputId: "python-org-3.12.10-amd64-exe", cacheDir: context.cacheDir, log });

  const workDir = await freshDir(join(context.workDir, toolId));
  const stagingDir = join(workDir, "staging");
  const stagingPython = join(stagingDir, "python");
  await mkdir(stagingPython, { recursive: true });

  // python.org 官方解释器 3.12.10：树用官方安装器的内嵌 MSI 管理解包拼装（msiexec /a）。
  // MSI 来源：官方安装器按用户安装时 Burn 写入的 Package Cache 副本
  //（%LOCALAPPDATA%\Package Cache\{GUID}v3.12.10150.0\*.msi，与安装器 sha256
  // 已核对版本 3.12.10150.0 同源）。原因（2026-11-30 实测）：本机注册表里有一个 3.12.10 的
  // per-user 安装记录（TargetDir 已被清理成空），同版本再跑 /quiet 全量安装会撞维护模式
  // 1603；管理解包不查安装状态、不需要管理员、不写注册表，也不动既有注册记录。
  const localAppData = process.env.LOCALAPPDATA?.trim() || join(homedir(), "AppData", "Local");
  const packageCacheRoot = join(localAppData, "Package Cache");
  const msiSources = [
    { msiName: "core.msi", guid: "9D09C9EF-A57C-422A-B79A-CC922079653A", required: true },
    { msiName: "exe.msi", guid: "0158093D-F809-455B-9429-6D16A4B5D118", required: true },
    { msiName: "lib.msi", guid: "DE12B597-D4BF-4B1B-BF5F-C5CE41AFBDFC", required: true },
    { msiName: "tcltk.msi", guid: "75485683-EF03-41E6-BF21-D1491694548C", required: false },
    { msiName: "pip.msi", guid: "CD0A1663-DC2D-41BD-89AF-E1089E841822", required: false },
  ];
  const msiRecords = [];
  const nativeTarget = stagingPython.replace(/\//gu, "\\");
  for (const { msiName, guid, required } of msiSources) {
    const msiPath = join(packageCacheRoot, `{${guid}}v3.12.10150.0`, msiName);
    if (!(await stat(msiPath).then((s) => s.isFile()).catch(() => false))) {
      if (required) throw new Error(`Package Cache 里没有必需的 ${msiName}（${msiPath}）`);
      log.warn(`Package Cache 里没有 ${msiName}（跳过，pip 用 ensurepip 兜底）`);
      continue;
    }
    // 缓存副本的 sha256 记入制作记录（来源登记见 SOURCES.json）。
    const msiSha256 = createHash("sha256").update(await readFile(msiPath)).digest("hex");
    log.info(`msiexec /a 解 ${msiName}（sha256=${msiSha256.slice(0, 16)}…）…`);
    try {
      await runCommand(
        "C:/Windows/System32/msiexec.exe",
        ["/a", msiPath.replace(/\//gu, "\\"), "/qn", `TARGETDIR=${nativeTarget}`],
        { log, label: `msiexec-admin-extract-${msiName}`, timeout: 300000 },
      );
    } catch (error) {
      // pip.msi 不支持管理解包（exit 1603）：pip 由标准库 ensurepip 离线兜底。
      if (required) throw error;
      log.warn(`${msiName} 管理解包失败（不阻塞，pip 走 ensurepip 兜底）: ${error.message.split("\n")[0]}`);
      continue;
    }
    msiRecords.push({ msiName, sourcePath: msiPath, sha256: msiSha256 });
  }
  if (!(await stat(join(stagingPython, "python.exe")).then((s) => s.isFile()).catch(() => false))) {
    throw new Error(`python.org MSI 管理解包没有产出 python.exe: ${stagingPython}`);
  }
  const interpreterVersion = await runCommand(
    join(stagingPython, "python.exe"),
    ["--version"],
    { log, label: "python-version" },
  );
  if (!interpreterVersion.stdout.includes("Python 3.12.10")) {
    throw new Error(`管理解包拼出的解释器不是 3.12.10: ${interpreterVersion.stdout.trim()}`);
  }
  // pip：pip.msi 的安装期自定义动作在管理解包里不跑，用标准库自带 ensurepip 离线装 pip。
  await runCommand(
    join(stagingPython, "python.exe"),
    ["-m", "ensurepip", "--default-pip"],
    { log, label: "ensurepip", timeout: 180000 },
  );

  const sitePackages = join(stagingPython, "Lib", "site-packages");
  const baseEnv = { ...process.env, PIP_DISABLE_PIP_VERSION_CHECK: "1", PIP_NO_CACHE_DIR: "1" };

  // 数模 venv：--system-site-packages --without-pip（pip 借 base 的，包写进 venv）。
  const venvDir = join(stagingDir, "venv");
  await runCommand(
    join(stagingPython, "python.exe"),
    ["-m", "venv", "--system-site-packages", "--without-pip", venvDir],
    { log, label: "venv-math", timeout: 120000 },
  );
  const venvPython = join(venvDir, "Scripts", "python.exe");
  // venv python.exe 会从 base site-packages 解析 pip，并把包装进 venv 的 site-packages。
  const lockContent = await readFile(mathLockPath, "utf8");
  if (!/生成解释器：CPython 3\.12\.10/.test(lockContent)) {
    throw new Error(`数模 3.12 锁不是 CPython 3.12.10 生成（解释器对齐失败）: ${mathLockPath}`);
  }
  await runCommand(
    venvPython,
    ["-m", "pip", "install", "--require-hashes", "-r", mathLockPath, "--index-url", TUNA_PYPI, "--no-warn-script-location"],
    { log, env: baseEnv, label: "pip-math-lock", timeout: 1800000 },
  );
  const venvScripts = join(venvDir, "Scripts");
  const venvScriptExes = (await readdir(venvScripts, { withFileTypes: true }))
    .filter((entry) => entry.isFile() && entry.name.toLowerCase().endsWith(".exe") && !/^python3?\d*\.exe$/i.test(entry.name))
    .map((entry) => entry.name);
  for (const name of venvScriptExes) {
    await rm(join(venvScripts, name), { force: true });
  }
  log.info(`venv/Scripts 里锁产生的入口 exe 已删 ${venvScriptExes.length} 个（pip 生成脚本写死构建路径）`);

  // base 的转化（与制品 1 同款）：删命令脚本 + tests 目录 + EXTERNALLY-MANAGED + compileall。
  const removedScripts = await removeScriptsExe(join(stagingPython, "Scripts"));
  const removedTests = await removeTestsDirs(sitePackages);
  const recordsRemoved = await removeFromRecords(sitePackages, [...removedScripts, ...removedTests]);
  await writeFile(
    join(stagingPython, "Lib", "EXTERNALLY-MANAGED"),
    "[externally-managed]\nError=这是 NIBI 数模插件的预装 Python。请用数模 venv（入口 nibi-math-python）安装包；直接向预装解释器安装会被拒绝（--break-system-packages 可绕过，不属于受支持的用法）。\n",
  );
  log.info(`删除命令脚本 ${removedScripts.length} 个、tests 目录 ${removedTests.length} 个（RECORD 同步移除 ${recordsRemoved} 条）`);
  await compileallUncheckedHash(join(stagingPython, "python.exe"), stagingDir, join(stagingDir, "python"), log, 600000);

  // pyvenv.cfg 重写为占位形态（venv 原文的 command/executable 行带着 staging 绝对路径，
  // 全量重生成比逐行替换干净）：Windows venv 启动器只需要 home（+ executable）。
  const overlayCfgPath = join(venvDir, "pyvenv.cfg");
  const originalCfg = await readFile(overlayCfgPath, "utf8");
  const pyVersion = originalCfg.match(/^version\s*=\s*(.+)$/mu)?.[1]?.trim() ?? recipe.python.version;
  const placeholderCfg = [
    "home = /__nibi_math_venv_install__/python",
    "include-system-site-packages = true",
    `version = ${pyVersion}`,
    "executable = /__nibi_math_venv_install__/python/python.exe",
    "",
  ].join("\n");
  await writeFile(overlayCfgPath, placeholderCfg);
  log.info(`venv/pyvenv.cfg 占位改写完成:\n${placeholderCfg.trim().split("\n").map((line) => `  ${line}`).join("\n")}`);

  // constraints：锁文件的 name==version 段（哈希留在锁里，约束用 == 固定预装版本）。
  const constraints = lockContent
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => /^[A-Za-z0-9_.-]+==/.test(line))
    .sort();
  await mkdir(join(stagingDir, "nibi"), { recursive: true });
  await writeFile(join(stagingDir, "nibi", "constraints.txt"), constraints.join("\n") + "\n");
  log.info(`nibi/constraints.txt: ${constraints.length} 个 == 约束（来自数模 3.12 锁）`);

  // 许可：base 自带 LICENSE.txt + venv site-packages 的 dist-info 许可收集。
  const licensesDir = join(stagingDir, "LICENSES");
  const baseLicense = join(stagingPython, "LICENSE.txt");
  const hasBaseLicense = await stat(baseLicense).then((s) => s.isFile()).catch(() => false);
  const collected = [];
  if (hasBaseLicense) {
    await mkdir(join(licensesDir, "python"), { recursive: true });
    await copyFile(baseLicense, join(licensesDir, "python", "LICENSE.cpython.txt"));
    collected.push("LICENSES/python/LICENSE.cpython.txt");
  }
  const wheelLicenses = await collectWheelLicenses(join(venvDir, "Lib", "site-packages"), licensesDir);
  collected.push(...wheelLicenses);
  log.info(`许可收集: base=${hasBaseLicense ? "LICENSE.cpython.txt" : "缺"} + venv wheel ${wheelLicenses.length} 个文件`);

  const requiredFiles = [
    "python/python.exe",
    "python/Lib/EXTERNALLY-MANAGED",
    "venv/Scripts/python.exe",
    "venv/pyvenv.cfg",
    "nibi/constraints.txt",
    "nibi-tool-resource.json",
    "SOURCES.json",
    ...collected,
  ];
  const resource = {
    toolId,
    displayName: "数学建模 Python 环境",
    resourceId: "nibi-math-venv-3.12.10-win32-x64-r1",
    version: "3.12.10",
    platforms: [{ platform: "win32", arch: "x64" }],
    binaryArch: "x64",
    installedSizeBytes: 0,
    requiredFiles,
    rewrite: [{ path: "venv/pyvenv.cfg", placeholder: "/__nibi_math_venv_install__", mode: "text" }],
    entries: [
      {
        name: "nibi-math-python",
        target: "venv/Scripts/python.exe",
        args: [],
        env: [
          { name: "PYTHONNOUSERSITE", action: "set", value: "1" },
          { name: "PIP_CONSTRAINT", action: "set", value: "${INSTALL_DIR_URL}/nibi/constraints.txt" },
          { name: "PYTHONHOME", action: "unset" },
        ],
      },
    ],
    runtimeChecks: [
      {
        entry: "nibi-math-python",
        args: ["-c", `import ${L1_MODULES}; print('nibi-math-venv-ok')`],
        expectedOutput: "nibi-math-venv-ok",
        timeoutMs: 180000,
      },
      { entry: "nibi-math-python", args: ["-m", "pip", "--version"], expectedOutput: "pip", timeoutMs: 30000 },
    ],
  };
  resource.installedSizeBytes = await measureInstalledSizeBytes(stagingDir);

  await writeResourceManifest(stagingDir, resource);
  await writeSourcesManifest(stagingDir, [
    {
      component: "cpython",
      url: recipe.inputs[0].url,
      sha256: installer.sha256,
      sizeBytes: installer.sizeBytes,
      licenses: hasBaseLicense ? ["LICENSES/python/LICENSE.cpython.txt"] : [],
      note: "python.org 官方 3.12.10 amd64 安装器（对齐数模锁生成解释器）；安装树由其内嵌 MSI（Burn Package Cache 副本，逐个 sha256 见 msiPayloads）管理解包拼装",
    },
    {
      component: "cpython-msi-payloads",
      msiPayloads: msiRecords,
      note: "官方安装器（版本 3.12.10150.0，安装器 sha256 见上一条）按用户安装时 Burn 缓存的官方 MSI 副本（%LOCALAPPDATA%\\Package Cache\\{GUID}v3.12.10150.0\\）",
    },
    {
      component: "math-modeling-requirements-3.12.lock",
      url: pathToFileURL(mathLockPath).href,
      licenses: wheelLicenses.slice(0, 40),
      note: "数模插件 tools/requirements-3.12.lock（--require-hashes 安装，TUNA PyPI；锁内每个 wheel 的 sha256 由 pip 逐字节核对）",
    },
  ]);
  await checkRequiredFiles(stagingDir, requiredFiles);
  const { entry, archivePath } = await packageResource({ stagingDir, outputDir: context.outputDir, resource, log });

  let verification = "not-run";
  if (context.verify) {
    const { verifyArchive } = await import("../common/verify.mjs");
    const evidence = await verifyArchive({ archivePath, entry, verifyDir: context.verifyDir });
    verification = evidence.results.map((result) => `ok (${result.durationMs}ms)`).join("; ");
    await rm(evidence.unpackDir, { recursive: true, force: true });
  }
  await writeBuildState(context.outputDir, toolId, {
    resource: entry,
    inputs: [{ url: installer.url, sha256: installer.sha256, sizeBytes: installer.sizeBytes }, ...msiRecords.map((m) => ({ msiName: m.msiName, sourcePath: m.sourcePath, sha256: m.sha256 }))],
    removedScripts,
    removedTests,
    venvScriptExesRemoved: venvScriptExes,
    verification,
  });
  log.info(`nibi-math-venv 制作完成: ${archivePath} (验证: ${verification})`);
}
