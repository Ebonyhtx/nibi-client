import assert from "node:assert/strict";
import { test } from "node:test";
import {
  classifyLintDiagnostics,
  parseLintCommand,
  parseOxlintJsonReport,
} from "../cli-lint-admission.mjs";

test("只接纳原样上游的行数诊断，其他错误与修改过的文件仍阻断", () => {
  const diagnostics = [
    { filename: "src/original.ts", code: "eslint(max-lines)", severity: "error" },
    { filename: "src/edited.ts", code: "eslint(max-lines)", severity: "error" },
    { filename: "src/original.ts", code: "typescript(no-explicit-any)", severity: "error" },
    { filename: "src/original.ts", code: "eslint(no-unused-vars)", severity: "warning" },
  ];
  const result = classifyLintDiagnostics(diagnostics, {
    relativeDirectory: "apps/nibi-cli/packages/example",
    pristine: new Set(["apps/nibi-cli/packages/example/src/original.ts"]),
  });
  assert.deepEqual(result.accepted, [diagnostics[0]]);
  assert.deepEqual(result.errors, diagnostics.slice(1, 3));
  assert.deepEqual(result.warnings, [diagnostics[3]]);
});

test("保留包原有参数；不默默绕过未知或复合命令", () => {
  assert.deepEqual(parseLintCommand("oxlint src tests --no-ignore"), [
    "src",
    "tests",
    "--no-ignore",
  ]);
  for (const command of [
    "tsc --noEmit",
    "oxlint src && echo done",
    "oxlint 'src path'",
    "oxlint --format text src",
  ])
    assert.throws(() => parseLintCommand(command), /不支持/);
});

test("parseOxlintJsonReport 忽略前置 BOM 或引擎提示前缀并解析 JSON", () => {
  const report = parseOxlintJsonReport(
    '\uFEFF WARN  Unsupported engine: wanted: {"node":"24.22.1"}\n{"diagnostics":[]}',
  );
  assert.deepEqual(report, { diagnostics: [] });
  assert.throws(() => parseOxlintJsonReport("plain error output"), /不包含 JSON/);
});
