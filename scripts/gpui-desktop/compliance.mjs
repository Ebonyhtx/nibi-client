#!/usr/bin/env node
/**
 * NIBI Desktop (GPUI) Phase 4 发布合规门禁（W4-01 / W4-02 / W4-04 / W4-05）。
 * 零外部 npm 依赖：仅使用 Node 内置模块、`./package-helpers.mjs` 与 `../release/release-notes-core.mjs`。
 */

import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { normalizeReleaseBody, validateChangelog } from "../release/release-notes-core.mjs";
import {
  DEFAULT_REPO_ROOT,
  WINDOWS_INSTALL_MANIFEST_NAME,
  computeFileHashes,
  extractChangelogReleaseNotes,
  resolveProductVersion,
} from "./package-helpers.mjs";

export const SBOM_FILENAME = "gpui-desktop-sbom.cdx.json";
export const SHA256SUMS_FILENAME = "SHA256SUMS.txt";
export const MIN_SBOM_COMPONENTS = 100;

const compareLex = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const unescapeToml = (value) => value.replace(/\\(["\\])/gu, "$1");
const isSafeFlatFileName = (name) =>
  Boolean(name) && name !== "." && name !== ".." && !name.includes("/") && !name.includes("\\");

/** 解析 Cargo.lock 中所有 `[[package]]` 条目（name、version、source、checksum）。 */
export function parseCargoLockPackages(lockfilePath) {
  if (!existsSync(lockfilePath)) throw new Error(`Cargo.lock not found: ${lockfilePath}`);
  const text = readFileSync(lockfilePath, "utf8").replace(/\r\n?/gu, "\n");
  const packages = [];
  let current = null;
  let inArray = false;
  const flush = () => {
    if (current?.name && current?.version) packages.push(current);
    current = null;
    inArray = false;
  };
  for (const rawLine of text.split("\n")) {
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    if (inArray) {
      if (trimmed.endsWith("]")) inArray = false;
      continue;
    }
    if (trimmed === "[[package]]") {
      flush();
      current = { name: "", version: "", source: null, checksum: null };
      continue;
    }
    if (trimmed.startsWith("[")) {
      flush();
      continue;
    }
    if (!current) continue;
    if (/^[A-Za-z0-9_-]+\s*=\s*\[/u.test(trimmed) && !trimmed.endsWith("]")) {
      inArray = true;
      continue;
    }
    const match = /^(name|version|source|checksum)\s*=\s*"((?:\\.|[^"\\])*)"$/u.exec(trimmed);
    if (match) current[match[1]] = unescapeToml(match[2]);
  }
  flush();
  return packages.sort(
    (a, b) =>
      compareLex(a.name, b.name) ||
      compareLex(a.version, b.version) ||
      compareLex(a.source ?? "", b.source ?? ""),
  );
}

function parseDenyLicenseAllowlist(denyTomlPath) {
  if (!existsSync(denyTomlPath)) return [];
  const text = readFileSync(denyTomlPath, "utf8").replace(/\r\n?/gu, "\n");
  let inLicenses = false;
  let inAllow = false;
  const allowed = [];
  for (const rawLine of text.split("\n")) {
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    if (trimmed.startsWith("[")) {
      inLicenses = trimmed === "[licenses]";
      inAllow = false;
      continue;
    }
    if (!inLicenses) continue;
    if (/^allow\s*=\s*\[/u.test(trimmed)) {
      for (const m of trimmed.matchAll(/"((?:\\.|[^"\\])*)"/gu)) allowed.push(unescapeToml(m[1]));
      inAllow = !trimmed.endsWith("]");
      continue;
    }
    if (inAllow) {
      const m = /^"((?:\\.|[^"\\])*)"/u.exec(trimmed);
      if (m) allowed.push(unescapeToml(m[1]));
      if (trimmed.includes("]")) inAllow = false;
    }
  }
  return allowed;
}

/** 基于双锁文件（GPUI + kernel）生成确定性 CycloneDX 1.5 JSON SBOM。 */
export function generateGpuiCycloneDxSbom({ repoRoot = DEFAULT_REPO_ROOT, version } = {}) {
  const productVersion = version ?? resolveProductVersion(repoRoot, {});
  const sources = [
    ["gpui", parseCargoLockPackages(join(repoRoot, "apps", "nibi-desktop-gpui", "Cargo.lock"))],
    ["kernel", parseCargoLockPackages(join(repoRoot, "kernel", "Cargo.lock"))],
  ];
  const merged = new Map();
  for (const [label, packages] of sources) {
    for (const pkg of packages) {
      if (pkg.name === "nibi-desktop-gpui" && !pkg.source) continue;
      const key = `${pkg.name}@${pkg.version}`;
      const existing = merged.get(key);
      if (!existing) {
        merged.set(key, {
          name: pkg.name,
          version: pkg.version,
          source: pkg.source ?? null,
          checksum: pkg.checksum ?? null,
          lockfiles: new Set([label]),
        });
        continue;
      }
      if (existing.checksum && pkg.checksum && existing.checksum !== pkg.checksum) {
        throw new Error(
          `Conflicting checksums for ${key}: ${existing.checksum} vs ${pkg.checksum}`,
        );
      }
      existing.checksum = existing.checksum ?? pkg.checksum ?? null;
      existing.source = existing.source ?? pkg.source ?? null;
      existing.lockfiles.add(label);
    }
  }
  const components = [...merged.values()]
    .sort((a, b) => compareLex(a.name, b.name) || compareLex(a.version, b.version))
    .map((entry) => {
      const purl = `pkg:cargo/${entry.name}@${entry.version}`;
      const comp = {
        type: "library",
        "bom-ref": purl,
        name: entry.name,
        version: entry.version,
        purl,
      };
      if (entry.checksum) comp.hashes = [{ alg: "SHA-256", content: entry.checksum }];
      comp.properties = [
        { name: "nibi:lockfiles", value: [...entry.lockfiles].sort(compareLex).join(",") },
      ];
      return comp;
    });
  const rootPurl = `pkg:cargo/nibi-desktop-gpui@${productVersion}`;
  return {
    bomFormat: "CycloneDX",
    specVersion: "1.5",
    version: 1,
    metadata: {
      component: {
        type: "application",
        "bom-ref": rootPurl,
        name: "nibi-desktop-gpui",
        version: productVersion,
        purl: rootPurl,
        licenses: [{ license: { id: "Apache-2.0" } }],
      },
    },
    components,
  };
}

function formatCrateSection(title, packages) {
  const lines = [title, "-".repeat(title.length)];
  for (const pkg of packages) {
    lines.push(`- ${pkg.name} ${pkg.version} (${pkg.source ?? "workspace/local"})`);
  }
  return lines.join("\n");
}

/** 合成统一顶层 `THIRD-PARTY-NOTICES.txt`（声明 + 锁清单 + 预装工具许可 + 内核全文）。 */
export function buildGpuiThirdPartyNotices({ repoRoot = DEFAULT_REPO_ROOT, version } = {}) {
  const productVersion = version ?? resolveProductVersion(repoRoot, {});
  const gpuiDir = join(repoRoot, "apps", "nibi-desktop-gpui");
  const kernelNoticesPath = join(repoRoot, "kernel", "vendor", "THIRD-PARTY-NOTICES.txt");
  if (!existsSync(kernelNoticesPath)) {
    throw new Error(`Kernel THIRD-PARTY-NOTICES.txt missing: ${kernelNoticesPath}`);
  }
  const gpuiPackages = parseCargoLockPackages(join(gpuiDir, "Cargo.lock"));
  const kernelPackages = parseCargoLockPackages(join(repoRoot, "kernel", "Cargo.lock"));
  const allowlist = parseDenyLicenseAllowlist(join(gpuiDir, "deny.toml"));
  const kernelNotices = readFileSync(kernelNoticesPath, "utf8").replace(/\r\n?/gu, "\n").trimEnd();
  const sections = [
    [
      `NIBI Desktop (GPUI) v${productVersion} - Third-Party Notices`,
      "=".repeat(64),
      "Licensed under the Apache License, Version 2.0 (see LICENSE).",
      "Rust dependency license allowlist (apps/nibi-desktop-gpui/deny.toml):",
      allowlist.length > 0 ? allowlist.join(", ") : "(deny.toml not present)",
    ].join("\n"),
    formatCrateSection(
      `Locked Rust Crates: nibi-desktop-gpui (${gpuiPackages.length})`,
      gpuiPackages,
    ),
    formatCrateSection(
      `Locked Rust Crates: nibi-rs kernel (${kernelPackages.length})`,
      kernelPackages,
    ),
  ];
  const toolsPath = join(gpuiDir, "assets", "preinstalled_tools_licenses.json");
  if (existsSync(toolsPath)) {
    const tools = JSON.parse(readFileSync(toolsPath, "utf8"));
    if (Array.isArray(tools) && tools.length > 0) {
      const lines = [`Preinstalled Tools License Summary (${tools.length})`, "-".repeat(38)];
      for (const t of tools) {
        lines.push(`- ${t.displayName ?? t.toolId} [${t.toolId}]: ${t.license ?? "unknown"}`);
        if (t.sourceUrl) lines.push(`  Source: ${t.sourceUrl}`);
        if (t.obligations) lines.push(`  Obligations: ${t.obligations}`);
      }
      sections.push(lines.join("\n"));
    }
  }
  sections.push(
    [
      "Embedded Kernel Vendor Notices (kernel/vendor/THIRD-PARTY-NOTICES.txt)",
      "=".repeat(70),
      kernelNotices,
    ].join("\n"),
  );
  return `${sections.join("\n\n")}\n`;
}

/** 解析 `latest.yml` / `latest-linux.yml` 中合规校验所需字段（version、files[]、releaseNotes）。 */
export function parseUpdateManifestYaml(yamlText) {
  const lines = yamlText.replace(/\r\n?/gu, "\n").split("\n");
  let version = null;
  const files = [];
  let currentFile = null;
  let inFiles = false;
  let inNotes = false;
  const noteLines = [];
  const flushFile = () => {
    if (currentFile) files.push(currentFile);
    currentFile = null;
  };
  for (const line of lines) {
    if (inNotes) {
      if (line.length > 0 && !line.startsWith(" ")) inNotes = false;
      else {
        noteLines.push(line.startsWith("  ") ? line.slice(2) : line);
        continue;
      }
    }
    if (inFiles) {
      if (line.length > 0 && !line.startsWith(" ")) {
        flushFile();
        inFiles = false;
      } else {
        const urlItem = /^  - url:\s*(.+)$/u.exec(line);
        if (urlItem) {
          flushFile();
          currentFile = { url: urlItem[1].trim(), sha512: null, size: null };
        } else if (currentFile) {
          const shaMatch = /^    sha512:\s*(.+)$/u.exec(line);
          if (shaMatch) currentFile.sha512 = shaMatch[1].trim();
          const sizeMatch = /^    size:\s*(\d+)$/u.exec(line);
          if (sizeMatch) currentFile.size = Number(sizeMatch[1]);
        }
        continue;
      }
    }
    const verMatch = /^version:\s*(.+)$/u.exec(line);
    if (verMatch) version = verMatch[1].trim().replace(/^["']|["']$/gu, "");
    else if (line.trim() === "files:") inFiles = true;
    else if (/^releaseNotes:\s*\|-?\s*$/u.test(line)) inNotes = true;
  }
  flushFile();
  return { version, files, releaseNotes: noteLines.length > 0 ? noteLines.join("\n") : null };
}

function resolveManifestFileName(rawUrl) {
  if (/^https?:\/\//iu.test(rawUrl)) return basename(decodeURIComponent(new URL(rawUrl).pathname));
  if (rawUrl.includes("..") || /^[/\\]/u.test(rawUrl) || /^[A-Za-z]:/u.test(rawUrl)) {
    throw new Error(`unsafe manifest artifact URL: ${rawUrl}`);
  }
  return basename(rawUrl);
}

const FORBIDDEN_NODE_BASENAMES = new Set(["node", "node.exe"]);

/** 扫描暂存目录中禁止出现的遗留 Node / CJS 产物（零 Node 门禁）。 */
export function findForbiddenNodeArtifacts(stageDir) {
  if (!stageDir || !existsSync(stageDir)) return [];
  const found = [];
  const walk = (dir, relPrefix = "") => {
    const entries = readdirSync(dir, { withFileTypes: true }).sort((a, b) =>
      compareLex(a.name, b.name),
    );
    for (const entry of entries) {
      const rel = relPrefix ? `${relPrefix}/${entry.name}` : entry.name;
      const full = join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(full, rel);
      } else {
        const lower = entry.name.toLowerCase();
        if (FORBIDDEN_NODE_BASENAMES.has(lower) || lower.endsWith(".cjs")) {
          found.push(rel);
        }
      }
    }
  };
  walk(stageDir);
  return found;
}

function checkZeroNodeStaging(stageDir, violations) {
  for (const rel of findForbiddenNodeArtifacts(stageDir)) {
    violations.push(
      `Stage directory contains forbidden Node/CJS artifact (zero-Node gate): ${rel}`,
    );
  }
}

function checkStagedNotices(stageDir, isWin, violations) {
  const required = [
    "LICENSE",
    "THIRD-PARTY-NOTICES.txt",
    join("resources", "rust-kernel", "LICENSE"),
    join("resources", "rust-kernel", "THIRD-PARTY-NOTICES.txt"),
  ];
  for (const rel of required) {
    const full = join(stageDir, rel);
    if (!existsSync(full) || statSync(full).size === 0) {
      violations.push(`Missing or empty staged notice file: ${rel}`);
    }
  }
  if (!isWin) return;
  const manifestPath = join(stageDir, WINDOWS_INSTALL_MANIFEST_NAME);
  if (!existsSync(manifestPath)) {
    violations.push(`Missing Windows ownership manifest: ${WINDOWS_INSTALL_MANIFEST_NAME}`);
    return;
  }
  const lines = readFileSync(manifestPath, "utf8").split(/\r?\n/u).filter(Boolean);
  for (const req of ["LICENSE", "THIRD-PARTY-NOTICES.txt"]) {
    if (!lines.includes(req)) violations.push(`${WINDOWS_INSTALL_MANIFEST_NAME} missing ${req}`);
  }
  if (lines.includes(WINDOWS_INSTALL_MANIFEST_NAME)) {
    violations.push(`${WINDOWS_INSTALL_MANIFEST_NAME} must not list itself`);
  }
}

function checkSbomAndChecksums(distDir, version, requireArtifacts, violations) {
  const sbomPath = join(distDir, SBOM_FILENAME);
  if (!existsSync(sbomPath)) violations.push(`Missing SBOM: ${SBOM_FILENAME}`);
  else {
    try {
      const sbom = JSON.parse(readFileSync(sbomPath, "utf8"));
      if (sbom.bomFormat !== "CycloneDX") violations.push("SBOM bomFormat must be CycloneDX");
      if (sbom.specVersion !== "1.5") violations.push("SBOM specVersion must be 1.5");
      if (sbom.metadata?.component?.version !== version) {
        violations.push(
          `SBOM version mismatch: expected ${version}, got ${sbom.metadata?.component?.version}`,
        );
      }
      if (!Array.isArray(sbom.components) || sbom.components.length < MIN_SBOM_COMPONENTS) {
        violations.push(
          `SBOM components below minimum ${MIN_SBOM_COMPONENTS}: ${sbom.components?.length ?? 0}`,
        );
      }
    } catch (error) {
      violations.push(
        `Invalid SBOM JSON: ${error instanceof Error ? error.message : String(error)}`,
      );
    }
  }
  const sumsPath = join(distDir, SHA256SUMS_FILENAME);
  if (!existsSync(sumsPath)) {
    violations.push(`Missing checksums file: ${SHA256SUMS_FILENAME}`);
    return;
  }
  const seen = new Set();
  for (const line of readFileSync(sumsPath, "utf8").split(/\r?\n/u)) {
    if (!line.trim()) continue;
    const match = /^([0-9a-f]{64})  (.+)$/u.exec(line);
    if (!match) {
      violations.push(`Malformed ${SHA256SUMS_FILENAME} line: ${line}`);
      continue;
    }
    const [, expectedSha, fileName] = match;
    if (!isSafeFlatFileName(fileName)) {
      violations.push(`Unsafe filename in ${SHA256SUMS_FILENAME}: ${fileName}`);
      continue;
    }
    seen.add(fileName);
    const target = join(distDir, fileName);
    if (!existsSync(target)) {
      violations.push(`Checksum target missing in distDir: ${fileName}`);
      continue;
    }
    const actualSha = computeFileHashes(target).sha256Hex;
    if (actualSha !== expectedSha) {
      violations.push(
        `SHA-256 mismatch for ${fileName}: expected ${expectedSha}, got ${actualSha}`,
      );
    }
  }
  if (!seen.has(SBOM_FILENAME))
    violations.push(`${SHA256SUMS_FILENAME} must include ${SBOM_FILENAME}`);
  if (requireArtifacts && seen.size < 2) {
    violations.push(`${SHA256SUMS_FILENAME} has no installer artifact entries`);
  }
}

function checkManifestParity(distDir, os, version, expectedNotes, requireArtifacts, violations) {
  const names = os === "linux" ? ["latest.yml", "latest-linux.yml"] : ["latest.yml"];
  for (const name of names) {
    const manifestPath = join(distDir, name);
    if (!existsSync(manifestPath)) {
      if (requireArtifacts) violations.push(`Missing update manifest: ${name}`);
      continue;
    }
    const parsed = parseUpdateManifestYaml(readFileSync(manifestPath, "utf8"));
    if (parsed.version !== version) {
      violations.push(`${name} version mismatch: expected ${version}, got ${parsed.version}`);
    }
    if (
      expectedNotes &&
      normalizeReleaseBody(parsed.releaseNotes ?? "") !== normalizeReleaseBody(expectedNotes)
    ) {
      violations.push(`${name} releaseNotes does not match CHANGELOG.md for v${version}`);
    }
    for (const fileEntry of parsed.files) {
      let fileName = "";
      try {
        fileName = resolveManifestFileName(fileEntry.url);
      } catch (error) {
        violations.push(`${name}: ${error instanceof Error ? error.message : String(error)}`);
        continue;
      }
      if (!isSafeFlatFileName(fileName)) {
        violations.push(`${name} contains unsafe artifact name: ${fileName}`);
        continue;
      }
      if (fileName === SBOM_FILENAME) {
        violations.push(`${name} must not list ${SBOM_FILENAME} in files[]`);
        continue;
      }
      const target = join(distDir, fileName);
      if (!existsSync(target)) {
        if (requireArtifacts) violations.push(`${name} artifact missing on disk: ${fileName}`);
        continue;
      }
      const hashes = computeFileHashes(target);
      if (fileEntry.size !== hashes.size) {
        violations.push(
          `${name} size mismatch for ${fileName}: expected ${fileEntry.size}, got ${hashes.size}`,
        );
      }
      if (fileEntry.sha512 !== hashes.sha512Base64) {
        violations.push(`${name} sha512 mismatch for ${fileName}`);
      }
    }
    if (requireArtifacts && parsed.files.length === 0) {
      violations.push(`${name} files[] must not be empty`);
    }
  }
}

/** 校验 GPUI 发行包合规门禁（W4-05）：三层发布说明同源、许可暂存、SBOM 与哈希清单。 */
export function verifyGpuiReleaseCompliance({
  repoRoot = DEFAULT_REPO_ROOT,
  stageDir,
  distDir,
  os = "linux",
  version,
  requireArtifacts = true,
  requireVersionMatch = true,
  allowLegacyNodeBundle = false,
} = {}) {
  const isWin = os === "windows" || os === "win32";
  const pkgVersion = resolveProductVersion(repoRoot, {});
  const targetVersion = version ?? pkgVersion;
  const violations = [];
  if (requireVersionMatch && targetVersion !== pkgVersion) {
    violations.push(`Version mismatch: requested ${targetVersion}, package.json is ${pkgVersion}`);
  }
  let expectedNotes = null;
  const changelogPath = join(repoRoot, "CHANGELOG.md");
  if (!existsSync(changelogPath)) {
    violations.push(`Missing CHANGELOG.md: ${changelogPath}`);
  } else {
    const changelogText = readFileSync(changelogPath, "utf8");
    const result = validateChangelog(changelogText, { currentVersion: targetVersion });
    for (const v of result.violations) violations.push(`CHANGELOG.md: ${v}`);
    const extracted = extractChangelogReleaseNotes(changelogText, targetVersion);
    if (!extracted)
      violations.push(`CHANGELOG.md missing release notes section for ${targetVersion}`);
    else expectedNotes = extracted.markdown;
  }
  if (stageDir) {
    checkStagedNotices(stageDir, isWin, violations);
    if (!allowLegacyNodeBundle) {
      checkZeroNodeStaging(stageDir, violations);
    }
  }
  if (distDir) {
    checkSbomAndChecksums(distDir, targetVersion, requireArtifacts, violations);
    checkManifestParity(distDir, os, targetVersion, expectedNotes, requireArtifacts, violations);
  }
  return { ok: violations.length === 0, version: targetVersion, violations };
}

function parseCliArgs(argv) {
  const opts = {
    verifyDist: false,
    os:
      process.platform === "win32" ? "windows" : process.platform === "darwin" ? "macos" : "linux",
    arch: process.arch === "arm64" ? "arm64" : "x64",
    distDir: join(DEFAULT_REPO_ROOT, "apps", "nibi-desktop-gpui", "dist"),
    stageDir: null,
    version: null,
    requireArtifacts: true,
    allowLegacyNodeBundle: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const next = argv[i + 1];
    if (arg === "--verify-dist") {
      opts.verifyDist = true;
    } else if (arg === "--no-require-artifacts") {
      opts.requireArtifacts = false;
    } else if (arg === "--allow-legacy-node-bundle") {
      opts.allowLegacyNodeBundle = true;
    } else if (arg === "--os" && next) {
      opts.os = next;
      i += 1;
    } else if (arg === "--arch" && next) {
      opts.arch = next;
      i += 1;
    } else if (arg === "--dist" && next) {
      opts.distDir = resolve(next);
      i += 1;
    } else if (arg === "--stage" && next) {
      opts.stageDir = resolve(next);
      i += 1;
    } else if (arg === "--version" && next) {
      opts.version = next;
      i += 1;
    }
  }
  opts.stageDir = opts.stageDir ?? join(opts.distDir, `stage-${opts.os}-${opts.arch}`);
  return opts;
}

function main() {
  const opts = parseCliArgs(process.argv.slice(2));
  if (!opts.verifyDist) {
    console.error(
      "Usage: node scripts/gpui-desktop/compliance.mjs --verify-dist --os <linux|windows> --arch <x64|arm64> [--dist <dir>] [--stage <dir>]",
    );
    process.exit(2);
  }
  const result = verifyGpuiReleaseCompliance({
    repoRoot: DEFAULT_REPO_ROOT,
    stageDir: opts.stageDir,
    distDir: opts.distDir,
    os: opts.os,
    version: opts.version ?? undefined,
    requireArtifacts: opts.requireArtifacts,
    allowLegacyNodeBundle: opts.allowLegacyNodeBundle,
  });
  if (!result.ok) {
    console.error(`[gpui-compliance] FAILED (v${result.version}):`);
    for (const v of result.violations) console.error(`  - ${v}`);
    process.exit(1);
  }
  console.log(`[gpui-compliance] PASSED (v${result.version}, os=${opts.os}, arch=${opts.arch})`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
