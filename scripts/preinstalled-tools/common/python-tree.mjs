/**
 * 预装 Python 树的转化公共件（制品 1 与制品 6 共用；照上游 python.md 的 NIBI 子集）：
 * - 删 pip 生成的命令脚本（写死构建机路径）；
 * - 删 site-packages 下名为 tests 的目录（任意深度、精确匹配）；
 * - 两类删除都同步对应 dist-info/RECORD（避免残留已删文件的摘要）；
 * - EXTERNALLY-MANAGED 标记；
 * - compileall 强制转 unchecked-hash（PYTHONHASHSEED=0，-p 去掉 staging 前缀）。
 */
import { readFile, readdir, rm, stat, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { runCommand } from "./exec.mjs";

/** RECORD 里的相对路径（site-packages 相对，可能带 ../）→ 归一化小写，供比对。 */
function normalizeRecordPath(recordRelativePath) {
  // RECORD 路径以 dist-info 的父目录（site-packages）为基准。
  const parts = [];
  for (const segment of recordRelativePath.replace(/\\/gu, "/").split("/")) {
    if (segment === "" || segment === ".") continue;
    if (segment === "..") parts.pop();
    else parts.push(segment);
  }
  return parts.join("/").toLowerCase();
}

/** 从 site-packages 里全部 dist-info/RECORD 删除指定相对路径的条目。 */
export async function removeFromRecords(sitePackagesDir, deletedRelPaths) {
  const deleted = new Set(deletedRelPaths.map((path) => path.replace(/\\/gu, "/").toLowerCase()));
  const distInfos = (await readdir(sitePackagesDir, { withFileTypes: true }))
    .filter((entry) => entry.isDirectory() && entry.name.endsWith(".dist-info"))
    .map((entry) => entry.name);
  let removedTotal = 0;
  for (const distInfo of distInfos) {
    const recordPath = join(sitePackagesDir, distInfo, "RECORD");
    const content = await readFile(recordPath, "utf8").catch(() => null);
    if (content === null) continue;
    const kept = [];
    let removed = 0;
    for (const line of content.split(/\r?\n/)) {
      if (!line.trim()) continue;
      const recordPathEntry = normalizeRecordPath(line.split(",")[0]);
      // RECORD 条目可能是 `pandas/tests/x.py`（site-packages 相对）或 `../../../Scripts/y.exe`；
      // 统一归一化后与删除清单比对（删除清单也按 site-packages 相对路径书写）。
      if (deleted.has(recordPathEntry)) {
        removed += 1;
        continue;
      }
      kept.push(line);
    }
    if (removed > 0) {
      await writeFile(recordPath, kept.join("\n") + "\n");
      removedTotal += removed;
    }
  }
  return removedTotal;
}

/** 删 site-packages 下名为 tests 的目录（任意深度，精确匹配）。返回删除的相对路径。 */
export async function removeTestsDirs(sitePackagesDir) {
  const removed = [];
  const stack = [sitePackagesDir];
  while (stack.length) {
    const current = stack.pop();
    for (const entry of await readdir(current, { withFileTypes: true })) {
      const child = join(current, entry.name);
      if (!entry.isDirectory()) continue;
      if (entry.name === "tests") {
        removed.push(child.slice(sitePackagesDir.length + 1).replace(/\\/gu, "/"));
        continue;
      }
      stack.push(child);
    }
  }
  for (const rel of removed) await rm(join(sitePackagesDir, ...rel.split("/")), { recursive: true, force: true });
  return removed;
}

/** 删 Scripts 目录里 pip 生成的命令脚本 exe（写死构建机绝对路径，重定位后失效）。 */
export async function removeScriptsExe(scriptsDir) {
  const removed = [];
  for (const entry of await readdir(scriptsDir, { withFileTypes: true }).catch(() => [])) {
    if (entry.isFile() && entry.name.toLowerCase().endsWith(".exe")) {
      await rm(join(scriptsDir, entry.name), { force: true });
      removed.push(`Scripts/${entry.name}`);
    }
  }
  return removed;
}

/** EXTERNALLY-MANAGED 标记（上游语义：pip/uv 拒绝直接向预装解释器装包；venv 不受影响）。 */
export async function writeExternallyManaged(pythonDir, message) {
  await writeFile(join(pythonDir, "Lib", "EXTERNALLY-MANAGED"), `[externally-managed]\nError=${message}\n`);
}

/**
 * compileall 强制转 unchecked-hash（PYTHONHASHSEED=0；-p 去掉 staging 前缀）。
 * 上游语义：个别上游自带的坏文件（如 tcl/tix 的 WmDefault.py）编译失败要「逐项记录路径和
 * 错误原因，不因这类文件阻止打包」——exit=1 且带 Error compiling 明细时照此处理；
 * 其它退出码或没有明细的 exit=1 视为致命。
 * 返回编译失败清单（相对 staging 的路径 + 原因）。
 */
export async function compileallUncheckedHash(stagingPythonExe, stagingDir, targetDir, log, timeoutMs = 1800000) {
  const args = ["-m", "compileall", "-q", "-f", "--invalidation-mode", "unchecked-hash", "-p", stagingDir, targetDir];
  const commandLine = `${stagingPythonExe} ${args.join(" ")}`;
  log.info(`$ ${commandLine}`);
  let stdout = "";
  let stderr = "";
  let exitCode = 0;
  try {
    const result = await runCommand(stagingPythonExe, args, { log, env: { ...process.env, PYTHONHASHSEED: "0" }, label: "compileall-unchecked-hash", timeout: timeoutMs });
    stdout = result.stdout ?? "";
  } catch (error) {
    exitCode = typeof error?.code === "number" ? error.code : 1;
    stdout = error?.stdout ?? "";
    stderr = error?.stderr ?? "";
    const failures = (stdout + "\n" + stderr)
      .split(/\r?\n/)
      .filter((line) => line.includes("Error compiling"))
      .map((line) => line.trim().replace(/^\*\*\* Error compiling '/u, "").replace(/'\.\.\.$/u, ""));
    if (exitCode !== 1 || failures.length === 0) {
      throw new Error(`compileall 失败 (exit=${exitCode}): ${commandLine}\n${(stderr || stdout).slice(-2000)}`, { cause: error });
    }
    log.warn(`compileall 有 ${failures.length} 个上游自带文件编译失败（照上游逐项记录，不阻塞打包）:\n  ${failures.join("\n  ")}`);
    return { failures, exitCode };
  }
  return { failures: [], exitCode: 0 };
}

export async function isFile(path) {
  return stat(path).then((s) => s.isFile()).catch(() => false);
}
