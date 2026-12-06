#!/usr/bin/env node
import { execFile } from "node:child_process";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { promisify } from "node:util";
import { readdir, readFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { loadPolicy } from "./architecture/policy.mjs";
import { pristineUpstreamFiles } from "./architecture/upstream-admission.mjs";
import {
  classifyLintDiagnostics,
  parseLintCommand,
  parseOxlintJsonReport,
} from "./cli-lint-admission.mjs";

const exec = promisify(execFile);
const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const cli = resolve(root, "apps/nibi-cli");

function resolvePackageOxlintBin(packageDir) {
  const pkgRequire = createRequire(join(packageDir, "package.json"));
  const oxlintPkgPath = pkgRequire.resolve("oxlint/package.json");
  const oxlintPkg = JSON.parse(readFileSync(oxlintPkgPath, "utf8"));
  const binRel = typeof oxlintPkg.bin === "string" ? oxlintPkg.bin : oxlintPkg.bin?.oxlint;
  if (!binRel) {
    throw new Error(`找不到 oxlint bin：${oxlintPkgPath}`);
  }
  return resolve(dirname(oxlintPkgPath), binRel);
}

async function main() {
  const policy = await loadPolicy(root);
  const pristine = await pristineUpstreamFiles(
    root,
    policy.global.acceptedUpstreamCommits,
    policy.global.acceptedUpstreamSnapshot,
  );
  let errors = 0,
    warnings = 0,
    accepted = 0;
  for (const parent of ["packages", "tools"]) {
    const entries = await readdir(resolve(cli, parent), { withFileTypes: true });
    for (const entry of entries.sort((a, b) => a.name.localeCompare(b.name))) {
      if (!entry.isDirectory()) continue;
      const cwd = resolve(cli, parent, entry.name);
      let manifest;
      try {
        manifest = JSON.parse(await readFile(resolve(cwd, "package.json"), "utf8"));
      } catch (error) {
        if (error.code === "ENOENT") continue;
        throw error;
      }
      if (!manifest.scripts?.lint) continue;
      const args = [...parseLintCommand(manifest.scripts.lint), "--format", "json"];
      // 沿用各包解析出的 oxlint 版本、cwd 和原参数，绕过 pnpm 包装避免引擎提示污染 JSON stdout。
      const oxlintBin = resolvePackageOxlintBin(cwd);
      let result;
      try {
        result = await exec(process.execPath, [oxlintBin, ...args], {
          cwd,
          maxBuffer: 16 * 1024 * 1024,
        });
      } catch (error) {
        if (error.code !== 1 || !error.stdout) throw error;
        result = error;
      }
      const report = parseOxlintJsonReport(result.stdout);
      if (!Array.isArray(report.diagnostics))
        throw new Error(`${manifest.name}: 无法解析 oxlint 结果`);
      const groups = classifyLintDiagnostics(report.diagnostics, {
        pristine,
        relativeDirectory: relative(root, cwd).replaceAll("\\", "/"),
      });
      // 非诊断性失败不能被“零错误”误判为成功。
      if (result.code === 1 && !report.diagnostics.some((item) => item.severity === "error"))
        throw new Error(`${manifest.name}: oxlint 异常退出：${result.stderr}`);
      for (const item of [...groups.errors, ...groups.warnings])
        console.log(
          `${manifest.name}: ${item.severity} ${item.filename} ${item.code}: ${item.message}`,
        );
      if (groups.accepted.length)
        console.log(`${manifest.name}: 接纳 ${groups.accepted.length} 项原样上游 max-lines 存量`);
      errors += groups.errors.length;
      warnings += groups.warnings.length;
      accepted += groups.accepted.length;
    }
  }
  console.log(
    `CLI lint: ${errors} errors, ${warnings} warnings, ${accepted} pristine upstream line-count diagnostics`,
  );
  return errors ? 1 : 0;
}

main()
  .then((code) => {
    process.exitCode = code;
  })
  .catch((error) => {
    console.error(error);
    process.exitCode = 1;
  });
