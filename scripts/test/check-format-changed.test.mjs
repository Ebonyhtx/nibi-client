import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, unlinkSync, writeFileSync } from "node:fs";
import { rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { checkFormatChanged } from "../check-format-changed.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const SCRIPT = join(HERE, "..", "check-format-changed.mjs");
// 临时仓库里没有 node_modules：用真实仓库的 oxfmt，配置取默认值。
const OXFMT = join(HERE, "..", "..", "node_modules", "oxfmt", "bin", "oxfmt");

const CLEAN_SOURCE = "export const a = 1;\nexport function f() {\n  return a;\n}\n";

function git(repo, ...args) {
  return execFileSync("git", args, {
    cwd: repo,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: true,
  }).trim();
}

/** 用 oxfmt 自己产出“已格式化”的内容，测试不手抄格式规则的结论。 */
function formatted(source, name = "probe.ts") {
  const run = spawnSync(process.execPath, [OXFMT, "--stdin-filepath", name], {
    input: source,
    encoding: "utf8",
  });
  assert.equal(run.status, 0, run.stderr);
  return run.stdout;
}

async function withRepo(run) {
  const repo = mkdtempSync(join(tmpdir(), "nibi-format-changed-"));
  try {
    git(repo, "init", "-q");
    git(repo, "config", "user.email", "format-gate@example.com");
    git(repo, "config", "user.name", "Format Gate Test");
    git(repo, "config", "core.autocrlf", "false");
    // 不留后台 gc：Windows 上它会占着目录句柄，清理时删不掉。
    git(repo, "config", "gc.auto", "0");
    git(repo, "config", "maintenance.auto", "false");
    writeFileSync(join(repo, "clean.ts"), formatted(CLEAN_SOURCE));
    // 基线遗留的未格式化文件：门禁不能因为它而阻断。
    writeFileSync(join(repo, "legacy.ts"), "const   legacy=1\n");
    writeFileSync(join(repo, "notes.md"), "# Title\n");
    git(repo, "add", ".");
    git(repo, "commit", "-q", "-m", "base");
    return await run({ repo, base: git(repo, "rev-parse", "HEAD") });
  } finally {
    await rm(repo, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
}

function check(repo, base) {
  return checkFormatChanged({ repo, base, oxfmtBin: OXFMT });
}

test("a formatted file that the change breaks is a violation", async () => {
  await withRepo(async ({ repo, base }) => {
    writeFileSync(join(repo, "clean.ts"), "const   a=1\n");

    const result = await check(repo, base);

    assert.equal(result.ok, false);
    assert.deepEqual(result.violations, ["clean.ts"]);
    assert.equal(result.changed, 1);
    assert.equal(result.checked, 1);
    assert.equal(result.skipped, 0);
  });
});

test("a legacy file that was already unformatted at the base is skipped, not blocked", async () => {
  await withRepo(async ({ repo, base }) => {
    writeFileSync(join(repo, "legacy.ts"), "const   legacy=2\n");

    const result = await check(repo, base);

    assert.equal(result.ok, true);
    assert.deepEqual(result.violations, []);
    assert.equal(result.changed, 1);
    assert.equal(result.checked, 1);
    assert.equal(result.skipped, 1);
  });
});

test("a legacy file counts as a violation once the change leaves it unformatted after it was clean", async () => {
  await withRepo(async ({ repo }) => {
    // 先把遗留文件格式化并提交，再改坏：这时基线是格式化的。
    writeFileSync(join(repo, "legacy.ts"), formatted("const legacy = 1;\n"));
    git(repo, "add", ".");
    git(repo, "commit", "-q", "-m", "format legacy");
    const cleanBase = git(repo, "rev-parse", "HEAD");
    writeFileSync(join(repo, "legacy.ts"), "const   legacy=1\n");

    const result = await check(repo, cleanBase);

    assert.equal(result.ok, false);
    assert.deepEqual(result.violations, ["legacy.ts"]);
    assert.equal(result.skipped, 0);
  });
});

test("a new untracked file must be formatted", async () => {
  await withRepo(async ({ repo, base }) => {
    mkdirSync(join(repo, "src"));
    writeFileSync(join(repo, "src", "new.ts"), "const   fresh=1\n");

    const result = await check(repo, base);

    assert.equal(result.ok, false);
    assert.deepEqual(result.violations, ["src/new.ts"]);
  });
});

test("a change that keeps the file formatted passes", async () => {
  await withRepo(async ({ repo, base }) => {
    writeFileSync(join(repo, "clean.ts"), formatted(CLEAN_SOURCE.replace("a = 1", "a = 2")));

    const result = await check(repo, base);

    assert.equal(result.ok, true);
    assert.deepEqual(result.violations, []);
    assert.equal(result.changed, 1);
    assert.equal(result.checked, 0);
  });
});

test("deleted files and files oxfmt does not handle are not checked", async () => {
  await withRepo(async ({ repo, base }) => {
    unlinkSync(join(repo, "legacy.ts"));
    writeFileSync(join(repo, "notes.md"), "# Changed\n");

    const result = await check(repo, base);

    assert.equal(result.ok, true);
    assert.equal(result.changed, 0);
  });
});

test("a missing oxfmt binary fails instead of silently passing", async () => {
  await withRepo(async ({ repo, base }) => {
    await assert.rejects(
      checkFormatChanged({ repo, base, oxfmtBin: join(repo, "missing-oxfmt.js") }),
      /找不到 oxfmt/u,
    );
  });
});

test("an explicit base that is not a commit fails", async () => {
  await withRepo(async ({ repo }) => {
    await assert.rejects(check(repo, "not-a-ref"), /显式 base 不存在或不是 commit/u);
  });
});

test("the all-zero sha CI sends for a new branch falls back to the shared resolver", async () => {
  await withRepo(async ({ repo, base }) => {
    assert.equal(base.length, 40);
    writeFileSync(join(repo, "clean.ts"), "const   a=1\n");

    // 临时仓库没有 upstream 与默认分支，解析器回落到 HEAD：只比较工作树与当前提交。
    const result = await check(repo, "0".repeat(40));

    assert.equal(result.ok, false);
    assert.deepEqual(result.violations, ["clean.ts"]);
  });
});

test("the command exits 1 with the offending file and the fix command", async () => {
  await withRepo(async ({ repo, base }) => {
    writeFileSync(join(repo, "clean.ts"), "const   a=1\n");

    const run = spawnSync(process.execPath, [SCRIPT, "--repo", repo, "--base", base], {
      encoding: "utf8",
      env: { ...process.env, NIBI_OXFMT_BIN: OXFMT },
    });

    assert.equal(run.status, 1, run.stderr);
    assert.match(run.stdout, /改动文件 1，其中当前未格式化 1，新增未格式化 1（违规）/u);
    assert.match(run.stderr, /FAIL clean\.ts/u);
    assert.match(run.stderr, /pnpm exec oxfmt clean\.ts/u);
  });
});

test("the command exits 0 when only a legacy file changed", async () => {
  await withRepo(async ({ repo, base }) => {
    writeFileSync(join(repo, "legacy.ts"), "const   legacy=2\n");

    const run = spawnSync(process.execPath, [SCRIPT, "--repo", repo, "--base", base], {
      encoding: "utf8",
      env: { ...process.env, NIBI_OXFMT_BIN: OXFMT },
    });

    assert.equal(run.status, 0, run.stderr);
    assert.match(run.stdout, /基线本就未格式化而跳过 1/u);
    assert.match(run.stdout, /PASS/u);
  });
});

/** 在基线之上再提交一批文件，返回新的基线。 */
function commitMore(repo, message) {
  git(repo, "add", ".");
  git(repo, "commit", "-q", "-m", message);
  return git(repo, "rev-parse", "HEAD");
}

/** 子目录带独立 .oxfmtrc.json（仓库里对应 apps/nibi-cli），其中的文件已格式化并提交。 */
function withNestedConfigRepo(run) {
  return withRepo(async ({ repo }) => {
    mkdirSync(join(repo, "cli", "src"), { recursive: true });
    writeFileSync(join(repo, "cli", ".oxfmtrc.json"), '{ "ignorePatterns": [] }\n');
    writeFileSync(join(repo, "cli", "src", "nested.ts"), formatted(CLEAN_SOURCE));
    await run({ repo, base: commitMore(repo, "add nested config") });
  });
}

test("a file under a directory with its own oxfmt config is checked, not skipped", async () => {
  await withNestedConfigRepo(async ({ repo, base }) => {
    writeFileSync(join(repo, "cli", "src", "nested.ts"), "const   a=1\n");

    const result = await check(repo, base);

    // 从仓库根启动 oxfmt 会整体跳过这个子树；修复前这一批全是这类文件，门禁直接崩溃。
    assert.equal(result.ok, false);
    assert.deepEqual(result.violations, ["cli/src/nested.ts"]);
    assert.equal(result.changed, 1);
    assert.equal(result.checked, 1);
  });
});

test("a change touching only files under their own oxfmt config passes", async () => {
  await withNestedConfigRepo(async ({ repo, base }) => {
    writeFileSync(
      join(repo, "cli", "src", "nested.ts"),
      formatted(CLEAN_SOURCE.replace("a = 1", "a = 2")),
    );

    const result = await check(repo, base);

    assert.equal(result.ok, true);
    assert.deepEqual(result.violations, []);
    assert.equal(result.changed, 1);
    assert.equal(result.checked, 0);
  });
});

test("a legacy unformatted file under its own oxfmt config is skipped like any other", async () => {
  await withRepo(async ({ repo }) => {
    mkdirSync(join(repo, "cli", "src"), { recursive: true });
    writeFileSync(join(repo, "cli", ".oxfmtrc.json"), '{ "ignorePatterns": [] }\n');
    writeFileSync(join(repo, "cli", "src", "legacy.ts"), "const   legacy=1\n");
    const base = commitMore(repo, "add nested legacy");
    writeFileSync(join(repo, "cli", "src", "legacy.ts"), "const   legacy=2\n");

    const result = await check(repo, base);

    assert.equal(result.ok, true);
    assert.deepEqual(result.violations, []);
    assert.equal(result.checked, 1);
    assert.equal(result.skipped, 1);
  });
});

test("a batch made only of ignored files passes instead of failing to start", async () => {
  await withRepo(async ({ repo }) => {
    mkdirSync(join(repo, "generated"), { recursive: true });
    writeFileSync(join(repo, ".oxfmtrc.json"), '{ "ignorePatterns": ["generated/**"] }\n');
    writeFileSync(join(repo, "generated", "bundle.json"), '{"a":1}\n');
    const base = commitMore(repo, "ignore generated");
    writeFileSync(join(repo, "generated", "bundle.json"), '{"a":2}\n');

    const result = await check(repo, base);

    assert.equal(result.ok, true);
    assert.deepEqual(result.violations, []);
    assert.equal(result.changed, 1);
  });
});

test("the fix hint starts oxfmt from the config root that owns the file", async () => {
  await withNestedConfigRepo(async ({ repo, base }) => {
    writeFileSync(join(repo, "cli", "src", "nested.ts"), "const   a=1\n");

    const run = spawnSync(process.execPath, [SCRIPT, "--repo", repo, "--base", base], {
      encoding: "utf8",
      env: { ...process.env, NIBI_OXFMT_BIN: OXFMT },
    });

    assert.equal(run.status, 1, run.stderr);
    assert.match(run.stderr, /FAIL cli\/src\/nested\.ts/u);
    // 从仓库根执行会被静默跳过，命令必须落在那个子目录里。
    assert.match(run.stderr, /pnpm --dir cli exec oxfmt src\/nested\.ts/u);
  });
});
