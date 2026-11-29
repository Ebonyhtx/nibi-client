#!/usr/bin/env node
// Windows 入口 shim 的构建、校验和隔离副本；规格见 docs/preinstalled-tools/windows-entry-shim.md。
//
// NIBI 化（相对上游 scripts/build-windows-preinstalled-entry-shim.mjs）：
// - 双编译器：MSVC 在场（vswhere 命中 VC 工具集 + VC CMake 组件）走上游逐字语义
//   （VS 生成器 + /Brepro + 静态 CRT）；不在场走 MinGW gcc 等价（CMakeLists 探测编译器，
//   -static / -fcf-protection / -frandom-seed）。两条路径都经 CMake 驱动。
// - 确定性：MSVC 由 /Brepro 保证；MinGW 路径默认连编两次比对 sha256（--verify-determinism
//   可显式开关），不一致时保守降级——build.json 记录 determinism: "unverified"，入口
//   替换判断仍按 build.json 的 binary 摘要执行（行为不变，只是不能宣称字节可复现）。
// - 不依赖上游的 E2E 构建锁基建：本脚本用输出目录旁的独占目录锁（mkdir 原子性）串行化。
// - NIBI 当前只产 x64（arm64 留 TODO：找齐 arm64 编译链后放开 --arch 校验与生成器 -A）。
import { execFile } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { mkdir, mkdtemp, readFile, rename, rm, writeFile } from "node:fs/promises";
import { arch, platform, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { promisify } from "node:util";

const exec = promisify(execFile);
const desktopRoot = resolve(import.meta.dirname, "..");
const sourceRoot = join(desktopRoot, "native/windows-preinstalled-entry-shim");
const outputName = "nibi-preinstalled-entry-shim.exe";
const BUILD_TIMEOUT_MS = 5 * 60_000;
const digest = (bytes) => createHash("sha256").update(bytes).digest("hex");

function argument(args, name) {
  const index = args.indexOf(name);
  if (index >= 0) {
    if (!args[index + 1] || args[index + 1].startsWith("--"))
      throw new Error(`Missing ${name} value`);
    return args[index + 1];
  }
  return args.find((item) => item.startsWith(`${name}=`))?.slice(name.length + 1);
}

async function sourceDigest() {
  const hash = createHash("sha256");
  for (const path of [
    join(sourceRoot, "CMakeLists.txt"),
    join(sourceRoot, "shim.c"),
    import.meta.filename,
  ]) {
    hash.update(await readFile(path));
  }
  return hash.digest("hex");
}

/** PE 校验（MZ 头 + PE 签名 + 目标机器类型）；机器类型当前只认 x64（arm64 留 TODO）。 */
function verifyPe(bytes, targetArch) {
  const header = bytes.length >= 64 ? bytes.readUInt32LE(60) : -1;
  if (
    bytes.toString("ascii", 0, 2) !== "MZ" ||
    header < 0 ||
    header + 6 > bytes.length ||
    bytes.toString("ascii", header, header + 4) !== "PE\0\0" ||
    bytes.readUInt16LE(header + 4) !== (targetArch === "arm64" ? 0xaa64 : 0x8664)
  )
    throw new Error(`Invalid Windows entry shim PE for ${targetArch}`);
}

/** 缓存命中判定：源指纹 + 架构 + 编译器 + 产物摘要全部匹配才算就绪。 */
async function readyBuild(outputDir, targetArch, source, compiler) {
  try {
    const bytes = await readFile(join(outputDir, outputName));
    verifyPe(bytes, targetArch);
    const manifest = JSON.parse(await readFile(join(outputDir, "build.json"), "utf8"));
    return manifest.version === 1 &&
      manifest.arch === targetArch &&
      manifest.compiler === compiler &&
      manifest.source === source &&
      manifest.binary === digest(bytes)
      ? { bytes, manifest }
      : undefined;
  } catch {
    return undefined;
  }
}

async function writeAtomic(path, bytes) {
  await mkdir(dirname(path), { recursive: true });
  const temporary = `${path}.${process.pid}.${randomUUID()}.tmp`;
  try {
    await writeFile(temporary, bytes, { flag: "wx" });
    await rename(temporary, path);
  } finally {
    await rm(temporary, { force: true });
  }
}

/**
 * 独占目录锁（mkdir 原子性）：并发 prepare 串行化，等待方在预算内轮询。
 * 上游用 E2E 基建的跨进程锁；NIBI 本批自含实现。
 */
async function withBuildLock(lockPath, timeoutMs, operation) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    try {
      await mkdir(lockPath); // 已存在时抛错 → 别的进程持锁。
      break;
    } catch (error) {
      if (error.code !== "EEXIST") throw error;
      if (Date.now() >= deadline) throw new Error("Windows entry shim build lock timed out");
      await new Promise((done) => setTimeout(done, 100));
    }
  }
  try {
    await operation();
  } finally {
    await rm(lockPath, { recursive: true, force: true });
  }
}

function remaining(deadline) {
  const duration = deadline - Date.now();
  if (duration <= 0) throw new Error("Windows entry shim preparation timed out");
  return duration;
}

/** 只装 Build Tools 时按 vswhere 查找 MSVC 工具集与 CMake；查询也属于同一个准备预算。 */
async function resolveMsvcCmake(deadline) {
  if (process.env.CMAKE?.trim()) return process.env.CMAKE.trim();
  const vswhere = join(
    process.env["ProgramFiles(x86)"] ?? "C:/Program Files (x86)",
    "Microsoft Visual Studio/Installer/vswhere.exe",
  );
  try {
    const { stdout } = await exec(
      vswhere,
      [
        "-latest",
        "-products",
        "*",
        "-requires",
        "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
        "-requires",
        "Microsoft.VisualStudio.Component.VC.CMake.Project",
        "-find",
        "Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin/cmake.exe",
      ],
      { timeout: remaining(deadline), killSignal: "SIGKILL", encoding: "utf8", windowsHide: true },
    );
    return stdout.split(/\r?\n/).find(Boolean)?.trim() || "";
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    return "";
  }
}

async function runCmake(command, args, deadline) {
  // Node 24 起 .cmd/.bat 不能直接 spawn（CVE-2024-27980）；CMAKE 指向批处理包装器（E2E
  // 夹具或用户自定包装）时经 shell 调用，参数逐个加引号。真实 cmake.exe 不走这条分支。
  const batch = /\.(cmd|bat)$/i.test(command);
  const argv = batch ? args.map((arg) => (/\s/.test(arg) ? `"${arg}"` : arg)) : args;
  try {
    await exec(command, argv, {
      timeout: remaining(deadline),
      killSignal: "SIGKILL",
      windowsHide: true,
      maxBuffer: 32 * 1024 * 1024,
      ...(batch ? { shell: true } : {}),
      // MinGW ld 的 PE TimeDateStamp 按 SOURCE_DATE_EPOCH 落值（实测为 0）；固定为 0 消除
      // 构建间的时间戳（连带 CheckSum）差异。MSVC 路径不读它（/Brepro 自行去时间戳）。
      env: { ...process.env, SOURCE_DATE_EPOCH: "0" },
    });
  } catch (error) {
    throw new Error(`Windows entry shim CMake failed: ${error.message}`);
  }
}

/**
 * 构建一次并返回产物字节；编译器按 MSVC 在场与否分派（CMakeLists 同时支持两种探测）。
 */
async function buildOnce(cmakeCommand, msvc, targetArch, sourceRootArg, deadline) {
  const work = await mkdtemp(join(tmpdir(), "nibi-preinstalled-entry-shim-"));
  try {
    const buildDir = join(work, "build");
    const builtDir = join(work, "out");
    await runCmake(
      cmakeCommand,
      [
        "-S",
        sourceRootArg,
        "-B",
        buildDir,
        ...(msvc
          ? ["-G", "Visual Studio 17 2022", "-A", targetArch === "arm64" ? "ARM64" : "x64"]
          : // MinGW 单配置生成器；当前只产 x64（arm64 TODO：arm64-w64-mingw32 交叉工具链）。
            ["-G", "MinGW Makefiles"]),
        `-DNIBI_SHIM_OUTPUT_DIR=${builtDir.replaceAll("\\", "/")}`,
      ],
      deadline,
    );
    await runCmake(cmakeCommand, ["--build", buildDir, "--config", "Release"], deadline);
    const bytes = await readFile(join(builtDir, outputName));
    verifyPe(bytes, targetArch);
    return bytes;
  } finally {
    await rm(work, { recursive: true, force: true });
  }
}

async function build(outputDir, targetArch, source, compiler, msvc, cmakeCommand, deadline) {
  // MinGW 路径的确定性没有 /Brepro 级别的保证，默认连编两次实测；MSVC 走 /Brepro 免测。
  const verifyDeterminism = compiler === "mingw-gcc"
    ? !process.argv.includes("--no-verify-determinism")
    : process.argv.includes("--verify-determinism");
  const bytes = await buildOnce(cmakeCommand, msvc, targetArch, sourceRoot, deadline);
  let determinism = msvc ? "msvc-brepro" : "unverified";
  if (verifyDeterminism) {
    const second = await buildOnce(cmakeCommand, msvc, targetArch, sourceRoot, deadline);
    determinism = bytes.equals(second) ? "verified" : "unverified";
    if (determinism === "unverified")
      console.warn(
        "[preinstalled-entry-shim] MinGW output is not byte-reproducible; build.json records it",
      );
  }
  if ((await sourceDigest()) !== source)
    throw new Error("Windows entry shim sources changed during build");
  const manifest = {
    version: 1,
    arch: targetArch,
    compiler,
    determinism,
    source,
    binary: digest(bytes),
  };
  // 同源码无需改写正在被旧调用方读取的文件；新字节先完整写入，再原子发布。
  const previous = await readFile(join(outputDir, outputName)).catch(() => undefined);
  if (!previous?.equals(bytes)) await writeAtomic(join(outputDir, outputName), bytes);
  await writeAtomic(join(outputDir, "build.json"), JSON.stringify(manifest));
  console.log(
    `[preinstalled-entry-shim] built ${join(outputDir, outputName)} (compiler=${compiler} determinism=${determinism})`,
  );
  return { bytes, manifest };
}

async function main(args) {
  if (platform() !== "win32") {
    console.log("[preinstalled-entry-shim] skip: Windows shim is built only on Windows");
    return;
  }
  if (args.includes("--check") && args.includes("--ensure"))
    throw new Error("--check and --ensure are mutually exclusive");
  // NIBI 当前只产 x64。TODO(arm64)：工具链（VS ARM64 组件 / arm64-w64-mingw32）与打包
  // 链接入后，放开下面这行校验并让生成器/机器类型按 arch 分派（代码已按 arm64 预留）。
  const targetArch = (argument(args, "--arch") ?? process.env.NIBI_TARGET_ARCH ?? arch()).toLowerCase();
  if (targetArch !== "x64")
    throw new Error(`Unsupported Windows preinstalled entry shim architecture: ${targetArch} (NIBI builds x64 only for now)`);
  const outputDir = resolve(
    argument(args, "--output-dir") ??
      join(desktopRoot, `bundled-tools/win32-${targetArch}/preinstalled-entry-shim`),
  );
  const stageDir = argument(args, "--stage-dir");
  const timeout = Number(argument(args, "--timeout-ms") ?? BUILD_TIMEOUT_MS);
  if (!Number.isSafeInteger(timeout) || timeout <= 0)
    throw new Error("Invalid shim preparation timeout");
  const deadline = Date.now() + timeout;
  await mkdir(dirname(outputDir), { recursive: true });
  // 所有发布、校验和快照共用这把锁；运行中的消费者读自己的独立副本（--stage-dir）。
  await withBuildLock(`${outputDir}.build.lock`, timeout, async () => {
    const source = await sourceDigest();
    const msvcCmake = await resolveMsvcCmake(deadline);
    const msvc = Boolean(msvcCmake);
    const compiler = msvc ? "msvc" : "mingw-gcc";
    const cmakeCommand = msvc ? msvcCmake : process.env.CMAKE?.trim() || "cmake";
    if (!msvc) {
      // MinGW 路径要求 PATH 里有 cmake + mingw32-make（WinLibs 发行版自带）。
      await exec("cmake", ["--version"], { timeout: remaining(deadline), windowsHide: true });
    }
    let ready = await readyBuild(outputDir, targetArch, source, compiler);
    if (args.includes("--check") && !ready)
      throw new Error(
        "Windows entry shim cache is missing, stale or damaged; prepare it in the parent runner first",
      );
    if (!args.includes("--check") && (!args.includes("--ensure") || !ready))
      ready = await build(outputDir, targetArch, source, compiler, msvc, cmakeCommand, deadline);
    else console.log(`[preinstalled-entry-shim] ready ${join(outputDir, outputName)}`);
    if (stageDir) {
      // 使用校验过的同一份字节，避免 hash 与 copy 分别读取共享源形成 TOCTOU。
      await writeAtomic(join(resolve(stageDir), outputName), ready.bytes);
      await writeAtomic(join(resolve(stageDir), "build.json"), JSON.stringify(ready.manifest));
    }
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  void main(process.argv.slice(2)).catch((error) => {
    console.error(error);
    process.exitCode = 1;
  });
}
