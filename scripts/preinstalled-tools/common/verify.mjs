/**
 * 预装工具制作管线 —— 安装验收层（NIBI 版）。
 *
 * 对上游「静态扫描不证明可重定位运行；还要经过运行检查和含空格、中文目录的安装验收」
 * 的 NIBI 子集：把归档真解包到临时目录，按 rewrite 声明模拟安装期占位改写，然后按
 * 条目/运行检查真跑（输出必须包含 expectedOutput）。运行检查的输出取 stdout 与 stderr
 * 的合并输出（上游语义：poppler 的 -v 写 stderr）。
 *
 * 占位符展开语义（与 shim 登记链一致）：
 * - ${INSTALL_DIR}     → 解包目录（原生分隔符）
 * - ${INSTALL_DIR_URL} → 解包目录的 file:// URL（空格已编码）
 * - ${CHECK_TEMP_URL}  → 本次检查专用临时目录的 file:// URL
 */
import { spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { mkdir, readFile, stat, writeFile } from "node:fs/promises";
import { readdirSync } from "node:fs";
import { isAbsolute, join } from "node:path";
import { pathToFileURL } from "node:url";

export function fileUrl(nativePath) {
  return pathToFileURL(nativePath.replace(/\/$/u, "")).href;
}

/** 模拟安装期改写：按 rewrite 声明把占位符换成解包目录（安装目录）。 */
export async function applyRewrites(unpackDir, rewrites, installDir) {
  for (const rewrite of rewrites) {
    const target = join(unpackDir, ...rewrite.path.split("/"));
    if (!isAbsolute(installDir)) throw new Error("installDir 必须是绝对路径");
    const content = await readFile(target, "utf8");
    const installDirForward = installDir.replace(/\\/gu, "/");
    let replaced;
    if (rewrite.mode === "text") {
      replaced = content.split(rewrite.placeholder).join(installDirForward);
    } else {
      // binary / binary-dir-prefix 本批资源用不到；验收时先如实拒绝，避免假装可处理。
      throw new Error(`本批未实现的 rewrite 模式: ${rewrite.mode} (${rewrite.path})`);
    }
    if (replaced.includes(rewrite.placeholder)) {
      throw new Error(`改写后占位符仍残留: ${rewrite.path}`);
    }
    await writeFile(target, replaced, "utf8");
  }
}

export function expandCheckPlaceholders(value, { installDir, checkTempUrl }) {
  return value
    .split("${INSTALL_DIR_URL}")
    .join(fileUrl(installDir))
    .split("${CHECK_TEMP_URL}")
    .join(checkTempUrl)
    .split("${INSTALL_DIR}")
    .join(installDir);
}

/** 解包预装归档到全新临时目录（tar.gz 用 GNU tar 流式解包）。 */
export async function unpackArchive(archivePath, unpackRoot) {
  await mkdir(unpackRoot, { recursive: true });
  const unpackDir = join(unpackRoot, `unpack-${randomUUID()}`);
  await mkdir(unpackDir, { recursive: true });
  const { execFile } = await import("node:child_process");
  const { promisify } = await import("node:util");
  const run = promisify(execFile);
  // 统一用 Windows 自带 bsdtar（System32\tar.exe）：PATH 的 GNU tar 会把 C:\ 当远程主机。
  await run("C:/Windows/System32/tar.exe", ["-xzf", archivePath, "-C", unpackDir], {
    maxBuffer: 32 * 1024 * 1024,
  });
  return unpackDir;
}

function applyEnvActions(baseEnv, envSpecs, expandContext) {
  const env = { ...baseEnv };
  for (const spec of envSpecs) {
    const name = spec.name;
    if (spec.action === "unset") {
      delete env[name];
      continue;
    }
    const value = expandCheckPlaceholders(spec.value ?? "", expandContext);
    if (spec.action === "set") env[name] = value;
    else if (spec.action === "default") {
      if (env[name] === undefined || env[name] === "") env[name] = value;
    } else throw new Error(`未知 env action: ${spec.action}`);
  }
  return env;
}

/**
 * 跑一个运行检查：在解包目录里按入口定义 spawn 目标。
 * 返回 { ok, output, durationMs, exitCode, timedOut }。输出为 stdout+stderr 合并文本。
 */
export function runRuntimeCheck({ unpackDir, entry, check, checkTempDir }) {
  const target = join(unpackDir, ...entry.target.split("/"));
  const context = {
    installDir: unpackDir,
    checkTempUrl: fileUrl(checkTempDir),
  };
  const env = applyEnvActions(process.env, entry.env, context);
  const args = check.args.map((value) => expandCheckPlaceholders(value, context));
  return new Promise((resolve) => {
    const startedAt = Date.now();
    let output = "";
    let timedOut = false;
    const child = spawn(target, args, {
      cwd: unpackDir,
      env,
      windowsHide: true,
    });
    const timer = setTimeout(() => {
      timedOut = true;
      child.kill();
    }, check.timeoutMs);
    child.stdout?.on("data", (chunk) => (output += chunk.toString("utf8")));
    child.stderr?.on("data", (chunk) => (output += chunk.toString("utf8")));
    const finish = (exitCode, error) => {
      clearTimeout(timer);
      const ok = !timedOut && exitCode === 0 && output.includes(check.expectedOutput);
      resolve({
        ok,
        output:
          output.length > 8000
            ? output.slice(0, 8000) + `…(+${output.length - 8000} bytes)`
            : output,
        durationMs: Date.now() - startedAt,
        exitCode,
        timedOut,
        error: error ? String(error) : undefined,
      });
    };
    child.on("error", (error) => finish(null, error));
    child.on("close", (code) => finish(code));
  });
}

/**
 * 完整安装验收：解包 → 改写 → requiredFiles 门禁 → 逐条运行检查。
 * 返回证据对象（不通过即抛错）。
 */
export async function verifyArchive({ archivePath, entry, verifyDir, extraRequiredFiles = [] }) {
  const unpackDir = await unpackArchive(archivePath, verifyDir);
  await applyRewrites(unpackDir, entry.rewrite, unpackDir);
  const missing = [];
  for (const relativePath of [...entry.requiredFiles, ...extraRequiredFiles]) {
    const target = join(unpackDir, ...relativePath.split("/"));
    const exists = await stat(target)
      .then((s) => s.isFile() || s.isDirectory())
      .catch(() => false);
    if (!exists) missing.push(relativePath);
  }
  if (missing.length) {
    throw new Error(`解包后必备文件缺失: ${missing.join(", ")}`);
  }
  const results = [];
  for (const check of entry.runtimeChecks) {
    const runtimeEntry = entry.entries.find((candidate) => candidate.name === check.entry);
    if (!runtimeEntry) throw new Error(`运行检查引用了不存在的入口: ${check.entry}`);
    const checkTempDir = join(verifyDir, `check-temp-${randomUUID()}`);
    await mkdir(checkTempDir, { recursive: true });
    const result = await runRuntimeCheck({
      unpackDir,
      entry: runtimeEntry,
      check,
      checkTempDir,
    });
    results.push({ expectedOutput: check.expectedOutput, args: check.args, ...result });
  }
  const failed = results.filter((result) => !result.ok);
  if (failed.length) {
    const detail = failed
      .map(
        (result) =>
          `args=${JSON.stringify(result.args)} exit=${result.exitCode} timedOut=${result.timedOut}\n输出片段: ${result.output.slice(0, 2000)}`,
      )
      .join("\n---\n");
    throw new Error(`运行检查失败 (${failed.length}/${results.length}):\n${detail}`);
  }
  return { unpackDir, results };
}

/** 归档字节数与 sha256 复核（下载事务同款语义：大小与摘要都必须与清单一致）。 */
export async function verifyArchiveChecksum(archivePath, expected) {
  const { createReadStream } = await import("node:fs");
  const statResult = await stat(archivePath);
  if (statResult.size !== expected.sizeBytes) {
    throw new Error(`归档大小与清单不符: actual=${statResult.size} expected=${expected.sizeBytes}`);
  }
  return new Promise((resolve, reject) => {
    const hash = createHash("sha256");
    const stream = createReadStream(archivePath);
    stream.on("data", (chunk) => hash.update(chunk));
    stream.on("error", reject);
    stream.on("end", () => {
      const actual = hash.digest("hex");
      if (actual !== expected.sha256) {
        reject(new Error(`归档 sha256 与清单不符: actual=${actual} expected=${expected.sha256}`));
        return;
      }
      resolve(actual);
    });
  });
}

/** 递归列出相对路径（证据留存用）。 */
export function listRelativePaths(rootPath, limit = Number.POSITIVE_INFINITY) {
  const out = [];
  const walk = (current) => {
    if (out.length >= limit) return;
    for (const entry of readdirSync(current, { withFileTypes: true })) {
      const child = join(current, entry.name);
      out.push(child.slice(rootPath.length + 1).replace(/\\/gu, "/"));
      if (entry.isDirectory() && out.length < limit) walk(child);
    }
  };
  walk(rootPath);
  return out;
}
