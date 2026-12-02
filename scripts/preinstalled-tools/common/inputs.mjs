/**
 * 预装工具制作管线 —— 输入缓存层（NIBI 版，移植自上游 scripts/preinstalled-tools
 * README 所述「inputs.mjs：固定 URL、大小、SHA-256 的下载缓存」职责）。
 *
 * 语义：
 * - 输入以 recipe 固定的 URL 为准；下载后记录实际 sizeBytes/sha256 进缓存元数据，
 *   recipe 里给了期望值就逐字节核对，不符即失败（不覆盖缓存、不静默重试别的地址）。
 * - 缓存键 = 期望 sha256（未声明时退化为 sha256(url)）。命中即完全不联网，重复运行
 *   不重下官方制品。
 * - 下载先写同目录临时文件，sha256/大小确认后原子改名发布；失败即清理临时文件。
 * - 重试与回退：fetch（含流中途断开）共 3 次指数退避；全部失败回退 curl（本机系统
 *   代理只有 curl 这类工具默认使用，Node fetch 不读代理 env）。
 * - 不做「跳过验签」模式：期望摘要不一致就是错误。
 */
import { createHash, randomUUID } from "node:crypto";
import { createReadStream, createWriteStream } from "node:fs";
import { mkdir, readFile, rename, rm, stat, writeFile } from "node:fs/promises";
import { basename } from "node:path";
import { pipeline } from "node:stream/promises";
import { Readable, Transform } from "node:stream";
import { execFile } from "node:child_process";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);

async function fileSha256(path) {
  return new Promise((resolve, reject) => {
    const hash = createHash("sha256");
    const stream = createReadStream(path);
    stream.on("data", (chunk) => hash.update(chunk));
    stream.on("error", reject);
    stream.on("end", () => resolve(hash.digest("hex")));
  });
}

function assertHttps(url) {
  const parsed = new URL(url);
  if (parsed.protocol !== "https:") throw new Error(`输入 URL 必须是 https：${url}`);
}

/** fetch 响应体 → 临时文件（带里程碑日志）。流中途断开会抛错，由上层重试逻辑处理。 */
async function streamResponseBody(response, temporary, url, log) {
  let downloaded = 0;
  let nextMilestone = 100 * 1024 * 1024;
  const meter = new Transform({
    transform(chunk, _encoding, callback) {
      downloaded += chunk.length;
      if (downloaded >= nextMilestone) {
        log.info(`  已下载 ${(downloaded / 1024 / 1024).toFixed(0)} MB: ${basename(url)}`);
        nextMilestone += 100 * 1024 * 1024;
      }
      callback(null, chunk);
    },
  });
  await pipeline(
    Readable.fromWeb(response.body),
    meter,
    createWriteStream(temporary, { flags: "wx" }),
  );
  return downloaded;
}

/** 校验下载产物并原子发布进缓存，返回元数据。 */
async function publishToCache({
  temporary,
  cachedPath,
  cachedMetaPath,
  url,
  expectedSha256,
  expectedSizeBytes,
}) {
  const sha256 = await fileSha256(temporary);
  const size = (await stat(temporary)).size;
  if (expectedSha256 && sha256 !== expectedSha256) {
    throw new Error(
      `下载内容 sha256 与 recipe 期望不符: url=${url} actual=${sha256} expected=${expectedSha256}`,
    );
  }
  if (expectedSizeBytes != null && size !== expectedSizeBytes) {
    throw new Error(
      `下载大小与 recipe 期望不符: url=${url} actual=${size} expected=${expectedSizeBytes}`,
    );
  }
  const result = { url, filename: basename(url).split("?")[0], sizeBytes: size, sha256 };
  await writeFile(cachedMetaPath, JSON.stringify(result, null, 2) + "\n");
  await rm(cachedPath, { force: true });
  await rename(temporary, cachedPath);
  return result;
}

/**
 * 取一个固定输入（命中缓存则零网络）。
 * 返回 { path, sizeBytes, sha256, fromCache, url, filename }。
 */
export async function ensureInput(options) {
  const { url, cacheDir, log = () => {}, expectedSizeBytes, expectedSha256 } = options;
  assertHttps(url);
  await mkdir(cacheDir, { recursive: true });
  const key = expectedSha256 ?? createHash("sha256").update(url).digest("hex");
  const cachedPath = cacheDir + "/" + key;
  const cachedMetaPath = cachedPath + ".json";

  const meta = await readFile(cachedMetaPath, "utf8")
    .then(JSON.parse)
    .catch(() => null);
  if (
    meta &&
    (await stat(cachedPath)
      .then((s) => s.isFile())
      .catch(() => false))
  ) {
    if (expectedSha256 && meta.sha256 !== expectedSha256) {
      // 缓存内容与 recipe 期望不符：不能复用，按缓存损坏处理（下一步会重新下载）。
      log.warn(`缓存摘要与 recipe 期望不符，重新下载: ${url}`);
      await rm(cachedPath, { force: true });
      await rm(cachedMetaPath, { force: true });
    } else if (expectedSizeBytes != null && meta.sizeBytes !== expectedSizeBytes) {
      log.warn(`缓存大小与 recipe 期望不符，重新下载: ${url}`);
      await rm(cachedPath, { force: true });
      await rm(cachedMetaPath, { force: true });
    } else {
      log.info(`输入缓存命中: ${basename(cachedPath)} (${meta.sizeBytes} bytes) ${url}`);
      return { ...meta, path: cachedPath, fromCache: true };
    }
  }

  log.info(`开始下载: ${url}`);
  const temporary = cacheDir + "/.tmp-" + randomUUID();
  try {
    let lastError = null;
    for (let attempt = 1; attempt <= 3; attempt += 1) {
      try {
        const response = await fetch(url, { redirect: "follow" });
        if (!response.ok || !response.body) {
          await response.body?.cancel().catch(() => undefined);
          throw new Error(`HTTP ${response.status}`);
        }
        await streamResponseBody(response, temporary, url, log);
        lastError = null;
        break;
      } catch (error) {
        lastError = error;
        await rm(temporary, { force: true }).catch(() => undefined);
        if (attempt === 3) break;
        const backoffMs = 5000 * attempt;
        log.warn(`下载失败（第 ${attempt} 次，${backoffMs / 1000}s 后重试）: ${error.message}`);
        await new Promise((resolve) => setTimeout(resolve, backoffMs));
      }
    }
    if (lastError) {
      log.warn("fetch 三次失败，回退 curl 下载（走系统代理）…");
      await execFileAsync("curl", ["-sSL", "--fail", "--retry", "3", "-o", temporary, url], {
        windowsHide: true,
      });
    }
    const result = await publishToCache({
      temporary,
      cachedPath,
      cachedMetaPath,
      url,
      expectedSha256,
      expectedSizeBytes,
      log,
    });
    log.info(
      `下载完成: ${result.filename} ${result.sizeBytes} bytes sha256=${result.sha256}${lastError ? " (curl 回退)" : ""}`,
    );
    return { ...result, path: cachedPath, fromCache: false };
  } finally {
    await rm(temporary, { force: true }).catch(() => undefined);
  }
}

/**
 * 缓存命中判定（幂等测试用）：缓存里已存在 key 且元数据一致时，ensureInput 不会再发请求。
 * 这里只检查文件形状，供测试与 `--prefetch` 状态输出复用。
 */
export async function isInputCached(options) {
  const { url, cacheDir, expectedSha256 } = options;
  const key = expectedSha256 ?? createHash("sha256").update(url).digest("hex");
  const cachedPath = cacheDir + "/" + key;
  const meta = await readFile(cachedPath + ".json", "utf8")
    .then(JSON.parse)
    .catch(() => null);
  if (!meta) return { cached: false, key };
  const exists = await stat(cachedPath)
    .then((s) => s.isFile())
    .catch(() => false);
  return { cached: exists && (!expectedSha256 || meta.sha256 === expectedSha256), key, meta };
}
