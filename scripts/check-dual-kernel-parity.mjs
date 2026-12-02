#!/usr/bin/env node
/**
 * X02 双内核工具/权限对拍门禁（结构化部分）。
 *
 * 判据：canonical 清单 `packages/shared/src/kernel-contract/tool-parity.json` 必须
 *   1. 结构完整：版本、计数、side、只读/审批字段、权限名、错误码；
 *   2. 计数与数组一致（删条目却不更新 counts 会红）；
 *   3. 每个单侧工具/错误码都在 `capabilities.json` 有同 side 的例外登记；
 *   4. 反向也成立：capabilities 里 `tool.*` / `errorCode.*` / `permission.*` 的例外
 *      必须被 canonical 引用（陈旧例外会红）。
 *
 * 不在这里做的一件事：把清单和两侧**活注册表**逐项比较。那由
 * `apps/nibi-cli/packages/core/tests/tool-parity.test.ts`（Node builtInTools）与
 * `kernel/crates/tools/src/parity_tests.rs`（nibi-kernel-tools 注册表）执行；本脚本只读
 * JSON，所以能放进无需 pnpm install 的 policy job。
 *
 * 用法：
 *   node scripts/check-dual-kernel-parity.mjs [--json] [canonicalPath] [capabilitiesPath]
 * 退出码：0 = 通过；1 = 有命中。
 */
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  ALLOWED_SIDES,
  toolParityCounts,
  validateToolParity,
} from "./lib/dual-kernel-canonical-validate.mjs";
import {
  CONTRACT_FIXTURE_VERSION,
  buildToolContractDocument,
  compareToolContracts,
  contractSnapshotDrift,
  diffToolSchemas,
  nodeResultBudgetFacts,
  normalizeToolSchema,
  projectNodeContractTool,
  projectRustContractTool,
  runContractSelftest,
  rustResultBudgetFacts,
  stableClone,
  stableStringify,
  validateContractAllowlist,
} from "./lib/dual-kernel-contract-compare.mjs";

export {
  ALLOWED_SIDES,
  CONTRACT_FIXTURE_VERSION,
  buildToolContractDocument,
  compareToolContracts,
  diffToolSchemas,
  nodeResultBudgetFacts,
  normalizeToolSchema,
  projectNodeContractTool,
  projectRustContractTool,
  runContractSelftest,
  rustResultBudgetFacts,
  stableClone,
  stableStringify,
  toolParityCounts,
  validateContractAllowlist,
  validateToolParity,
};

const HERE = dirname(fileURLToPath(import.meta.url));
const DEFAULT_CANONICAL = join(
  HERE,
  "..",
  "packages",
  "shared",
  "src",
  "kernel-contract",
  "tool-parity.json",
);
const DEFAULT_CAPABILITIES = join(
  HERE,
  "..",
  "packages",
  "shared",
  "src",
  "kernel-contract",
  "capabilities.json",
);
const DEFAULT_CONTRACT_FIXTURE = join(HERE, "fixtures", "dual-kernel-tool-parity.json");
const NODE_CONTRACT_EXPORTER = join(HERE, "lib", "export-node-tool-contract.mjs");
const KERNEL_DIR = join(HERE, "..", "kernel");
const RUST_CONTRACT_TEST = "parity_tests::dump_tool_contract_for_dual_kernel_parity";

function parseContractJson(text, label) {
  try {
    return JSON.parse(text);
  } catch (error) {
    throw new Error(`${label} 输出的不是 JSON：${error.message}`);
  }
}

function runCommand(command, args, { cwd, env, timeoutMs, label }) {
  return new Promise((resolveRun, rejectRun) => {
    let settled = false;
    const finish = (callback, value) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      callback(value);
    };
    const child = spawn(command, args, {
      cwd,
      env: { ...process.env, ...env },
      stdio: ["ignore", "pipe", "pipe"],
      windowsHide: true,
    });
    let stdout = "";
    let stderr = "";
    const timer = setTimeout(() => {
      child.kill();
      finish(rejectRun, new Error(`${label} 超时（${Math.round(timeoutMs / 1000)}s）`));
    }, timeoutMs);
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    child.on("error", (error) => {
      finish(rejectRun, new Error(`${label} 启动失败：${error.message}`));
    });
    child.on("close", (code) => {
      finish(resolveRun, { code, stdout, stderr });
    });
  });
}

function tail(text, maxLines = 20) {
  return String(text).trim().split(/\r?\n/).slice(-maxLines).join("\n");
}

export async function extractNodeToolContract() {
  const result = await runCommand(process.execPath, ["--import", "tsx", NODE_CONTRACT_EXPORTER], {
    cwd: resolve(HERE, ".."),
    timeoutMs: 120_000,
    label: "Node 工具契约导出",
  });
  if (result.code !== 0) {
    throw new Error(
      `Node 工具契约导出失败（exit ${result.code}）；先确认 pnpm install 完成：\n${tail(result.stderr)}`,
    );
  }
  return parseContractJson(result.stdout, "Node 工具契约导出");
}

export async function extractRustToolContract() {
  const outputPath = join(tmpdir(), `nibi-rust-tool-contract-${process.pid}-${Date.now()}.json`);
  try {
    const result = await runCommand(
      "cargo",
      [
        "test",
        "--locked",
        "--offline",
        "-p",
        "nibi-kernel-tools",
        "--lib",
        RUST_CONTRACT_TEST,
        "--",
        "--exact",
        "--nocapture",
      ],
      {
        cwd: KERNEL_DIR,
        env: { NIBI_DUAL_KERNEL_CONTRACT_OUT: outputPath },
        timeoutMs: 600_000,
        label: "Rust 工具契约导出",
      },
    );
    if (result.code !== 0) {
      throw new Error(
        `Rust 工具契约导出失败（exit ${result.code}）；需要可离线编译的 cargo 与 kernel/target：\n${tail(result.stderr)}`,
      );
    }
    if (!existsSync(outputPath)) {
      throw new Error(
        `Rust 工具契约导出没有写文件 ${outputPath}；确认 ${RUST_CONTRACT_TEST} 已被 cargo 执行`,
      );
    }
    return parseContractJson(await readFile(outputPath, "utf8"), "Rust 工具契约导出");
  } finally {
    await rm(outputPath, { force: true });
  }
}

async function loadCanonicalDocument() {
  return readJson(DEFAULT_CANONICAL);
}

async function readFixture(fixturePath) {
  if (!existsSync(fixturePath)) {
    throw new Error(
      `找不到 contract fixture ${fixturePath}；先跑 node scripts/check-dual-kernel-parity.mjs --update`,
    );
  }
  return parseContractJson(await readFile(fixturePath, "utf8"), "contract fixture");
}

async function writeFixture(fixturePath, document) {
  const directory = dirname(fixturePath);
  const { mkdir } = await import("node:fs/promises");
  await mkdir(directory, { recursive: true });
  await writeFile(fixturePath, `${JSON.stringify(stableClone(document), null, 2)}\n`, "utf8");
}

async function updateContractFixture(fixturePath) {
  let previousAllowlist = [];
  if (existsSync(fixturePath)) {
    try {
      previousAllowlist = (await readFixture(fixturePath)).allowlist ?? [];
    } catch (error) {
      console.error(`[dual-kernel-parity] 旧 fixture 读不了，allowlist 从空开始：${error.message}`);
    }
  }
  const canonical = await loadCanonicalDocument();
  const [nodeContract, rustContract] = await Promise.all([
    extractNodeToolContract(),
    extractRustToolContract(),
  ]);
  const { document, errors } = buildToolContractDocument({
    nodeTools: nodeContract.tools,
    rustTools: rustContract.tools,
    canonical,
    allowlist: previousAllowlist,
  });
  await writeFixture(fixturePath, document);
  const comparison = compareToolContracts(document);
  const allErrors = [...errors, ...comparison.errors];
  console.log(
    `[dual-kernel-parity] 已写入 ${fixturePath}：工具 ${Object.keys(document.tools).length}，` +
      `跨内核差异 ${comparison.differences.length}，allowlist 命中 ${comparison.allowlisted}/${comparison.allowlistEntries}`,
  );
  if (allErrors.length > 0) {
    for (const message of allErrors) {
      console.error(`[dual-kernel-parity] FAIL ${message}`);
    }
    console.error(
      `[dual-kernel-parity] --update 已完成写入，但 ${allErrors.length} 条未收口；把真实差异按 tool/field 写入 allowlist（含 reason 与 reviewAfter）后重跑`,
    );
    return 1;
  }
  console.log("[dual-kernel-parity] PASS：contract fixture 已更新且全部差异都有 allowlist");
  return 0;
}

async function checkContractFixture(fixturePath, { live, json }) {
  let fixture;
  let liveErrors = [];
  try {
    fixture = await readFixture(fixturePath);
    if (live) {
      const canonical = await loadCanonicalDocument();
      const [nodeContract, rustContract] = await Promise.all([
        extractNodeToolContract(),
        extractRustToolContract(),
      ]);
      const { document: liveDocument, errors } = buildToolContractDocument({
        nodeTools: nodeContract.tools,
        rustTools: rustContract.tools,
        canonical,
        allowlist: fixture.allowlist ?? [],
      });
      liveErrors = [...errors, ...contractSnapshotDrift(fixture, liveDocument)];
    }
  } catch (error) {
    if (json) {
      console.log(JSON.stringify({ ok: false, errors: [error.message] }, null, 2));
    } else {
      console.error(`[dual-kernel-parity] FAIL ${error.message}`);
    }
    return 1;
  }
  const comparison = compareToolContracts(fixture);
  const errors = [...liveErrors, ...comparison.errors];
  if (json) {
    console.log(
      JSON.stringify(
        {
          ok: errors.length === 0,
          live: Boolean(live),
          fixture: fixturePath,
          tools: Object.keys(fixture.tools ?? {}).length,
          differences: comparison.differences.length,
          allowlisted: comparison.allowlisted,
          allowlistEntries: comparison.allowlistEntries,
          errors,
        },
        null,
        2,
      ),
    );
    return errors.length === 0 ? 0 : 1;
  }
  if (errors.length > 0) {
    for (const message of errors) {
      console.error(`[dual-kernel-parity] FAIL ${message}`);
    }
    console.error(
      `[dual-kernel-parity] ${errors.length} 条命中（工具 ${Object.keys(fixture.tools ?? {}).length}，差异 ${comparison.differences.length}，allowlist ${comparison.allowlistEntries}）`,
    );
    return 1;
  }
  console.log(
    `[dual-kernel-parity] PASS：schema/结果预算 fixture ${Object.keys(fixture.tools ?? {}).length} 个工具，` +
      `跨内核差异 ${comparison.differences.length} 全部命中 allowlist ${comparison.allowlisted}/${comparison.allowlistEntries}` +
      `${live ? "；活契约与 fixture 一致" : ""}（${fixturePath}）`,
  );
  return 0;
}

function parseArgs(argv) {
  const options = {
    mode: "legacy",
    json: false,
    help: false,
    live: false,
    fixture: null,
    paths: [],
  };
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === "--json") options.json = true;
    else if (argument === "--help" || argument === "-h") options.help = true;
    else if (argument === "--live") options.live = true;
    else if (argument === "--update") {
      if (options.mode !== "legacy") throw new Error("--update/--check/--selftest 只能选一个");
      options.mode = "update";
    } else if (argument === "--check") {
      if (options.mode !== "legacy") throw new Error("--update/--check/--selftest 只能选一个");
      options.mode = "check";
    } else if (argument === "--selftest") {
      if (options.mode !== "legacy") throw new Error("--update/--check/--selftest 只能选一个");
      options.mode = "selftest";
    } else if (argument === "--fixture") {
      index += 1;
      if (!argv[index]) throw new Error("--fixture 需要路径");
      options.fixture = argv[index];
    } else if (argument.startsWith("--fixture=")) {
      options.fixture = argument.slice("--fixture=".length);
    } else if (argument.startsWith("--")) {
      throw new Error(`未知参数 ${argument}`);
    } else {
      options.paths.push(argument);
    }
  }
  if (options.mode === "legacy" && (options.live || options.fixture)) {
    throw new Error("--live/--fixture 只用于 --check / --update / --selftest");
  }
  if (options.mode === "update" && options.live) {
    throw new Error("--update 已经会重新导出活契约，不要再加 --live");
  }
  if (options.mode === "selftest" && options.live) {
    throw new Error("--selftest 不导出活契约，不能用 --live");
  }
  return options;
}

async function readJson(path) {
  try {
    return JSON.parse(await readFile(path, "utf8"));
  } catch (error) {
    throw new Error(`读不到或解析失败 ${path}: ${error.message}`);
  }
}

function printHelp() {
  console.log(`用法：
  node scripts/check-dual-kernel-parity.mjs [--json] [canonicalPath] [capabilitiesPath]
      结构化清单门禁（工具名/权限/错误码），默认模式。

  node scripts/check-dual-kernel-parity.mjs --check [--json] [--live] [--fixture <path>]
      比较入库的工具 input schema / 结果预算 fixture；差异必须命中 allowlist。
      --live  另外重新导出 Node/Rust 活契约，检查 fixture 是否已过期（需要 pnpm + cargo）。

  node scripts/check-dual-kernel-parity.mjs --update [--fixture <path>]
      从源码重新生成 fixture（Node: tsx 载入 src；Rust: cargo test 导出）。
      未登记的差异或陈旧/过期 allowlist 会让命令以 1 退出，写完也不放行。

  node scripts/check-dual-kernel-parity.mjs --selftest [--json] [--fixture <path>]
      变异自测：证明未登记差异、过期/陈旧 allowlist 会让门禁变红（不跑 cargo/tsx）。`);
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) {
    printHelp();
    return;
  }
  if (options.mode === "update") {
    const fixturePath = resolve(options.fixture ?? options.paths[0] ?? DEFAULT_CONTRACT_FIXTURE);
    process.exit(await updateContractFixture(fixturePath));
  }
  if (options.mode === "check") {
    const fixturePath = resolve(options.fixture ?? options.paths[0] ?? DEFAULT_CONTRACT_FIXTURE);
    process.exit(
      await checkContractFixture(fixturePath, {
        live: options.live,
        json: options.json,
      }),
    );
  }
  if (options.mode === "selftest") {
    const fixturePath = resolve(options.fixture ?? options.paths[0] ?? DEFAULT_CONTRACT_FIXTURE);
    let fixture;
    try {
      fixture = await readFixture(fixturePath);
    } catch (error) {
      if (options.json) {
        console.log(JSON.stringify({ ok: false, errors: [error.message] }, null, 2));
      } else {
        console.error(`[dual-kernel-parity] FAIL ${error.message}`);
      }
      process.exit(1);
    }
    const selftest = runContractSelftest(fixture);
    if (options.json) {
      console.log(JSON.stringify(selftest, null, 2));
    } else {
      for (const result of selftest.results) {
        console.log(
          `[dual-kernel-parity] ${result.caught ? "PASS" : "FAIL"} selftest: ${result.label}`,
        );
        if (!result.caught) {
          for (const message of result.errors) {
            console.error(`  - ${message}`);
          }
        }
      }
      console.log(
        selftest.ok
          ? `[dual-kernel-parity] SELFTEST PASS（${selftest.results.length}/${selftest.results.length} 变异被拦住）`
          : "[dual-kernel-parity] SELFTEST FAIL",
      );
    }
    process.exit(selftest.ok ? 0 : 1);
  }

  const { json, paths } = options;
  const canonicalPath = resolve(paths[0] ?? DEFAULT_CANONICAL);
  const capabilitiesPath = resolve(paths[1] ?? DEFAULT_CAPABILITIES);

  let document;
  let capabilities;
  try {
    document = await readJson(canonicalPath);
    capabilities = await readJson(capabilitiesPath);
  } catch (error) {
    if (json) {
      console.log(JSON.stringify({ ok: false, errors: [error.message] }, null, 2));
    } else {
      console.error(`[dual-kernel-parity] FAIL ${error.message}`);
    }
    process.exit(1);
  }

  const errors = validateToolParity(document, capabilities);
  const counts = toolParityCounts(document, capabilities);
  if (json) {
    console.log(JSON.stringify({ ok: errors.length === 0, counts, errors }, null, 2));
    process.exit(errors.length === 0 ? 0 : 1);
  }

  if (errors.length > 0) {
    for (const message of errors) {
      console.error(`[dual-kernel-parity] FAIL ${message}`);
    }
    console.error(
      `[dual-kernel-parity] ${errors.length} 条命中（工具 ${counts.tools}，权限名 ${counts.permissions}，错误码 ${counts.errorCodes}）`,
    );
    process.exit(1);
  }

  console.log(
    `[dual-kernel-parity] PASS：工具 ${counts.tools}（both ${counts.bothTools} / node ${counts.nodeOnlyTools} / rust ${counts.rustOnlyTools}；` +
      `Node 覆盖 ${counts.nodeTools}、Rust 覆盖 ${counts.rustTools}）、权限名 ${counts.permissions}、` +
      `错误码 ${counts.errorCodes}（both ${counts.bothErrorCodes} / node ${counts.nodeOnlyErrorCodes} / rust ${counts.rustOnlyErrorCodes}）、` +
      `排除项 ${counts.excluded}、单侧例外 ${counts.exceptions}（${canonicalPath}）`,
  );
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main();
}
