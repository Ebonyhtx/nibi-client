/**
 * 预装工具 CDN 安装事务（Main 进程；从 desktopPreinstalledTools.ts 拆出，单文件行数门禁
 * + 职责边界：本模块只做「装」，状态装配与移除留在 desktopPreinstalledTools.ts）。
 *
 * 占位符展开、入口文件形态（shim / sh 双字段）、retire 语义与 shim 登记链
 * （apps/nibi-cli 各插件包 tools/nibi_kit/preinstalled.py）和制作管线验收
 * （scripts/preinstalled-tools/common/verify.mjs）同一套语义；本地清单读写复用
 * desktopPreinstalledTools.ts 的 fail-safe 机械。
 */
import { spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { createReadStream } from "node:fs";
import { chmod, mkdir, readFile, readdir, rename, rm, stat, writeFile } from "node:fs/promises";
import { join, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";
import { extract as tarExtract } from "tar";
import {
  preinstalledToolsCatalogSchemaVersion,
  preinstalledToolEntryRemovalFiles,
  resolvePreinstalledToolsPaths,
  type PreinstalledToolCatalogEntry,
  type PreinstalledToolsBuiltinCatalog,
  type PreinstalledToolInstallProgress,
  type PreinstalledToolInstallResult,
  type PreinstalledToolRuntimeCheck,
  type PreinstalledToolRuntimeCheckResult,
  type PreinstalledToolsRelease,
} from "@nibi/shared/preinstalled-tools";
import {
  checkPreinstalledToolDownloadSpace,
  downloadPreinstalledToolArchive,
  PreinstalledToolDownloadFailure,
  resolvePreinstalledToolsCdnBaseUrls,
} from "./desktopPreinstalledToolsDownload.js";
import {
  loadBuiltinPreinstalledCatalog,
  matchBuiltinResource,
} from "./desktopPreinstalledToolsBuiltin.js";
import {
  CATALOG_FILE_NAME,
  cleanRetiredPreinstalledEntries,
  loadPreinstalledToolsCatalogFile,
  removePreinstalledEntryFile,
  retirePreinstalledExecutable,
  writeAtomically,
  writeCatalogWithIntegrity,
} from "./desktopPreinstalledTools.js";

/* ============================== 安装事务 ============================== */
/*
 * 照上游 installation.ts / coordinator.ts 的语义收敛（NIBI 规模）：
 *
 *   内置 catalog 条目 → CDN 下载（复用既有事务，sha256 校验；已发布归档字节一致则复用，
 *   避免重装/重试重复拉 GB 级制品）→ 解包到 `<toolDir>/.staging-<uuid>/unpack`（npm tar，
 *   路径逃逸守卫）→ 按 rewrite 声明改写占位符（text 模式；其余如实拒绝）→ requiredFiles
 *   门禁 → **目录发布**（旧安装目录先改名移走，新目录原子 rename 顶上）→ runtimeChecks
 *   真跑验收（对照最终安装目录；失败即回滚目录，入口与清单零改动）→ 写入口（shim / sh
 *   双形态，升级 retire 语义）→ 读改写登记本地清单（原子写 + sha256 sidecar）→ 尽力清理
 *   同工具的被替代产物（旧版本目录 / 旧归档 / staging 残留）。
 *
 * 原子性：
 * - 发布前的任何失败 → 只清 staging，磁盘上没有其它改动；
 * - 验收失败 → 回滚目录（新目录删除、旧目录还原），入口与清单零改动；
 * - 入口/清单写失败 → 不回滚已发布目录（重试幂等），状态以 entryOutOfSync / 无主文件
 *   如实呈现（与移除链路的容差一致）；
 * - 清单损坏（存在但装配失败）→ 拒绝安装（fail-safe：归属未知，不重建不合并）。
 * - 失败绝不回收既有入口、绝不写坏清单。
 */

/** 安装事务的阶段化失败（IPC 层折成结构化回执给 UI 分类展示）。 */
export class PreinstalledToolInstallPhaseError extends Error {
  constructor(
    readonly phase:
      | "builtin-catalog"
      | "local-catalog"
      | "download"
      | "unpack"
      | "rewrite"
      | "required-files"
      | "publish"
      | "runtime-check"
      | "entries"
      | "catalog-write",
    message: string,
    readonly kind?: string,
    options?: ErrorOptions,
  ) {
    super(message, options);
    this.name = "PreinstalledToolInstallPhaseError";
  }
}

/** ${INSTALL_DIR} / ${INSTALL_DIR_URL} 展开语义（与 shim 登记链、制作管线验收同一套）。 */
function expandInstallPlaceholders(
  value: string,
  context: { installDir: string; checkTempUrl?: string },
): string {
  let expanded = value.split("${INSTALL_DIR_URL}").join(pathToFileURL(context.installDir).href);
  if (context.checkTempUrl !== undefined)
    expanded = expanded.split("${CHECK_TEMP_URL}").join(context.checkTempUrl);
  return expanded.split("${INSTALL_DIR}").join(context.installDir);
}

function applyEntryEnvActions(
  baseEnv: NodeJS.ProcessEnv,
  specs: PreinstalledToolCatalogEntry["env"],
  context: { installDir: string; checkTempUrl?: string },
): NodeJS.ProcessEnv {
  const env = { ...baseEnv };
  for (const spec of specs) {
    if (spec.action === "unset") {
      delete env[spec.name];
      continue;
    }
    const value = expandInstallPlaceholders(spec.value ?? "", context);
    if (spec.action === "set") env[spec.name] = value;
    else if (spec.action === "default") {
      if (env[spec.name] === undefined || env[spec.name] === "") env[spec.name] = value;
    }
  }
  return env;
}

/** sh 单引号转义（与 shim 登记链 nibi_kit/preinstalled.py 的 shellQuote 同款）。 */
function shellQuote(value: string): string {
  return `'${value.replace(/'/g, "'\\''")}'`;
}

/**
 * 无扩展名 sh 脚本入口（exec 形态与 shim 登记链 build_entry_script 一致；env 处理按
 * catalog 声明补齐——登记链的本地安装工具不带 env 声明，CDN 安装资源带）。
 * 目标路径转 posix 斜杠：MSYS bash 对 `C:/...` 与反斜杠都接受，前者不需要转义。
 */
function buildEntryScript(
  target: string,
  args: readonly string[],
  envSpecs: PreinstalledToolCatalogEntry["env"],
  context: { installDir: string },
): string {
  const lines: string[] = ["#!/bin/sh"];
  for (const spec of envSpecs) {
    if (spec.action === "unset") {
      // 变量名是安全的标识符（schema 侧只保证非空；unset 的名字不带引号，POSIX sh 同形）。
      lines.push(`unset ${spec.name}`);
    } else if (spec.action === "set") {
      lines.push(`export ${spec.name}=${shellQuote(expandInstallPlaceholders(spec.value ?? "", context))}`);
    } else {
      lines.push(
        `if [ -z "\${${spec.name}:-}" ]; then export ${spec.name}=${shellQuote(expandInstallPlaceholders(spec.value ?? "", context))}; fi`,
      );
    }
  }
  const quotedArgs = args.map(shellQuote).join(" ");
  const suffix = quotedArgs ? ` ${quotedArgs}` : "";
  lines.push(`exec ${shellQuote(target.replace(/\\/g, "/"))}${suffix} "$@"`);
  return `${lines.join("\n")}\n`;
}

/**
 * 入口 shim 配置（`<name>.shim`，UTF-8 JSON，schemaVersion 与 shim 登记链一致 = 1）。
 * 占位符在写入时展开（windows-entry-shim.md 规格）；unset 条目不带 value（shim 解析器
 * 按 (action == unset) == (value 缺席) 校验）。
 */
function buildShimConfig(
  target: string,
  args: readonly string[],
  envSpecs: PreinstalledToolCatalogEntry["env"],
  context: { installDir: string },
): string {
  const env = envSpecs.map((spec) =>
    spec.action === "unset"
      ? { name: spec.name, action: spec.action }
      : {
          name: spec.name,
          action: spec.action,
          value: expandInstallPlaceholders(spec.value ?? "", context),
        },
  );
  return `${JSON.stringify(
    { schemaVersion: 1, target, args: [...args], env },
    null,
    2,
  )}\n`;
}

/** 把 shim 程序副本放进 bin/<name>.exe（登记链 _place_shim_executable 同款维护语义）。 */
async function placeShimExecutable(
  binDir: string,
  name: string,
  shimBytes: Buffer,
): Promise<void> {
  const executable = join(binDir, `${name}.exe`);
  try {
    const existing = await readFile(executable);
    if (existing.equals(shimBytes)) return; // bin 里已是同一 shim 字节：不碰可能正在运行的 .exe
  } catch {
    // 不存在 / 读不到（正在被占用）都走替换流程。
  }
  if (
    await stat(executable)
      .then(() => true)
      .catch(() => false)
  )
    await retirePreinstalledExecutable(binDir, `${name}.exe`);
  const temporary = join(binDir, `.${name}.exe-${randomUUID()}`);
  try {
    await writeFile(temporary, shimBytes);
    await rename(temporary, executable);
  } finally {
    await rm(temporary, { force: true });
  }
}

/** 同一入口名换形态登记：先撤旧形态遗留文件（照登记链 _prune_alternate_forms）。 */
async function pruneAlternateEntryForms(
  binDir: string,
  name: string,
  keepForm: "script" | "shim",
): Promise<void> {
  const legacy =
    keepForm === "shim" ? [name] : [`${name}.exe`, `${name}.shim`];
  for (const stale of legacy) await removePreinstalledEntryFile(binDir, stale);
}

/**
 * 发布 staged 安装目录：旧目录先改名移走（`.replaced-<uuid>`），staged 目录原子 rename
 * 顶上。返回被替换的旧目录路径（成功后由调用方尽力清理）；rename 失败时还原旧目录。
 */
async function publishStagedInstallDir(
  stagingDir: string,
  toolDir: string,
  finalDir: string,
): Promise<string | null> {
  await mkdir(toolDir, { recursive: true });
  let displaced: string | null = null;
  if (
    await stat(finalDir)
      .then(() => true)
      .catch(() => false)
  ) {
    displaced = join(toolDir, `.replaced-${randomUUID()}`);
    await rename(finalDir, displaced);
  }
  try {
    await rename(stagingDir, finalDir);
  } catch (error) {
    if (displaced) await rename(displaced, finalDir).catch(() => undefined);
    throw error;
  }
  return displaced;
}

/** 发布归档的字节一致性复核（复用已发布归档前先验大小 + sha256）。 */
async function publishedArchiveMatches(
  archivePath: string,
  expected: { sizeBytes: number; sha256: string },
): Promise<boolean> {
  const info = await stat(archivePath)
    .then((value) => (value.isFile() ? value : null))
    .catch(() => null);
  if (!info || info.size !== expected.sizeBytes) return false;
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(archivePath)) hash.update(chunk as Buffer);
  return hash.digest("hex") === expected.sha256;
}

/**
 * 解包归档到全新目录（npm tar；归档字节已经过下载事务 sha256 校验）。路径逃逸守卫：
 * 归档条目解析后必须仍落在解包目录内，否则按损坏归档拒绝（不假装能安全处理）。
 */
async function unpackPreinstalledArchive(
  archivePath: string,
  stagingDir: string,
): Promise<string> {
  const unpackDir = join(stagingDir, "unpack");
  await mkdir(unpackDir, { recursive: true });
  const resolvedStaging = `${unpackDir}${sep}`;
  await tarExtract({
    file: archivePath,
    cwd: unpackDir,
    filter: (entryPath) => {
      const resolved = resolve(unpackDir, entryPath);
      if (resolved === unpackDir || resolved.startsWith(resolvedStaging)) return true;
      throw new PreinstalledToolInstallPhaseError(
        "unpack",
        `归档条目逃逸解包目录，已拒绝解包: ${entryPath}`,
      );
    },
  });
  return unpackDir;
}

/** 运行检查输出超长截断（制作管线验收同款 8000 字节口径）。 */
function truncateCheckOutput(output: string): string {
  return output.length > 8000 ? `${output.slice(0, 8000)}…(+${output.length - 8000} bytes)` : output;
}

/** 真跑一条运行检查（语义与制作管线 verify.mjs runRuntimeCheck 一致，对照最终安装目录）。 */
function runInstallRuntimeCheck(input: {
  installDir: string;
  entry: PreinstalledToolCatalogEntry;
  check: PreinstalledToolRuntimeCheck;
  checkTempUrl: string;
  env: NodeJS.ProcessEnv;
}): Promise<PreinstalledToolRuntimeCheckResult> {
  const { installDir, entry, check, checkTempUrl, env } = input;
  const target = join(installDir, ...entry.target.split("/"));
  const context = { installDir, checkTempUrl };
  const childEnv = applyEntryEnvActions(env, entry.env, context);
  const args = check.args.map((value) => expandInstallPlaceholders(value, context));
  return new Promise((done) => {
    const startedAt = Date.now();
    let output = "";
    let timedOut = false;
    let settled = false;
    let child: ReturnType<typeof spawn>;
    try {
      child = spawn(target, args, { cwd: installDir, env: childEnv, windowsHide: true });
    } catch (error) {
      done({
        entry: check.entry,
        args,
        ok: false,
        exitCode: null,
        timedOut: false,
        durationMs: 0,
        output: String(error),
      });
      return;
    }
    const timer = setTimeout(() => {
      timedOut = true;
      child.kill();
    }, check.timeoutMs);
    child.stdout?.on("data", (chunk: Buffer) => (output += chunk.toString("utf8")));
    child.stderr?.on("data", (chunk: Buffer) => (output += chunk.toString("utf8")));
    const finish = (exitCode: number | null, spawnError?: unknown) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (spawnError !== undefined && output.length === 0) output = String(spawnError);
      done({
        entry: check.entry,
        args,
        ok: !timedOut && exitCode === 0 && output.includes(check.expectedOutput),
        exitCode,
        timedOut,
        durationMs: Date.now() - startedAt,
        output: truncateCheckOutput(output),
      });
    };
    child.on("error", (error) => finish(null, error));
    child.on("close", (code) => finish(code));
  });
}

/**
 * 安装/更新一个工具（内置 catalog 条目 → CDN 下载 → 解包 → 改写 → 发布 → 验收 →
 * 入口 → 登记）。失败分类与原子性语义见本区块头注释；progress 相位事件供 UI 展示。
 *
 * - `shimSource`：Windows 原生入口 shim 的绝对路径（IPC 层经 resolvePreinstalledEntryShimPath
 *   解析）。缺省/文件不在场 → 回退 sh 脚本入口（登记链同一决策语义）；显式传 null 强制
 *   sh 形态（测试用）。
 * - `builtinCatalog`：注入内置 catalog（测试用）；缺省读随包 JSON。
 */
export async function installPreinstalledTool(input: {
  dataRoot: string;
  release: PreinstalledToolsRelease;
  toolId: string;
  env?: NodeJS.ProcessEnv;
  signal?: AbortSignal;
  platform?: NodeJS.Platform;
  arch?: string;
  shimSource?: string | null;
  builtinCatalog?: PreinstalledToolsBuiltinCatalog;
  log?: { warn(message: string, details?: unknown): void; info?(message: string): void };
  onProgress?: (progress: PreinstalledToolInstallProgress) => void;
}): Promise<PreinstalledToolInstallResult> {
  const env = input.env ?? process.env;
  const platformName = input.platform ?? process.platform;
  const archName = input.arch ?? process.arch;
  const signal = input.signal ?? new AbortController().signal;
  const log = input.log ?? console;
  const progress = (value: PreinstalledToolInstallProgress["phase"], extra?: Partial<PreinstalledToolInstallProgress>) =>
    input.onProgress?.({ toolId: input.toolId, phase: value, ...extra });
  const { rootDir, binDir, toolsDir } = resolvePreinstalledToolsPaths(input);
  let phase: PreinstalledToolInstallPhaseError["phase"] = "builtin-catalog";
  try {
    /* ---- 1. 内置 catalog：取工具与当前平台资源 ---- */
    const builtin = input.builtinCatalog ?? loadBuiltinPreinstalledCatalog();
    if (!builtin)
      throw new PreinstalledToolInstallPhaseError(
        "builtin-catalog",
        "内置 catalog 不可用：安装面未随包装配成功",
      );
    const builtinTool = builtin.find((candidate) => candidate.toolId === input.toolId);
    const resource = builtinTool
      ? matchBuiltinResource(builtinTool, platformName, archName)
      : null;
    if (!builtinTool || !resource)
      throw new PreinstalledToolInstallPhaseError(
        "builtin-catalog",
        `内置 catalog 里没有适配当前平台 (${platformName}-${archName}) 的工具：${input.toolId}`,
      );
    if (resource.download.format !== "tar.gz")
      throw new PreinstalledToolInstallPhaseError(
        "builtin-catalog",
        `资源 ${resource.resourceId} 的归档格式不支持: ${String(resource.download.format)}`,
      );
    const toolDir = join(toolsDir, input.toolId);
    const installDir = join(toolDir, resource.resourceId);
    const checkTempUrl = (contextDir: string) =>
      pathToFileURL(join(contextDir, `check-temp-${randomUUID()}`)).href;

    /* ---- 2. 本地清单 fail-safe：损坏（存在但装配失败）→ 拒绝安装 ---- */
    phase = "local-catalog";
    signal.throwIfAborted();
    const existingCatalog = await loadPreinstalledToolsCatalogFile(input);
    const previousRecord = existingCatalog?.tools.find(
      (candidate) => candidate.toolId === input.toolId,
    );
    if (!existingCatalog) {
      const catalogFile = join(rootDir, CATALOG_FILE_NAME);
      const corrupt = await stat(catalogFile)
        .then(() => true)
        .catch(() => false);
      if (corrupt)
        throw new PreinstalledToolInstallPhaseError(
          "local-catalog",
          "本地清单不可用：工具归属未知，安装已拒绝（未改动任何入口或目录）",
        );
    }

    /* ---- 3. 归档：已发布归档字节一致则复用，否则走 CDN 下载事务 ---- */
    phase = "download";
    signal.throwIfAborted();
    await mkdir(toolsDir, { recursive: true });
    await checkPreinstalledToolDownloadSpace(toolsDir, resource.download, resource.installedSizeBytes);
    const publishedArchive = join(toolDir, `${resource.version}.tar.gz`);
    let archivePath: string;
    if (await publishedArchiveMatches(publishedArchive, resource.download)) {
      archivePath = publishedArchive;
      log.info?.(
        `[preinstalled-tools] reusing published archive for ${input.toolId} ${resource.version}`,
      );
    } else {
      archivePath = (
        await downloadPreinstalledToolArchive({
          toolId: input.toolId,
          version: resource.version,
          archive: resource.download,
          cdnBaseUrls: resolvePreinstalledToolsCdnBaseUrls(env),
          toolsDir,
          signal,
          log,
          progress: (bytes) =>
            progress("downloading", { bytes, totalBytes: resource.download.sizeBytes }),
          // 相位事件也带总量（下载首帧 bytes=0 之前就有相位，UI 才能显示分母）。
          phase: (value) =>
            progress(
              value,
              value === "downloading" ? { totalBytes: resource.download.sizeBytes } : undefined,
            ),
        })
      ).archivePath;
    }

    /* ---- 4. 解包到 staging（同一卷内，发布只是 rename）---- */
    phase = "unpack";
    signal.throwIfAborted();
    progress("unpacking");
    const stagingDir = join(toolDir, `.staging-${randomUUID()}`);
    let unpackDir: string | null = null;
    try {
      unpackDir = await unpackPreinstalledArchive(archivePath, stagingDir);

      /* ---- 5. 占位改写（text 模式，改写目标是最终安装目录）---- */
      phase = "rewrite";
      for (const rewrite of resource.rewrite) {
        const target = join(unpackDir, ...rewrite.path.split("/"));
        if (rewrite.mode !== "text")
          throw new PreinstalledToolInstallPhaseError(
            "rewrite",
            `本批未实现的 rewrite 模式: ${rewrite.mode} (${rewrite.path})`,
          );
        const content = await readFile(target, "utf8");
        const installDirForward = installDir.replace(/\\/g, "/");
        const replaced = content.split(rewrite.placeholder).join(installDirForward);
        if (replaced.includes(rewrite.placeholder))
          throw new PreinstalledToolInstallPhaseError(
            "rewrite",
            `改写后占位符仍残留: ${rewrite.path}`,
          );
        await writeFile(target, replaced, "utf8");
      }

      /* ---- 6. requiredFiles 门禁 ---- */
      phase = "required-files";
      const missing: string[] = [];
      for (const relativePath of resource.requiredFiles) {
        const target = join(unpackDir, ...relativePath.split("/"));
        const present = await stat(target)
          .then((value) => value.isFile() || value.isDirectory())
          .catch(() => false);
        if (!present) missing.push(relativePath);
      }
      if (missing.length)
        throw new PreinstalledToolInstallPhaseError(
          "required-files",
          `解包后必备文件缺失: ${missing.join(", ")}`,
        );

      /* ---- 7. 发布目录（旧目录先移走；验收失败会回滚还原）---- */
      phase = "publish";
      signal.throwIfAborted();
      const displaced = await publishStagedInstallDir(unpackDir, toolDir, installDir);
      unpackDir = null; // 已 rename 走；失败路径不再重复清 staging
      progress("publishing");

      /* ---- 8. runtimeChecks 真跑验收（对照最终安装目录；失败回滚目录）---- */
      phase = "runtime-check";
      signal.throwIfAborted();
      progress("checking");
      const results: PreinstalledToolRuntimeCheckResult[] = [];
      try {
        for (const check of resource.runtimeChecks) {
          const runtimeEntry = resource.entries.find((candidate) => candidate.name === check.entry);
          if (!runtimeEntry)
            throw new PreinstalledToolInstallPhaseError(
              "runtime-check",
              `运行检查引用了不存在的入口: ${check.entry}`,
            );
          results.push(
            await runInstallRuntimeCheck({
              installDir,
              entry: runtimeEntry,
              check,
              checkTempUrl: checkTempUrl(toolDir),
              env,
            }),
          );
        }
      } catch (error) {
        // 结构性失败（检查声明损坏）同样按验收失败回滚。
        await rollbackPublishedInstallDir(installDir, displaced);
        throw error instanceof PreinstalledToolInstallPhaseError
          ? error
          : new PreinstalledToolInstallPhaseError("runtime-check", String(error), undefined, {
              cause: error,
            });
      }
      const failed = results.filter((result) => !result.ok);
      if (failed.length) {
        await rollbackPublishedInstallDir(installDir, displaced);
        const detail = failed
          .map(
            (result) =>
              `entry=${result.entry} args=${JSON.stringify(result.args)} exit=${result.exitCode} timedOut=${result.timedOut}\n输出片段: ${result.output.slice(0, 2000)}`,
          )
          .join("\n---\n");
        throw new PreinstalledToolInstallPhaseError(
          "runtime-check",
          `安装验收未通过 (${failed.length}/${results.length}):\n${detail}`,
        );
      }

      /* ---- 9. 写入口（shim / sh 双形态；升级 retire 语义；撤下不再登记的旧入口）---- */
      phase = "entries";
      signal.throwIfAborted();
      progress("registering");
      const resolvedShim =
        input.shimSource && input.shimSource !== ""
          ? (await stat(input.shimSource)
              .then((value) => (value.isFile() ? input.shimSource! : null))
              .catch(() => null))
          : null;
      const form: "script" | "shim" =
        platformName === "win32" && resolvedShim !== null ? "shim" : "script";
      const shimBytes = form === "shim" ? await readFile(resolvedShim!) : null;
      const entryContext = { installDir };
      const writtenEntries: Array<
        PreinstalledToolCatalogEntry & { target: string }
      > = [];
      for (const entry of resource.entries) {
        const target = join(installDir, ...entry.target.split("/"));
        const args = entry.args.map((value) => expandInstallPlaceholders(value, entryContext));
        await pruneAlternateEntryForms(binDir, entry.name, form);
        if (form === "shim") {
          // 上游规格的写入顺序：先 .shim 配置，后 .exe —— .exe 出现时入口才可见。
          await writeAtomically(
            binDir,
            `${entry.name}.shim`,
            buildShimConfig(target, args, entry.env, entryContext),
          );
          await placeShimExecutable(binDir, entry.name, shimBytes as Buffer);
        } else {
          await writeAtomically(binDir, entry.name, buildEntryScript(target, args, entry.env, entryContext));
          if (platformName !== "win32")
            await chmodFile(join(binDir, entry.name));
        }
        writtenEntries.push({ ...entry, target, args });
      }
      const staleNames = (previousRecord?.entries ?? [])
        .map((entry) => entry.name)
        .filter((name) => !resource.entries.some((candidate) => candidate.name === name));
      for (const name of staleNames)
        for (const file of preinstalledToolEntryRemovalFiles(name, platformName))
          await removePreinstalledEntryFile(binDir, file);
      await cleanRetiredPreinstalledEntries(binDir);

      /* ---- 10. 读改写登记本地清单（原子写 + sidecar）---- */
      phase = "catalog-write";
      const tools = (existingCatalog?.tools ?? []).filter(
        (candidate) => candidate.toolId !== input.toolId,
      );
      tools.push({
        toolId: input.toolId,
        displayName: resource.displayName || builtinTool.displayName,
        version: resource.version,
        installDir,
        entries: writtenEntries.map((entry) => ({
          name: entry.name,
          target: entry.target,
          args: entry.args,
          env: entry.env,
          form,
        })),
        download: resource.download,
      });
      await writeCatalogWithIntegrity(
        rootDir,
        `${JSON.stringify(
          { schemaVersion: preinstalledToolsCatalogSchemaVersion, tools },
          null,
          2,
        )}\n`,
        console,
      );

      /* ---- 11. 尽力清理被替代产物（旧版本目录 / 旧归档 / staging 残留 / 被替换目录）---- */
      for (const dirent of await readdir(toolDir, { withFileTypes: true }).catch(() => [])) {
        if (dirent.name === resource.resourceId) continue;
        if (dirent.name === `${resource.version}.tar.gz`) continue;
        await rm(join(toolDir, dirent.name), { recursive: true, force: true }).catch(() => undefined);
      }

      log.info?.(
        `[preinstalled-tools] installed ${input.toolId} ${resource.version} (${form} entries) → ${installDir}`,
      );
      return {
        toolId: input.toolId,
        version: resource.version,
        resourceId: resource.resourceId,
        installDir,
        entryNames: writtenEntries.map((entry) => entry.name),
        entryForm: form,
        runtimeChecks: results,
      };
    } finally {
      // staging 无论成败都清掉：成功路径 staging 已 rename 走（目录可能不存在），
      // 失败路径兜底删除半截解包。
      if (unpackDir !== null)
        await rm(unpackDir, { recursive: true, force: true }).catch(() => undefined);
      await rm(stagingDir, { recursive: true, force: true }).catch(() => undefined);
    }
  } catch (error) {
    if (signal.aborted) throw error;
    if (error instanceof PreinstalledToolInstallPhaseError) throw error;
    if (error instanceof PreinstalledToolDownloadFailure)
      throw new PreinstalledToolInstallPhaseError("download", error.message, error.kind, {
        cause: error,
      });
    throw new PreinstalledToolInstallPhaseError(phase, error instanceof Error ? error.message : String(error), undefined, { cause: error });
  }
}

/** 验收失败回滚：新目录删除，被替换的旧目录还原（没有旧目录就只删新目录）。 */
async function rollbackPublishedInstallDir(
  installDir: string,
  displaced: string | null,
): Promise<void> {
  await rm(installDir, { recursive: true, force: true }).catch(() => undefined);
  if (displaced) await rename(displaced, installDir).catch(() => undefined);
}

/** POSIX 上的 sh 脚本入口补执行位（PATH 查找与 execFile 的硬要求）。 */
async function chmodFile(path: string): Promise<void> {
  await chmod(path, 0o755);
}
