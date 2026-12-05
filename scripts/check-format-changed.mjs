#!/usr/bin/env node
/**
 * 增量 oxfmt 门禁：只看相对基线改动过的文件，而且只拦“新增的未格式化”。
 *
 * 为什么不是 `oxfmt --check` 全量或整仓格式化：仓库里有历史遗留的未格式化文件，这个 fork 又定期
 * 合并上游，强迫开发者为了过门禁整文件重排会淹没真实冲突。所以判据是：
 *   - 新增文件（基线里不存在）且未格式化 → 违规；
 *   - 基线里已是未格式化的文件，这次改了但仍未格式化 → 跳过并计数（不阻断）；
 *   - 基线里是格式化的文件，这次改动后未格式化 → 违规。
 *
 * 基线选择与 `architecture:check --changed`、`test:unit:affected` 同一个解析器（显式 `--base` >
 * `NIBI_PRE_PUSH_BASE` > pre-push stdin 的远端 sha > upstream > 默认分支 merge-base > HEAD）。
 *
 * 用法：
 *   node scripts/check-format-changed.mjs [--base <ref>] [--repo <dir>] [--json]
 * 退出码：0 = 通过；1 = 有违规或 oxfmt 无法运行。
 */
import { execFile } from "node:child_process";
import { existsSync, statSync } from "node:fs";
import { extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

import { changedFilesFromGit, resolveDiffBase } from "./architecture/git-base.mjs";

const execFileAsync = promisify(execFile);
const FORMATTABLE_EXTENSIONS = new Set([
  ".js",
  ".jsx",
  ".ts",
  ".tsx",
  ".mts",
  ".cts",
  ".mjs",
  ".cjs",
  ".json",
  ".yaml",
  ".yml",
]);
/** 每批路径数：Windows 命令行有长度上限。 */
const BATCH_SIZE = 60;
const GIT_MAX_BUFFER = 256 * 1024 * 1024;

function toPosix(path) {
  return path.replaceAll("\\", "/");
}

async function git(repo, args, { allowFailure = false } = {}) {
  try {
    const { stdout } = await execFileAsync("git", args, {
      cwd: repo,
      encoding: "utf8",
      maxBuffer: GIT_MAX_BUFFER,
      windowsHide: true,
    });
    return { ok: true, stdout };
  } catch (error) {
    if (allowFailure) return { ok: false, stdout: "" };
    const message = error instanceof Error ? error.message : String(error);
    throw new Error(`git ${args[0]} 失败: ${message}`);
  }
}

async function resolveBase(repo, explicit) {
  // CI 的新分支 / 强推事件里 before 是全 0 sha，等于“没有基线”，回落到共享解析器。
  if (explicit && !/^0{40}$/u.test(explicit)) {
    // 显式基线直接用：CI 的浅克隆里 HEAD 与基线之间不一定有祖先链，算不了 merge-base。
    const commit = await git(repo, ["rev-parse", "--verify", "--quiet", `${explicit}^{commit}`], {
      allowFailure: true,
    });
    if (!commit.ok || !commit.stdout.trim()) {
      throw new Error(`显式 base 不存在或不是 commit: ${explicit}`);
    }
    return { base: commit.stdout.trim(), label: `explicit ${explicit}` };
  }
  return resolveDiffBase(repo);
}

function runOxfmt(oxfmtBin, args, { cwd, input = undefined }) {
  return new Promise((resolveRun, rejectRun) => {
    // oxfmt 的 bin 是带 shebang 的 JS：经 node 启动，避开 Windows 上 .cmd 垫片与执行位差异。
    const child = execFile(
      process.execPath,
      [oxfmtBin, ...args],
      { cwd, encoding: "utf8", maxBuffer: GIT_MAX_BUFFER, windowsHide: true },
      (error, stdout, stderr) => {
        // --list-different 在有差异时可能返回 1；只有真正的启动/解析错误才算失败。
        if (error && typeof error.code === "number" && error.code > 1) {
          rejectRun(
            new Error(`oxfmt 启动或执行失败（exit ${error.code}）：${String(stderr).trim()}`),
          );
          return;
        }
        resolveRun(stdout);
      },
    );
    child.stdin?.end(input ?? "");
  });
}

async function listDifferent(oxfmtBin, repo, files) {
  const different = new Set();
  for (let index = 0; index < files.length; index += BATCH_SIZE) {
    const batch = files.slice(index, index + BATCH_SIZE);
    const stdout = await runOxfmt(oxfmtBin, ["--list-different", ...batch], { cwd: repo });
    for (const line of stdout.split(/\r?\n/u)) {
      const path = toPosix(line.trim());
      if (path) different.add(path);
    }
  }
  return different;
}

/** 基线版本是否已经格式化：把基线内容喂给 stdin 模式，输出与输入一致即已格式化。 */
async function baseIsFormatted(oxfmtBin, repo, base, file) {
  const blob = await git(repo, ["show", `${base}:${file}`]);
  const formatted = await runOxfmt(oxfmtBin, ["--stdin-filepath", file], {
    cwd: repo,
    input: blob.stdout,
  });
  return formatted === blob.stdout;
}

/**
 * 纯检查函数：门禁与单测共用。
 * @returns {Promise<{ok: boolean, label: string, changed: number, checked: number, violations: string[], skipped: number}>}
 */
export async function checkFormatChanged({
  repo = process.cwd(),
  base = null,
  oxfmtBin = process.env.NIBI_OXFMT_BIN ?? join(repo, "node_modules", "oxfmt", "bin", "oxfmt"),
} = {}) {
  if (!existsSync(oxfmtBin)) {
    throw new Error(`找不到 oxfmt（${oxfmtBin}），先跑 pnpm install 或用 NIBI_OXFMT_BIN 指定`);
  }
  const { base: baseCommit, label } = await resolveBase(repo, base);
  const changed = (await changedFilesFromGit(repo, { base: baseCommit }))
    .map(toPosix)
    .filter((file) => {
      if (!FORMATTABLE_EXTENSIONS.has(extname(file).toLowerCase())) return false;
      const absolute = join(repo, file);
      // 删除的文件没有可检查的内容。
      return existsSync(absolute) && statSync(absolute).isFile();
    });

  // 被 .oxfmtrc.json / .gitignore 忽略的文件不会出现在 --list-different 里，不用在这里重复判。
  const different = await listDifferent(oxfmtBin, repo, changed);
  const violations = [];
  let skipped = 0;
  for (const file of changed) {
    if (!different.has(file)) continue;
    const existsAtBase = await git(repo, ["cat-file", "-e", `${baseCommit}:${file}`], {
      allowFailure: true,
    });
    if (existsAtBase.ok && !(await baseIsFormatted(oxfmtBin, repo, baseCommit, file))) {
      skipped += 1;
      continue;
    }
    violations.push(file);
  }
  return {
    ok: violations.length === 0,
    label,
    changed: changed.length,
    checked: different.size,
    violations,
    skipped,
  };
}

function printHelp() {
  console.log(`用法：
  node scripts/check-format-changed.mjs [--base <ref>] [--repo <dir>] [--json]

只检查相对基线改动过的文件，只拦“新增的未格式化”：
新增文件未格式化、或基线里本已格式化的文件改坏，才失败；
基线里本就未格式化的历史文件不阻断。`);
}

function parseArgs(argv) {
  const options = { base: null, repo: process.cwd(), json: false, help: false };
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === "--help" || argument === "-h") options.help = true;
    else if (argument === "--json") options.json = true;
    else if (argument === "--base" || argument === "--repo") {
      const value = argv[index + 1];
      if (!value) throw new Error(`${argument} 需要一个值`);
      if (argument === "--base") options.base = value;
      else options.repo = resolve(value);
      index += 1;
    } else if (argument.startsWith("--base=")) options.base = argument.slice("--base=".length);
    else if (argument.startsWith("--repo="))
      options.repo = resolve(argument.slice("--repo=".length));
    else throw new Error(`未知参数 ${argument}`);
  }
  return options;
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) {
    printHelp();
    return 0;
  }
  let result;
  try {
    result = await checkFormatChanged({
      repo: options.repo,
      base: options.base ?? process.env.NIBI_PRE_PUSH_BASE?.trim() ?? null,
    });
  } catch (error) {
    if (options.json) console.log(JSON.stringify({ ok: false, errors: [error.message] }, null, 2));
    else console.error(`[format-changed] FAIL ${error.message}`);
    return 1;
  }
  if (options.json) {
    console.log(JSON.stringify(result, null, 2));
    return result.ok ? 0 : 1;
  }
  console.log(
    `[format-changed] 基线 ${result.label}；改动文件 ${result.changed}，其中当前未格式化 ${result.checked}，` +
      `新增未格式化 ${result.violations.length}（违规），基线本就未格式化而跳过 ${result.skipped}`,
  );
  if (!result.ok) {
    for (const file of result.violations) console.error(`[format-changed] FAIL ${file}`);
    console.error(
      `[format-changed] ${result.violations.length} 个文件是这次改动新引入的未格式化；修复：pnpm exec oxfmt ${result.violations.join(" ")}`,
    );
    return 1;
  }
  console.log("[format-changed] PASS");
  return 0;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exit(await main());
}
