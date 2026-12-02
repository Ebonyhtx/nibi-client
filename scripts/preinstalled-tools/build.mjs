#!/usr/bin/env node
/**
 * 预装工具制作管线 —— 编排入口（NIBI 版）。
 *
 * 上游 scripts/preinstalled-tools/ 的制作管线只有 README 与 catalog.test.ts 进了仓库
 * （转换器本体是内部件），本目录按其职责文档做 NIBI 化移植：每件制品一个独立步骤
 * （tools/*.mjs，可单独重跑）、下载缓存（重复运行不重下官方制品）、sha256 记录、
 * 产物输出 `<output-dir>/preinstalled-tools/<toolId>/<resourceId>.tar.gz` + entry.json、
 * catalog 条目 schema 与 shared preinstalledToolArchiveSchema 对齐（download 字段）。
 *
 * 用法：
 *   node scripts/preinstalled-tools/build.mjs --only qpdf,pandoc   # 只做指定工具
 *   node scripts/preinstalled-tools/build.mjs --resume             # 跳过已完成（归档+摘要一致）的工具
 *   node scripts/preinstalled-tools/build.mjs --prefetch --only python  # 只预热下载缓存
 *   node scripts/preinstalled-tools/build.mjs --no-verify          # 跳过安装验收（不推荐）
 *
 * 产物与缓存放仓库外（%TEMP% 默认值），大文件不留仓；catalog JSON 最后汇总写进
 * packages/desktop/src/preinstalled-tools/catalog.json（进仓，供后续内置进包）。
 */
import { mkdir, readdir, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { readEntryJson } from "./common/assembly.mjs";
import { verifyArchiveChecksum } from "./common/verify.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(HERE, "..", "..");
const CATALOG_OUT = join(
  REPO_ROOT,
  "packages",
  "desktop",
  "src",
  "preinstalled-tools",
  "catalog.json",
);

function parseArgs(argv) {
  const args = { verify: true, prefetch: false, resume: false };
  for (let index = 0; index < argv.length; index += 1) {
    const value = argv[index];
    if (value === "--only")
      args.only = argv[++index]
        ?.split(",")
        .map((item) => item.trim())
        .filter(Boolean);
    else if (value === "--output-dir") args.outputDir = argv[++index];
    else if (value === "--cache-dir") args.cacheDir = argv[++index];
    else if (value === "--work-dir") args.workDir = argv[++index];
    else if (value === "--no-verify") args.verify = false;
    else if (value === "--prefetch") args.prefetch = true;
    else if (value === "--resume") args.resume = true;
    else if (value === "--help" || value === "-h") args.help = true;
    else throw new Error(`未知参数: ${value}`);
  }
  return args;
}

const helpText = `
预装工具制品制作管线（win32-x64 先行；darwin 留 TODO）
  --only <a,b,c>      只做指定 toolId（python,qpdf,pandoc,poppler,libreoffice,nibi-math-venv,nibi-math-tex）
  --resume            输出目录里已有有效归档（大小+sha256 与 entry.json 一致）时跳过该工具
  --prefetch          只下载输入到缓存，不做制作
  --no-verify         跳过「解包+运行检查」验收（默认开启）
  --output-dir <dir>  制品输出目录（默认 %TEMP%/nibi-preinstall-artifacts）
  --cache-dir <dir>   下载缓存目录（默认 %TEMP%/nibi-preinstall-cache）
  --work-dir <dir>    制作工作目录（默认 <output-dir>/work）
`;

function createLogger(prefix) {
  return {
    info: (message) => console.log(`[${new Date().toISOString()}] [${prefix}] ${message}`),
    warn: (message) => console.warn(`[${new Date().toISOString()}] [${prefix}] WARN ${message}`),
  };
}

export async function alreadyBuilt(outputDir, toolId) {
  let entry;
  try {
    entry = await readEntryJson(outputDir, toolId);
  } catch {
    return false;
  }
  const archiveDir = join(outputDir, "preinstalled-tools", toolId);
  const archivePath = join(archiveDir, `${entry.resourceId}.tar.gz`);
  const exists = await stat(archivePath)
    .then((s) => s.isFile())
    .catch(() => false);
  if (!exists) return false;
  try {
    await verifyArchiveChecksum(archivePath, entry.download);
    return true;
  } catch (error) {
    console.warn(`[${toolId}] 已有归档校验失败，将重做: ${error.message}`);
    return false;
  }
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.help) {
    console.log(helpText);
    return;
  }
  const outputDir = resolve(args.outputDir ?? join(tmpdir(), "nibi-preinstall-artifacts"));
  const cacheDir = resolve(args.cacheDir ?? join(tmpdir(), "nibi-preinstall-cache"));
  const workDir = resolve(args.workDir ?? join(outputDir, "work"));
  const verifyDir = resolve(join(workDir, "verify"));
  await mkdir(outputDir, { recursive: true });
  await mkdir(cacheDir, { recursive: true });
  await mkdir(workDir, { recursive: true });
  await mkdir(verifyDir, { recursive: true });

  const { TOOL_BUILDERS } = await import("./tools/index.mjs");
  const selected = args.only ?? TOOL_BUILDERS.map((tool) => tool.toolId);
  const unknown = selected.filter(
    (toolId) => !TOOL_BUILDERS.some((tool) => tool.toolId === toolId),
  );
  if (unknown.length) {
    throw new Error(
      `未知 toolId: ${unknown.join(", ")}（可选：${TOOL_BUILDERS.map((tool) => tool.toolId).join(", ")}）`,
    );
  }

  const context = {
    outputDir,
    cacheDir,
    workDir,
    verifyDir,
    verify: args.verify,
    prefetch: args.prefetch,
  };
  const summary = [];
  for (const tool of TOOL_BUILDERS.filter((candidate) => selected.includes(candidate.toolId))) {
    const log = createLogger(tool.toolId);
    if (args.resume && (await alreadyBuilt(outputDir, tool.toolId))) {
      log.info("已有有效归档，--resume 跳过");
      summary.push({ toolId: tool.toolId, status: "skipped (resume)" });
      continue;
    }
    if (args.resume || args.prefetch) {
      // resume/prefetch 不清产物；全新制作先把该工具旧产物清掉（上游：每次使用新输出目录）。
    } else {
      await rm(join(outputDir, "preinstalled-tools", tool.toolId), {
        recursive: true,
        force: true,
      });
    }
    const startedAt = Date.now();
    try {
      await tool.build(context, log);
      summary.push({
        toolId: tool.toolId,
        status: args.prefetch ? "prefetched" : "built",
        durationMs: Date.now() - startedAt,
      });
    } catch (error) {
      console.error(`[${tool.toolId}] 制作失败: ${error.stack ?? error.message}`);
      summary.push({ toolId: tool.toolId, status: "failed", error: error.message });
      throw error;
    }
  }

  if (!args.prefetch) {
    const catalog = await assembleCatalog(outputDir, selected);
    const target = resolve(args.catalogOut ?? CATALOG_OUT);
    await mkdir(dirname(target), { recursive: true });
    await writeFile(target, JSON.stringify(catalog, null, 2) + "\n");
    await writeFile(
      join(outputDir, "preinstalled-tools", "catalog.json"),
      JSON.stringify(catalog, null, 2) + "\n",
    );
    console.log(`catalog 已写出 (${catalog.length} 个工具): ${target}`);
  }
  console.log("管线完成：", JSON.stringify(summary, null, 2));
}

/** 从输出目录收集 entry.json 汇总成 catalog 工具条目（保持工具顺序稳定）。 */
export async function assembleCatalog(outputDir, toolIds) {
  const catalogRoot = join(outputDir, "preinstalled-tools");
  const present = await readdir(catalogRoot, { withFileTypes: true }).catch(() => []);
  const tools = [];
  for (const toolId of toolIds) {
    if (!present.some((entry) => entry.isDirectory() && entry.name === toolId)) continue;
    const entry = await readEntryJson(outputDir, toolId);
    const { provenance: _provenance, ...resource } = entry;
    tools.push({
      toolId: entry.toolId,
      displayName: entry.displayName,
      resources: [resource],
    });
  }
  return tools;
}

// 仅直接执行本文件时运行 CLI（被 import 时不跑，供测试复用 assembleCatalog / alreadyBuilt）。
if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch((error) => {
    console.error(error.stack ?? error.message);
    process.exitCode = 1;
  });
}
