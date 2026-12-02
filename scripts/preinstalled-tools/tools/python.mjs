/**
 * 制品 1：Python（文档插件 venv，win32-x64）。
 *
 * 照上游 python 资源的制作法（docs/preinstalled-tools/python.md）：
 * - 解释器：python-build-standalone release 20261026 CPython 3.12.16
 *   install_only_stripped（与上游 win32-x64 资源同一构建）；
 * - 预装包：PyPI 官方 wheel（TUNA 镜像），先 download --only-binary :all: 到 wheelhouse
 *   并记录每个 wheel 的 sha256，再 --no-index --find-links 安装（与上游「按文件 SHA-256
 *   锁定、不使用源码包」同口径；NIBI 本批不锁版本号，用当次解析的最新稳定版并把
 *   实际结果写进包内 constraints.txt 与 SOURCES.json）；
 * - 上游转化逐条落实：删 pip 生成的命令脚本（Scripts\*.exe）并同步 RECORD；删
 *   site-packages 下名为 tests 的目录（任意深度，精确匹配）并同步 RECORD；
 *   EXTERNALLY-MANAGED 标记；compileall 强制转 unchecked-hash（PYTHONHASHSEED=0、
 *   -p 去掉 staging 前缀）；overlay 附加区（--system-site-packages --without-pip 的
 *   venv）+ pyvenv.cfg 占位改写（/__nibi_python_install__，text 模式）；
 * - 第三方库许可：同一 release 的 full 构建里取 python/licenses/（Node zstd + bsdtar
 *   流式接力，不整包展开）；wheel 许可从 dist-info 收集进 LICENSES/。
 *
 * 与上游的命名差异（NIBI 口径）：入口 zcode-python → nibi-python；constraints 目录
 * zcode/ → nibi/；资源描述 zcode-tool-resource.json → nibi-tool-resource.json；
 * 占位符 /__zcode_python_install__ → /__nibi_python_install__。
 */
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { cp, mkdir, readFile, readdir, rename, rm, stat, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { runCommand } from "../common/exec.mjs";
import {
  checkRequiredFiles,
  collectWheelLicenses,
  measureInstalledSizeBytes,
  packageResource,
  writeBuildState,
  writeResourceManifest,
  writeSourcesManifest,
} from "../common/assembly.mjs";
import {
  compileallUncheckedHash,
  removeScriptsExe,
  removeTestsDirs,
  removeFromRecords,
  writeExternallyManaged,
} from "../common/python-tree.mjs";
import { ensureRecipeInput, extractTarGz, freshDir, loadRecipe } from "../common/toolkit.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const TUNA_PYPI = "https://pypi.tuna.tsinghua.edu.cn/simple";

/** 上游 runtimeChecks 逐字核对出的预装包清单（PyPI 名）。 */
const PREINSTALLED_PACKAGES = [
  "openpyxl",
  "XlsxWriter",
  "defusedxml",
  "python-docx",
  "lxml",
  "reportlab",
  "pypdf",
  "pikepdf",
  "pdfplumber",
  "pypdfium2",
  "pdf2image",
  "Pillow",
  "python-pptx",
  "matplotlib",
  "pandas",
  "numpy",
];

const RUNTIME_IMPORT_MODULES =
  "openpyxl, xlsxwriter, defusedxml, docx, lxml, reportlab, pypdf, pikepdf, pdfplumber, pypdfium2, pdf2image, PIL, pptx, matplotlib, pandas, numpy";

export const toolId = "python";

function sha256File(path) {
  return new Promise((resolve, reject) => {
    const hash = createHash("sha256");
    const stream = createReadStream(path);
    stream.on("data", (chunk) => hash.update(chunk));
    stream.on("error", reject);
    stream.on("end", () => resolve(hash.digest("hex")));
  });
}

export async function build(context, log) {
  const recipePath = join(HERE, "..", "recipes", "python-win32-x64.json");
  const recipe = await loadRecipe(recipePath);
  const interpreter = await ensureRecipeInput({
    recipe,
    recipePath,
    inputId: "python-build-standalone-install-only-stripped",
    cacheDir: context.cacheDir,
    log,
  });
  const fullBuild = await ensureRecipeInput({
    recipe,
    recipePath,
    inputId: "python-build-standalone-full",
    cacheDir: context.cacheDir,
    log,
  });

  const workDir = await freshDir(join(context.workDir, toolId));
  const treeDir = join(workDir, "interpreter");
  await extractTarGz(interpreter.path, treeDir, log);
  // install_only tar 根就是 python/ 目录。
  const pythonRoot = join(treeDir, "python");
  if (
    !(await stat(join(pythonRoot, "python.exe"))
      .then((s) => s.isFile())
      .catch(() => false))
  ) {
    throw new Error(`解包结果缺少 python.exe: ${treeDir}`);
  }

  const stagingDir = join(workDir, "staging");
  await mkdir(stagingDir, { recursive: true });
  await rename(pythonRoot, join(stagingDir, "python"));
  const stagingPython = join(stagingDir, "python");
  const stagingPythonExe = join(stagingPython, "python.exe");
  const sitePackages = join(stagingPython, "Lib", "site-packages");

  // ---- 预装包：wheelhouse（TUNA）→ 记录 sha256 → 离线安装 ----
  const wheelhouse = join(workDir, "wheelhouse");
  await mkdir(wheelhouse, { recursive: true });
  const pipEnv = {
    ...process.env,
    PIP_DISABLE_PIP_VERSION_CHECK: "1",
    PIP_NO_CACHE_DIR: "1",
    PIP_DEFAULT_TIMEOUT: "120",
  };
  await runCommand(
    stagingPythonExe,
    [
      "-m",
      "pip",
      "download",
      "--only-binary",
      ":all:",
      "--dest",
      wheelhouse,
      "--index-url",
      TUNA_PYPI,
      ...PREINSTALLED_PACKAGES,
    ],
    { log, env: pipEnv, label: "pip-download-wheelhouse", timeout: 900000 },
  );
  const wheelFiles = (await readdir(wheelhouse)).filter((name) => name.endsWith(".whl"));
  const wheelHashes = [];
  for (const wheel of wheelFiles) {
    wheelHashes.push({ filename: wheel, sha256: await sha256File(join(wheelhouse, wheel)) });
  }
  log.info(`wheelhouse: ${wheelHashes.length} 个 wheel，全部 sha256 已记录`);
  await runCommand(
    stagingPythonExe,
    [
      "-m",
      "pip",
      "install",
      "--no-index",
      "--find-links",
      wheelhouse,
      "--no-warn-script-location",
      ...PREINSTALLED_PACKAGES,
    ],
    { log, env: pipEnv, label: "pip-install-preinstalled", timeout: 900000 },
  );

  // ---- 上游转化：删命令脚本、删 tests、EXTERNALLY-MANAGED ----
  const removedScripts = await removeScriptsExe(join(stagingPython, "Scripts"));
  const removedTests = await removeTestsDirs(sitePackages);
  const recordsRemoved = await removeFromRecords(sitePackages, [
    ...removedScripts,
    ...removedTests,
  ]);
  log.info(
    `删除命令脚本 ${removedScripts.length} 个、tests 目录 ${removedTests.length} 个（RECORD 同步移除 ${recordsRemoved} 条）`,
  );
  await writeExternallyManaged(
    stagingPython,
    "这是 NIBI 预装的 Python（文档插件专用）。请用附加区安装包：入口 nibi-python -m pip install <包>，包会写进附加区而不是预装区；直接向预装解释器安装会被拒绝（可加 --break-system-packages 绕过，不属于受支持的用法）。",
  );

  // ---- 字节码：unchecked-hash 全量预编译（PYTHONHASHSEED=0，-p 去 staging 前缀）----
  await compileallUncheckedHash(stagingPythonExe, stagingDir, join(stagingDir, "python"), log);

  // ---- 附加区 overlay venv（--system-site-packages --without-pip）----
  await runCommand(
    stagingPythonExe,
    ["-m", "venv", "--system-site-packages", "--without-pip", join(stagingDir, "overlay")],
    { log, label: "venv-overlay", timeout: 120000 },
  );
  // pyvenv.cfg 重写为占位形态（venv 原文的 command/executable 行带着 staging 绝对路径，
  // 全量重生成比逐行替换干净）：Windows venv 启动器只需要 home（+ executable）。
  const overlayCfgPath = join(stagingDir, "overlay", "pyvenv.cfg");
  const originalCfg = await readFile(overlayCfgPath, "utf8");
  const pyVersion =
    originalCfg.match(/^version\s*=\s*(.+)$/mu)?.[1]?.trim() ?? recipe.python.version;
  const placeholderCfg = [
    "home = /__nibi_python_install__/python",
    `include-system-site-packages = true`,
    `version = ${pyVersion}`,
    "executable = /__nibi_python_install__/python/python.exe",
    "",
  ].join("\n");
  await writeFile(overlayCfgPath, placeholderCfg);
  log.info(
    `overlay/pyvenv.cfg 占位改写完成:\n${placeholderCfg
      .trim()
      .split("\n")
      .map((line) => `  ${line}`)
      .join("\n")}`,
  );

  // ---- constraints（全部安装包 name==version，上游语义）----
  const freeze = await runCommand(stagingPythonExe, ["-m", "pip", "freeze", "--all"], {
    log,
    env: pipEnv,
    label: "pip-freeze",
  });
  const constraints = freeze.stdout
    .trim()
    .split(/\r?\n/)
    .filter((line) => line.trim() && !line.startsWith("-e"))
    .sort();
  await mkdir(join(stagingDir, "nibi"), { recursive: true });
  await writeFile(join(stagingDir, "nibi", "constraints.txt"), constraints.join("\n") + "\n");

  // ---- 许可：PBS full 构建的 python/licenses + wheel dist-info 收集 ----
  const licensesDir = join(stagingDir, "LICENSES");
  const pbsLicenseDir = join(workDir, "pbs-licenses");
  await mkdir(pbsLicenseDir, { recursive: true });
  {
    // Node zstd 流式解压 → bsdtar 从 stdin 只取 python/licenses/ 子树（不整包展开）。
    const { spawn } = await import("node:child_process");
    await new Promise((resolve, reject) => {
      const child = spawn(process.execPath, [
        join(HERE, "..", "common", "zstdcat.mjs"),
        fullBuild.path,
      ]);
      const tar = spawn(
        "C:/Windows/System32/tar.exe",
        ["-xf", "-", "-C", pbsLicenseDir, "python/licenses/*"],
        { stdio: ["pipe", "ignore", "pipe"] },
      );
      child.stdout.pipe(tar.stdin);
      let tarErr = "";
      tar.stderr.on("data", (chunk) => (tarErr += chunk.toString()));
      child.stderr.on("data", (chunk) => (tarErr += chunk.toString()));
      child.on("error", reject);
      tar.on("error", reject);
      tar.on("close", (code) =>
        code === 0
          ? resolve()
          : reject(new Error(`bsdtar 解 python/licenses 失败 (exit=${code}): ${tarErr}`)),
      );
    });
  }
  const licenseFiles = (await readdir(join(pbsLicenseDir, "python", "licenses"))).sort();
  await mkdir(join(licensesDir, "python"), { recursive: true });
  for (const name of licenseFiles) {
    await cp(join(pbsLicenseDir, "python", "licenses", name), join(licensesDir, "python", name), {
      force: true,
    });
  }
  log.info(`PBS full 构建许可: ${licenseFiles.join(", ")}`);
  const wheelLicenses = await collectWheelLicenses(sitePackages, licensesDir);
  log.info(`wheel dist-info 许可: ${wheelLicenses.length} 个文件`);

  const requiredFiles = [
    "python/python.exe",
    "python/Lib/EXTERNALLY-MANAGED",
    "overlay/Scripts/python.exe",
    "overlay/pyvenv.cfg",
    "nibi/constraints.txt",
    "nibi-tool-resource.json",
    "SOURCES.json",
    ...licenseFiles.map((name) => `LICENSES/python/${name}`),
  ];

  const resource = {
    toolId,
    displayName: "Python",
    resourceId: "python-3.12.16-20261026-win32-x64-r1",
    version: "3.12.16",
    platforms: [{ platform: "win32", arch: "x64" }],
    binaryArch: "x64",
    installedSizeBytes: 0, // 占位，装配前实测回填
    requiredFiles,
    rewrite: [
      { path: "overlay/pyvenv.cfg", placeholder: "/__nibi_python_install__", mode: "text" },
    ],
    entries: [
      {
        name: "nibi-python",
        target: "overlay/Scripts/python.exe",
        args: [],
        env: [
          { name: "PYTHONNOUSERSITE", action: "set", value: "1" },
          {
            name: "PIP_CONSTRAINT",
            action: "set",
            value: "${INSTALL_DIR_URL}/nibi/constraints.txt",
          },
          { name: "PYTHONHOME", action: "unset" },
        ],
      },
    ],
    runtimeChecks: [
      {
        entry: "nibi-python",
        args: ["-c", `import ${RUNTIME_IMPORT_MODULES}; print('nibi-python-ok')`],
        expectedOutput: "nibi-python-ok",
        timeoutMs: 180000,
      },
      {
        entry: "nibi-python",
        args: ["-m", "pip", "--version"],
        expectedOutput: "pip",
        timeoutMs: 30000,
      },
    ],
  };
  resource.installedSizeBytes = await measureInstalledSizeBytes(stagingDir);
  // requiredFiles 里 LICENSES/python/LICENSE.txt 与 full 构建的文件名集合取并集补齐。
  for (const name of licenseFiles) {
    if (!requiredFiles.includes(`LICENSES/python/${name}`))
      requiredFiles.push(`LICENSES/python/${name}`);
  }

  await writeResourceManifest(stagingDir, resource);
  await writeSourcesManifest(stagingDir, [
    {
      component: "cpython",
      url: recipe.inputs[0].url,
      sha256: interpreter.sha256,
      sizeBytes: interpreter.sizeBytes,
      licenses: licenseFiles.map((name) => `LICENSES/python/${name}`),
      note: "python-build-standalone release 20261026（CPython PSF-2.0 与第三方库许可见 LICENSES/python/）",
    },
    {
      component: "pypi-wheels",
      url: "https://pypi.tuna.tsinghua.edu.cn/simple",
      wheels: wheelHashes,
      licenses: wheelLicenses.slice(0, 40),
      note: `预装 wheel ${wheelHashes.length} 个（TUNA 镜像的 PyPI 官方 wheel），全部 sha256 已记录；许可抽收集进 LICENSES/`,
    },
  ]);
  await checkRequiredFiles(stagingDir, requiredFiles);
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
    verification = evidence.results
      .map(
        (result) =>
          `${result.args.length > 1 ? result.args[0] + "…" : ""} -> ok (${result.durationMs}ms)`,
      )
      .join("; ");
    await rm(evidence.unpackDir, { recursive: true, force: true });
  }
  await writeBuildState(context.outputDir, toolId, {
    resource: entry,
    inputs: [interpreter, fullBuild].map((item) => ({
      url: item.url,
      sha256: item.sha256,
      sizeBytes: item.sizeBytes,
    })),
    removedScripts,
    removedTests,
    wheels: wheelHashes,
    verification,
  });
  log.info(`python 制作完成: ${archivePath} (验证: ${verification})`);
}
