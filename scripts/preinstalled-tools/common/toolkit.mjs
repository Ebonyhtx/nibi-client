/**
 * 预装工具制作管线 —— tool builder 公共件（NIBI 版）。
 * - recipe 输入获取：ensureInput + 首次下载把实测 sha256/size 写回 recipe（上游语义：
 *   「首次发现旧发布资产没有公开 SHA-256 时，先按固定官方 URL 与大小取得输入并核对
 *   来源/签名，建立摘要后才写入 recipe」；NIBI 自动写回并记日志，来源全是官方 HTTPS）。
 * - zip/tar 解包与树搬运的小工具。
 */
import { cp, mkdir, mkdtemp, readFile, readdir, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { ensureInput } from "./inputs.mjs";
import { runCommand } from "./exec.mjs";

export async function ensureRecipeInput(options) {
  const { recipe, recipePath, inputId, cacheDir, log } = options;
  const input = recipe.inputs.find((candidate) => candidate.id === inputId);
  if (!input) throw new Error(`recipe 里没有输入 ${inputId}`);
  const result = await ensureInput({
    url: input.url,
    expectedSha256: input.sha256,
    expectedSizeBytes: input.sizeBytes,
    cacheDir,
    log,
  });
  if (!input.sha256) {
    // 首次取得官方制品后把实测摘要写回 recipe，之后的重复运行逐字节核对。
    input.sha256 = result.sha256;
    input.sizeBytes = result.sizeBytes;
    await writeFile(recipePath, JSON.stringify(recipe, null, 2) + "\n");
    log.info(`已把首次下载的实测摘要写回 recipe: ${inputId} sha256=${result.sha256} size=${result.sizeBytes}`);
  }
  return result;
}

export function loadRecipe(recipePath) {
  return readFile(recipePath, "utf8").then(JSON.parse);
}

/** 解 zip（Windows 自带 bsdtar 支持 zip；参数顺序与 tar 一致）。 */
export async function extractZip(zipPath, destDir, log = () => {}) {
  await mkdir(destDir, { recursive: true });
  await runCommand("C:/Windows/System32/tar.exe", ["-xf", zipPath, "-C", destDir], { log });
}

/**
 * 解 tar.gz。统一用 Windows 自带 bsdtar：PATH 上的 GNU tar 会把 `C:\...` 当远程主机
 * （"Cannot connect to C: resolve failed"），bsdtar 无此问题且支持 pax 扩展头。
 */
export async function extractTarGz(tarPath, destDir, log = () => {}) {
  await mkdir(destDir, { recursive: true });
  await runCommand("C:/Windows/System32/tar.exe", ["-xf", tarPath, "-C", destDir], { log });
}

/** 清空并新建一个目录（每次制作使用新工作目录）。Windows 上短暂句柄（Defender 扫描等）会 EPERM，重试退避。 */
export async function freshDir(path) {
  let lastError = null;
  for (let attempt = 1; attempt <= 4; attempt += 1) {
    try {
      await rm(path, { recursive: true, force: true, maxRetries: 4, retryDelay: 300 });
      lastError = null;
      break;
    } catch (error) {
      lastError = error;
      await new Promise((resolve) => setTimeout(resolve, 1000 * attempt));
    }
  }
  if (lastError) throw lastError;
  await mkdir(path, { recursive: true });
  return path;
}

/** 复制目录或文件（强制覆盖目标）。 */
export async function copyPath(source, target) {
  await mkdir(dirname(target), { recursive: true });
  await cp(source, target, { recursive: true, force: true });
}

/** 把 zip 里唯一/指定前缀的顶层目录名找出来（qpdf-12.4.2-msvc64 之类）。 */
export async function singleTopLevelDir(dir) {
  const entries = await readdir(dir, { withFileTypes: true });
  const dirs = entries.filter((entry) => entry.isDirectory()).map((entry) => entry.name);
  if (dirs.length !== 1) {
    throw new Error(`解包后顶层目录不唯一 (${dirs.join(", ")}): ${dir}`);
  }
  return join(dir, dirs[0]);
}

/** 下载缓存目录 + 临时工作目录的默认根。 */
export function tempRoot() {
  return tmpdir();
}

export { join, readFile, mkdtemp, stat };
