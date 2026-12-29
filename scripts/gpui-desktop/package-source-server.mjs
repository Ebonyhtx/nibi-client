#!/usr/bin/env node
/**
 * NIBI 纯 Rust Source Server (`nibi-rs serve`) 独立发布打包脚本（W3-02 / W4-05）。
 *
 * 零第三方依赖（仅使用 Node 内置模块与 `./package-helpers.mjs`）：
 * 1. 将 `nibi-rs[.exe]`、`LICENSE` 与 `THIRD-PARTY-NOTICES.txt` 打包为标准 POSIX USTAR `.tar.gz`
 *    (`nibi-rs-server-<os>-<arch>.tar.gz`)，显式写入 POSIX `0755` 可执行权限（二进制）与 `0644`（许可文件）；
 * 2. 生成/合并 `rust-source-server-release.json`（`schemaVersion: 1`, `engine: "nibi-rs"`, `zeroNode: true`）；
 * 3. 支持 `--smoke`：在隔离环境中运行 `<nibi-rs> serve manifest` 并校验 JSON 契约。
 */

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { gunzipSync, gzipSync } from "node:zlib";
import { DEFAULT_REPO_ROOT, resolveProductVersion } from "./package-helpers.mjs";

export const RELEASE_MANIFEST_FILENAME = "rust-source-server-release.json";

const TAR_BLOCK_SIZE = 512;
const FORBIDDEN_BASENAMES = new Set(["node", "node.exe"]);

const compareLex = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

export function normalizeTargetOs(rawOs) {
  const normalized = String(rawOs ?? "")
    .trim()
    .toLowerCase();
  if (normalized === "linux") return "linux";
  if (normalized === "windows" || normalized === "win32") return "windows";
  if (normalized === "macos" || normalized === "darwin") return "macos";
  throw new Error(`Unsupported target OS: ${rawOs} (expected linux|windows|macos)`);
}

export function normalizeTargetArch(rawArch) {
  const normalized = String(rawArch ?? "")
    .trim()
    .toLowerCase();
  if (normalized === "x64" || normalized === "x86_64" || normalized === "amd64") return "x64";
  if (normalized === "arm64" || normalized === "aarch64") return "arm64";
  throw new Error(`Unsupported target arch: ${rawArch} (expected x64|arm64)`);
}

export function resolveSourceServerArchiveName({ os, arch }) {
  const targetOs = normalizeTargetOs(os);
  const targetArch = normalizeTargetArch(arch);
  return `nibi-rs-server-${targetOs}-${targetArch}.tar.gz`;
}

function writeAsciiField(buf, offset, length, value) {
  const bytes = Buffer.from(value, "utf8");
  if (bytes.length > length) {
    throw new Error(`USTAR field exceeds ${length} bytes: ${value}`);
  }
  bytes.copy(buf, offset);
}

function writeOctalField(buf, offset, length, value) {
  const maxDigits = length - 1;
  const octal = Math.max(0, Math.floor(value)).toString(8);
  if (octal.length > maxDigits) {
    throw new Error(`USTAR octal value overflows ${maxDigits} digits: ${value}`);
  }
  const padded = `${octal.padStart(maxDigits, "0")}\0`;
  Buffer.from(padded, "ascii").copy(buf, offset);
}

function createUstarHeader({ name, mode, size, mtime, typeflag }) {
  if (Buffer.byteLength(name, "utf8") > 100) {
    throw new Error(`USTAR entry name exceeds 100 bytes: ${name}`);
  }
  const header = Buffer.alloc(TAR_BLOCK_SIZE, 0);
  writeAsciiField(header, 0, 100, name);
  writeOctalField(header, 100, 8, mode & 0o7777);
  writeOctalField(header, 108, 8, 0);
  writeOctalField(header, 116, 8, 0);
  writeOctalField(header, 124, 12, size);
  writeOctalField(header, 136, 12, mtime);
  // Checksum field is filled with 8 ASCII spaces during calculation.
  header.fill(0x20, 148, 156);
  header[156] = typeflag.charCodeAt(0);
  writeAsciiField(header, 257, 6, "ustar\0");
  writeAsciiField(header, 263, 2, "00");
  writeAsciiField(header, 265, 32, "root");
  writeAsciiField(header, 297, 32, "root");
  writeOctalField(header, 329, 8, 0);
  writeOctalField(header, 337, 8, 0);

  let checksum = 0;
  for (let i = 0; i < TAR_BLOCK_SIZE; i += 1) {
    checksum += header[i];
  }
  const checksumField = `${checksum.toString(8).padStart(6, "0")}\0 `;
  Buffer.from(checksumField, "ascii").copy(header, 148);
  return header;
}

/**
 * 构建确定性 POSIX USTAR `.tar` 缓冲区，精确控制文件权限位（例如二进制 `0755`）。
 */
export function buildUstarTarBuffer(entries) {
  const chunks = [];
  for (const entry of entries) {
    const typeflag = entry.typeflag ?? "0";
    const isDir = typeflag === "5";
    const data = isDir
      ? Buffer.alloc(0)
      : Buffer.isBuffer(entry.data)
        ? entry.data
        : Buffer.from(entry.data ?? "");
    const header = createUstarHeader({
      name: entry.name,
      mode: entry.mode ?? (isDir ? 0o755 : 0o644),
      size: data.length,
      mtime: entry.mtime ?? 0,
      typeflag,
    });
    chunks.push(header);
    if (data.length > 0) {
      chunks.push(data);
      const remainder = data.length % TAR_BLOCK_SIZE;
      if (remainder !== 0) {
        chunks.push(Buffer.alloc(TAR_BLOCK_SIZE - remainder, 0));
      }
    }
  }
  chunks.push(Buffer.alloc(TAR_BLOCK_SIZE * 2, 0));
  return Buffer.concat(chunks);
}

function readCString(buf, start, end) {
  const slice = buf.subarray(start, end);
  const nul = slice.indexOf(0);
  return (nul === -1 ? slice : slice.subarray(0, nul)).toString("utf8");
}

function readOctal(buf, start, end) {
  const raw = readCString(buf, start, end).trim();
  if (!raw) return 0;
  return Number.parseInt(raw, 8);
}

/** 解析 USTAR `.tar` 缓冲区，供打包自检与单元测试验证文件名与 POSIX 权限位。 */
export function parseUstarTarEntries(tarBuffer) {
  const entries = [];
  let offset = 0;
  while (offset + TAR_BLOCK_SIZE <= tarBuffer.length) {
    const header = tarBuffer.subarray(offset, offset + TAR_BLOCK_SIZE);
    if (header.every((byte) => byte === 0)) break;
    const prefix = readCString(header, 345, 500);
    const baseName = readCString(header, 0, 100);
    const name = prefix ? `${prefix}/${baseName}` : baseName;
    const mode = readOctal(header, 100, 108);
    const size = readOctal(header, 124, 136);
    const typeflag = String.fromCharCode(header[156] || 0x30);
    offset += TAR_BLOCK_SIZE;
    const data = tarBuffer.subarray(offset, offset + size);
    const padded = Math.ceil(size / TAR_BLOCK_SIZE) * TAR_BLOCK_SIZE;
    offset += padded;
    entries.push({ name, mode, size, typeflag, data });
  }
  return entries;
}

/** 校验 `nibi-rs serve manifest` 输出的 JSON 契约。 */
export function validateSourceServerManifest(manifest) {
  if (!manifest || typeof manifest !== "object" || Array.isArray(manifest)) {
    throw new Error("nibi-rs serve manifest must output a JSON object");
  }
  if (manifest.schemaVersion !== 1) {
    throw new Error(
      `nibi-rs serve manifest schemaVersion mismatch: expected 1, got ${manifest.schemaVersion}`,
    );
  }
  if (manifest.engine !== "nibi-rs") {
    throw new Error(
      `nibi-rs serve manifest engine mismatch: expected "nibi-rs", got ${JSON.stringify(manifest.engine)}`,
    );
  }
  if (manifest.nodeRequired !== false) {
    throw new Error(
      `nibi-rs serve manifest must declare nodeRequired=false, got ${JSON.stringify(manifest.nodeRequired)}`,
    );
  }
  if (typeof manifest.productVersion !== "string" || !manifest.productVersion.trim()) {
    throw new Error("nibi-rs serve manifest missing non-empty productVersion");
  }
  if (
    !Array.isArray(manifest.wsProfiles) ||
    !manifest.wsProfiles.includes("web-remote-replayable")
  ) {
    throw new Error(
      'nibi-rs serve manifest wsProfiles must include "web-remote-replayable"',
    );
  }
  return manifest;
}

/** 在隔离临时目录中执行 `<nibi-rs> serve manifest` 冒烟校验。 */
export function smokeSourceServerBinary(
  kernelPath,
  { spawnFn = spawnSync, timeoutMs = 30_000 } = {},
) {
  if (!existsSync(kernelPath)) {
    throw new Error(`Kernel binary not found for smoke test: ${kernelPath}`);
  }
  const isolatedHome = mkdtempSync(join(tmpdir(), "nibi-source-server-smoke-"));
  const workspace = join(isolatedHome, "workspace");
  mkdirSync(workspace, { recursive: true });
  try {
    const res = spawnFn(kernelPath, ["serve", "manifest"], {
      cwd: workspace,
      encoding: "utf8",
      timeout: timeoutMs,
      env: {
        ...process.env,
        HOME: isolatedHome,
        USERPROFILE: isolatedHome,
        NIBI_DATA_BASE_DIR: isolatedHome,
        NIBI_STORAGE_DIR: join(isolatedHome, ".nibi"),
        NIBI_SETTINGS_DIR: join(isolatedHome, ".nibi", "v2"),
      },
    });
    if (res.error) {
      throw new Error(`Failed to execute ${kernelPath} serve manifest: ${res.error.message}`);
    }
    if (res.status !== 0) {
      throw new Error(
        `nibi-rs serve manifest exited with code ${res.status}: ${(res.stderr || res.stdout || "").trim()}`,
      );
    }
    const raw = (res.stdout ?? "").trim();
    if (!raw) {
      throw new Error("nibi-rs serve manifest produced empty stdout");
    }
    let parsed;
    try {
      parsed = JSON.parse(raw);
    } catch (error) {
      throw new Error(
        `nibi-rs serve manifest output is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
      );
    }
    return validateSourceServerManifest(parsed);
  } finally {
    try {
      rmSync(isolatedHome, { recursive: true, force: true });
    } catch {
      // Ignore transient file lock on cleanup.
    }
  }
}

function readExistingArchivesForVersion(manifestPath, version) {
  if (!existsSync(manifestPath)) return [];
  try {
    const existing = JSON.parse(readFileSync(manifestPath, "utf8"));
    if (
      existing?.schemaVersion === 1 &&
      existing?.engine === "nibi-rs" &&
      existing?.version === version &&
      Array.isArray(existing.archives)
    ) {
      return existing.archives.filter(
        (item) =>
          item &&
          typeof item.target === "string" &&
          typeof item.fileName === "string" &&
          typeof item.sizeBytes === "number" &&
          typeof item.sha256 === "string",
      );
    }
  } catch {
    // Replace corrupt or foreign manifest cleanly.
  }
  return [];
}

/**
 * 打包独立纯 Rust Source Server 归档与 `rust-source-server-release.json`。
 */
export function packageSourceServer({
  repoRoot = DEFAULT_REPO_ROOT,
  os,
  arch,
  kernelPath,
  outputDir,
  version,
  licensePath,
  noticesPath,
  smoke = false,
  spawnFn = spawnSync,
}) {
  const targetOs = normalizeTargetOs(os);
  const targetArch = normalizeTargetArch(arch);
  const target = `${targetOs}-${targetArch}`;
  const exeExt = targetOs === "windows" ? ".exe" : "";
  const effectiveVersion = version ?? resolveProductVersion(repoRoot, {});

  if (!kernelPath || !existsSync(kernelPath)) {
    throw new Error(`Rust kernel binary not found: ${kernelPath}`);
  }
  const effectiveLicense =
    licensePath ??
    (existsSync(join(repoRoot, "kernel", "LICENSE"))
      ? join(repoRoot, "kernel", "LICENSE")
      : join(repoRoot, "LICENSE"));
  const effectiveNotices =
    noticesPath ?? join(repoRoot, "kernel", "vendor", "THIRD-PARTY-NOTICES.txt");

  if (!existsSync(effectiveLicense) || statSync(effectiveLicense).size === 0) {
    throw new Error(`Missing or empty LICENSE: ${effectiveLicense}`);
  }
  if (!existsSync(effectiveNotices) || statSync(effectiveNotices).size === 0) {
    throw new Error(`Missing or empty THIRD-PARTY-NOTICES.txt: ${effectiveNotices}`);
  }

  let smokeManifest = null;
  if (smoke) {
    smokeManifest = smokeSourceServerBinary(kernelPath, { spawnFn });
  }

  const kernelBytes = readFileSync(kernelPath);
  const licenseBytes = readFileSync(effectiveLicense);
  const noticesBytes = readFileSync(effectiveNotices);
  if (kernelBytes.length === 0) {
    throw new Error(`Rust kernel binary is empty: ${kernelPath}`);
  }

  const mtimeSec = Math.floor(statSync(kernelPath).mtimeMs / 1000);
  const rootDir = `nibi-rs-server-${target}`;
  const binaryEntryName = `${rootDir}/nibi-rs${exeExt}`;
  const licenseEntryName = `${rootDir}/LICENSE`;
  const noticesEntryName = `${rootDir}/THIRD-PARTY-NOTICES.txt`;

  const tarBuffer = buildUstarTarBuffer([
    { name: `${rootDir}/`, mode: 0o755, typeflag: "5", mtime: mtimeSec },
    { name: binaryEntryName, mode: 0o755, typeflag: "0", data: kernelBytes, mtime: mtimeSec },
    { name: licenseEntryName, mode: 0o644, typeflag: "0", data: licenseBytes, mtime: mtimeSec },
    { name: noticesEntryName, mode: 0o644, typeflag: "0", data: noticesBytes, mtime: mtimeSec },
  ]);
  const gzBuffer = gzipSync(tarBuffer, { level: 9 });

  mkdirSync(outputDir, { recursive: true });
  const fileName = resolveSourceServerArchiveName({ os: targetOs, arch: targetArch });
  const archivePath = join(outputDir, fileName);
  writeFileSync(archivePath, gzBuffer);

  // Fail-closed self-check of the written archive.
  const verifiedEntries = parseUstarTarEntries(gunzipSync(readFileSync(archivePath)));
  for (const entry of verifiedEntries) {
    const base = entry.name.replace(/\/+$/u, "").split("/").pop()?.toLowerCase() ?? "";
    if (FORBIDDEN_BASENAMES.has(base) || base.endsWith(".cjs")) {
      throw new Error(`Source server archive contains forbidden Node/CJS entry: ${entry.name}`);
    }
  }
  const binaryEntry = verifiedEntries.find((entry) => entry.name === binaryEntryName);
  if (!binaryEntry || binaryEntry.size !== kernelBytes.length) {
    throw new Error(`Archive verification failed for binary entry: ${binaryEntryName}`);
  }
  if ((binaryEntry.mode & 0o777) !== 0o755) {
    throw new Error(
      `Archive binary entry must have mode 0755, got 0${(binaryEntry.mode & 0o777).toString(8)}`,
    );
  }
  const licenseEntry = verifiedEntries.find((entry) => entry.name === licenseEntryName);
  const noticesEntry = verifiedEntries.find((entry) => entry.name === noticesEntryName);
  if (!licenseEntry || licenseEntry.size === 0 || !noticesEntry || noticesEntry.size === 0) {
    throw new Error("Archive verification failed: LICENSE or THIRD-PARTY-NOTICES.txt missing");
  }

  const sha256 = createHash("sha256").update(gzBuffer).digest("hex");
  const archiveEntry = {
    target,
    fileName,
    sizeBytes: gzBuffer.length,
    sha256,
  };

  const manifestPath = join(outputDir, RELEASE_MANIFEST_FILENAME);
  const byTarget = new Map(
    readExistingArchivesForVersion(manifestPath, effectiveVersion).map((item) => [
      item.target,
      item,
    ]),
  );
  byTarget.set(target, archiveEntry);
  const archives = [...byTarget.values()].sort((a, b) => compareLex(a.target, b.target));

  const releaseManifest = {
    schemaVersion: 1,
    engine: "nibi-rs",
    zeroNode: true,
    version: effectiveVersion,
    archives,
  };
  writeFileSync(manifestPath, `${JSON.stringify(releaseManifest, null, 2)}\n`, "utf8");

  return {
    archivePath,
    manifestPath,
    releaseManifest,
    archiveEntry,
    smokeManifest,
  };
}

export function parseCliArgs(argv) {
  const opts = {
    os:
      process.platform === "win32" ? "windows" : process.platform === "darwin" ? "macos" : "linux",
    arch: process.arch === "arm64" ? "arm64" : "x64",
    kernelPath: null,
    outputDir: join(DEFAULT_REPO_ROOT, "apps", "nibi-desktop-gpui", "dist"),
    version: null,
    repoRoot: DEFAULT_REPO_ROOT,
    licensePath: null,
    noticesPath: null,
    smoke: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const next = argv[i + 1];
    if (arg === "--os" && next) {
      opts.os = next;
      i += 1;
    } else if (arg === "--arch" && next) {
      opts.arch = next;
      i += 1;
    } else if (arg === "--kernel" && next) {
      opts.kernelPath = resolve(next);
      i += 1;
    } else if ((arg === "--out" || arg === "--output-dir") && next) {
      opts.outputDir = resolve(next);
      i += 1;
    } else if (arg === "--version" && next) {
      opts.version = next;
      i += 1;
    } else if (arg === "--repo-root" && next) {
      opts.repoRoot = resolve(next);
      i += 1;
    } else if (arg === "--license" && next) {
      opts.licensePath = resolve(next);
      i += 1;
    } else if (arg === "--notices" && next) {
      opts.noticesPath = resolve(next);
      i += 1;
    } else if (arg === "--smoke") {
      opts.smoke = true;
    } else {
      throw new Error(`Unknown or incomplete argument: ${arg}`);
    }
  }
  const targetOs = normalizeTargetOs(opts.os);
  const targetArch = normalizeTargetArch(opts.arch);
  const exeExt = targetOs === "windows" ? ".exe" : "";
  opts.os = targetOs;
  opts.arch = targetArch;
  opts.kernelPath =
    opts.kernelPath ?? join(opts.repoRoot, "kernel", "target", "release", `nibi-rs${exeExt}`);
  return opts;
}

function main() {
  const opts = parseCliArgs(process.argv.slice(2));
  const result = packageSourceServer({
    repoRoot: opts.repoRoot,
    os: opts.os,
    arch: opts.arch,
    kernelPath: opts.kernelPath,
    outputDir: opts.outputDir,
    version: opts.version ?? undefined,
    licensePath: opts.licensePath ?? undefined,
    noticesPath: opts.noticesPath ?? undefined,
    smoke: opts.smoke,
  });
  console.log(
    `[source-server-package] built ${result.archiveEntry.fileName} (${result.archiveEntry.sizeBytes} bytes, sha256=${result.archiveEntry.sha256})`,
  );
  console.log(`[source-server-package] manifest -> ${result.manifestPath}`);
  if (result.smokeManifest) {
    console.log(
      `[source-server-package] smoke OK (engine=${result.smokeManifest.engine}, version=${result.smokeManifest.productVersion}, nodeRequired=${result.smokeManifest.nodeRequired})`,
    );
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (error) {
    console.error(
      `[source-server-package] ERROR: ${error instanceof Error ? error.message : String(error)}`,
    );
    process.exit(1);
  }
}
