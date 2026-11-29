/**
 * 预装工具 CDN 下载事务（照上游 packages/desktop/src/preinstalled-tools/download.ts
 * 语义移植，落层按 NIBI 结构与既有 Main 数据源 desktopPreinstalledTools.ts 同进程）。
 *
 * 上游语义逐字保留的部分：
 * - 多候选基址按顺序尝试：每个基址拼出归档 URL，前一个失败（网络/中断/校验）才换下一个；
 *   全部候选耗尽时抛「最深」的错误（network < interrupted < checksum 的深度排名）。
 * - 流式下载：边下边算 sha256、边做超长守卫（超过清单声明大小按完整性错误，
 *   流读阶段也保留该分类，不等到收尾校验）。
 * - 失败分类：ENOSPC → disk-space（文件写入/解压都可能耗尽磁盘，外层阶段不得覆盖）；
 *   响应不可用/连接失败 → network；流中断 → interrupted；大小或哈希不匹配 → checksum。
 * - 失败即清理临时文件；**不回收任何入口、不改清单**（入口是记录的派生文件，下载事务
 *   与入口维护完全解耦）。
 * - abort 信号即时生效：throwIfAborted 贯穿候选循环与管道。
 *
 * 与上游的差异（NIBI 现状，均如实注明）：
 * - 上游经 HostApiNetworkTransport 取网络设置；NIBI Main 直接用全局 fetch（Electron
 *   Main 自带 Node fetch），不做代理适配（真桶接入时如需代理再补）。
 * - 上游把归档写进 staging 目录的 "wx" 独占文件，由安装事务消费；NIBI 本批只落下载
 *   事务（安装/解压事务未立项），归档校验通过后经「临时文件 + 原子 rename」发布到
 *   `<toolsDir>/<toolId>/<version>.tar.gz`，同一版本重复下载覆盖旧归档。
 * - 上游没有 HTTP Range 断点续传（重试是候选级整段重来）；NIBI 照上游逐字，不引入
 *   Range 语义。
 */
import { createHash, randomUUID } from "node:crypto";
import { createWriteStream } from "node:fs";
import { mkdir, rename, rm, statfs } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Readable, Transform } from "node:stream";
import { pipeline } from "node:stream/promises";
import {
  NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL_ENV,
  resolvePreinstalledToolsPaths,
  type PreinstalledToolsCatalogFile,
  type PreinstalledToolsRelease,
  type PreinstalledToolArchive,
} from "@nibi/shared/preinstalled-tools";
import {
  loadPreinstalledToolsCatalogFile,
  PreinstalledToolsCatalogUnavailableError,
} from "./desktopPreinstalledTools.js";

export type PreinstalledToolDownloadError =
  | "network"
  | "interrupted"
  | "disk-space"
  | "checksum"
  | "catalog"
  | "unsupported";

export class PreinstalledToolDownloadFailure extends Error {
  constructor(
    readonly kind: PreinstalledToolDownloadError,
    message: string,
    options?: ErrorOptions,
  ) {
    super(message, options);
    this.name = "PreinstalledToolDownloadFailure";
  }
}

/** 文件写入、解压或发布都可能耗尽磁盘，不能让外层阶段覆盖 ENOSPC。 */
export function classifyPreinstalledToolDownloadFailure(
  error: unknown,
  fallback: PreinstalledToolDownloadError,
): PreinstalledToolDownloadError {
  const pending = [error];
  const seen = new Set<unknown>();
  let kind = fallback;
  while (pending.length) {
    const current = pending.pop();
    if (typeof current !== "object" || current === null || seen.has(current)) continue;
    seen.add(current);
    if ("code" in current && current.code === "ENOSPC") return "disk-space";
    if (current instanceof PreinstalledToolDownloadFailure) kind = current.kind;
    if ("cause" in current) pending.push(current.cause);
    if (current instanceof AggregateError) pending.push(...current.errors);
  }
  return kind;
}

/** 磁盘空间预检（上游 checkPreinstalledToolSpace 同语义：归档与展开空间同时容纳）。 */
export async function checkPreinstalledToolDownloadSpace(
  directory: string,
  archive: Pick<PreinstalledToolArchive, "sizeBytes">,
  installedSizeBytes?: number,
): Promise<void> {
  const space = await statfs(directory, { bigint: true });
  const needed =
    BigInt(archive.sizeBytes) +
    BigInt(Number.isFinite(installedSizeBytes) ? installedSizeBytes! : 0);
  if (space.bavail * space.bsize < needed)
    throw new PreinstalledToolDownloadFailure("disk-space", "可用空间不足以同时容纳归档与展开文件");
}

/** 下载深度排名（上游 downloadErrorDepth 逐字）：全部候选失败时抛「最深」的错误。 */
const downloadErrorDepth = { network: 1, interrupted: 2, checksum: 3 } as const;

/**
 * 基址拼归档 URL（上游 joinDownloadUrl 逐字）：基址去掉尾部斜杠，路径逐段编码，
 * 版本号可能带 +，按段编码避免 CDN 把它当成另一个对象 key。
 */
export function joinPreinstalledDownloadUrl(baseUrl: string, path: string): string {
  return `${baseUrl.replace(/\/+$/, "")}/${path.split("/").map(encodeURIComponent).join("/")}`;
}

/**
 * 预装工具 CDN 下载基址默认值（NIBI 分发域名，与远端资源发布共用 `dl.nibistudio.cn`；
 * 归档对象 key 为 catalog download.path，即 `preinstalled-tools/<toolId>/<resourceId>.tar.gz`）。
 * env override 照上游 override 语义：设置了 `NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL` 就**整体
 * 替换**默认值（内网镜像/调试桶用）；基址不合法（解析不出 http/https URL）视为未配置，
 * 不回退默认（显式错配不得被静默吞掉）。
 */
export const NIBI_PREINSTALLED_TOOLS_DEFAULT_CDN_BASE_URL = "https://dl.nibistudio.cn";

/**
 * CDN 基址解析（Main 进程 env）：
 * 变量未设置/为空 → 默认分发域名（`NIBI_PREINSTALLED_TOOLS_DEFAULT_CDN_BASE_URL`）；
 * 变量设置了合法候选 → 整体替换默认值（逗号分隔多候选，按书写顺序去重保留）；
 * 变量设置但全部非法 → 返回 []（视为未配置，管理面隐藏下载/安装按钮，不回退默认）。
 */
export function resolvePreinstalledToolsCdnBaseUrls(
  env: NodeJS.ProcessEnv = process.env,
): string[] {
  const raw = env[NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL_ENV];
  if (!raw?.trim()) return [NIBI_PREINSTALLED_TOOLS_DEFAULT_CDN_BASE_URL];
  const candidates = raw
    .split(",")
    .map((value) => value.trim())
    .filter((value) => /^https?:\/\//.test(value));
  if (candidates.length === 0) return [];
  return [...new Set(candidates)];
}

export interface PreinstalledToolDownloadOutcome {
  toolId: string;
  version: string;
  archivePath: string;
  sizeBytes: number;
  sha256: string;
}

/**
 * 下载单个工具的归档（上游 downloadPreinstalledTool 语义）。
 * 归档发布到 `<toolsDir>/<toolId>/<version>.tar.gz`；失败时不落任何终态文件、
 * 不回收任何入口、不改清单。
 */
export async function downloadPreinstalledToolArchive(options: {
  toolId: string;
  version: string;
  archive: PreinstalledToolArchive;
  cdnBaseUrls: readonly string[];
  toolsDir: string;
  signal: AbortSignal;
  log?: { warn(message: string, details?: unknown): void };
  progress?: (bytes: number) => void;
  phase?: (value: "downloading" | "verifying" | "publishing") => void;
}): Promise<PreinstalledToolDownloadOutcome> {
  const { archive, signal } = options;
  if (options.cdnBaseUrls.length === 0)
    throw new PreinstalledToolDownloadFailure(
      "network",
      "CDN 下载基址未配置（NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL）",
    );
  const urls = options.cdnBaseUrls.map((baseUrl) =>
    joinPreinstalledDownloadUrl(baseUrl, archive.path),
  );
  const versionDir = join(options.toolsDir, options.toolId);
  // 发布走临时文件 + 原子 rename：校验发生在临时字节上，发布只动一次文件名。
  const temporary = join(
    tmpdir(),
    `nibi-preinstalled-${options.toolId}-${randomUUID()}.archive.tmp`,
  );
  let deepest: PreinstalledToolDownloadFailure | undefined;
  try {
    for (const [candidate, url] of urls.entries()) {
      signal.throwIfAborted();
      options.phase?.("downloading");
      options.progress?.(0);
      let errorKind: PreinstalledToolDownloadError = "network";
      try {
        const response = await fetch(url, { signal, headers: { "accept-encoding": "identity" } });
        if (!response.ok || !response.body) {
          await response.body?.cancel();
          throw new PreinstalledToolDownloadFailure(
            "network",
            `下载响应不可用: ${response.status}`,
          );
        }
        const hash = createHash("sha256");
        let downloaded = 0;
        errorKind = "interrupted";
        const guard = new Transform({
          transform(chunk: Buffer, _encoding, callback) {
            downloaded += chunk.length;
            if (downloaded > archive.sizeBytes) {
              // 超长内容是完整性错误，不是网络中断；流读取阶段也必须保留此分类。
              callback(new PreinstalledToolDownloadFailure("checksum", "下载大小超过清单"));
              return;
            }
            hash.update(chunk);
            options.progress?.(downloaded);
            callback(null, chunk);
          },
        });
        await pipeline(
          Readable.fromWeb(response.body as Parameters<typeof Readable.fromWeb>[0]),
          guard,
          createWriteStream(temporary, { flags: "wx" }),
          { signal },
        );
        errorKind = "checksum";
        options.phase?.("verifying");
        if (downloaded !== archive.sizeBytes || hash.digest("hex") !== archive.sha256)
          throw new PreinstalledToolDownloadFailure("checksum", "资源大小或 SHA-256 不匹配");
        options.phase?.("publishing");
        await mkdir(versionDir, { recursive: true });
        const published = join(versionDir, `${options.version}.tar.gz`);
        // Windows 上 rename 覆盖已存在的目标会失败；先清旧归档再原子改名。
        await rm(published, { force: true });
        await rename(temporary, published);
        return {
          toolId: options.toolId,
          version: options.version,
          archivePath: published,
          sizeBytes: archive.sizeBytes,
          sha256: archive.sha256,
        };
      } catch (error) {
        if (signal.aborted) throw error;
        const kind = classifyPreinstalledToolDownloadFailure(error, errorKind);
        if (kind === "disk-space")
          throw new PreinstalledToolDownloadFailure(kind, "下载写入空间不足", { cause: error });
        const failure = new PreinstalledToolDownloadFailure(
          kind,
          error instanceof Error ? error.message : String(error),
          { cause: error },
        );
        options.log?.warn?.(
          `下载候选失败 (candidate=${candidate + 1}/${urls.length} kind=${kind}): ${failure.message}`,
        );
        await rm(temporary, { force: true });
        const rank = (value: PreinstalledToolDownloadError) =>
          downloadErrorDepth[value as keyof typeof downloadErrorDepth] ?? 0;
        if (!deepest || rank(kind) > rank(deepest.kind)) deepest = failure;
      }
    }
    throw deepest ?? new PreinstalledToolDownloadFailure("network", "没有可用的下载候选");
  } finally {
    // 临时文件在任何出口都清理：成功路径已 rename 走，失败路径兜底删除。
    await rm(temporary, { force: true }).catch(() => undefined);
  }
}

/**
 * 「下载/更新」命令的编排层（IPC 直答）：
 * - 清单不可用 → PreinstalledToolsCatalogUnavailableError（fail-safe，工具归属未知）；
 * - 工具不在清单 / 清单未声明归档 → 明确报错，不做半套下载；
 * - CDN 未配置 → network 失败（UI 在此之前就不出现按钮，这是防御性兜底）。
 */
export async function preparePreinstalledToolDownload(input: {
  dataRoot: string;
  release: PreinstalledToolsRelease;
  toolId: string;
  signal?: AbortSignal;
  env?: NodeJS.ProcessEnv;
  log?: { warn(message: string, details?: unknown): void };
}): Promise<PreinstalledToolDownloadOutcome> {
  const signal = input.signal ?? new AbortController().signal;
  const catalog: PreinstalledToolsCatalogFile | null = await loadPreinstalledToolsCatalogFile({
    dataRoot: input.dataRoot,
    release: input.release,
  });
  if (!catalog) throw new PreinstalledToolsCatalogUnavailableError();
  const tool = catalog.tools.find((candidate) => candidate.toolId === input.toolId);
  if (!tool) throw new Error(`清单里没有这个工具：${input.toolId}`);
  if (!tool.download)
    throw new Error(`工具 ${input.toolId} 没有声明可下载归档（download 元数据缺失）`);
  const { toolsDir } = resolvePreinstalledToolsPaths({
    dataRoot: input.dataRoot,
    release: input.release,
  });
  // 空间预检要求目录存在（statfs 对缺失目录抛 ENOENT）；上游 coordinator 在 initialize
  // 阶段就建好 root/bin/tools 三目录，这里在事务内对齐同一语义。
  await mkdir(toolsDir, { recursive: true });
  await checkPreinstalledToolDownloadSpace(toolsDir, tool.download);
  return downloadPreinstalledToolArchive({
    toolId: tool.toolId,
    version: tool.version,
    archive: tool.download,
    cdnBaseUrls: resolvePreinstalledToolsCdnBaseUrls(input.env ?? process.env),
    toolsDir,
    signal,
    log: input.log,
  });
}
