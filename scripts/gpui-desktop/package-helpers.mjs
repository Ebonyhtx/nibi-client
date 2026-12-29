/**
 * NIBI Desktop (GPUI) 打包脚本公共辅助函数（版本/身份解析、清单生成、模板渲染与文件拷贝）。
 */

import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
export const DEFAULT_REPO_ROOT = resolve(__dirname, "../..");
export const WINDOWS_INSTALL_MANIFEST_NAME = ".nibi-install-manifest";

export function resolveProductVersion(repoRoot = DEFAULT_REPO_ROOT, env = process.env) {
  const explicit = env.NIBI_RELEASE_VERSION?.trim();
  if (explicit) return explicit;
  const pkgPath = join(repoRoot, "package.json");
  const pkg = JSON.parse(readFileSync(pkgPath, "utf8"));
  if (typeof pkg.version === "string" && pkg.version.trim()) {
    return pkg.version.trim();
  }
  throw new Error(`Unable to resolve product version from ${pkgPath}`);
}

export function resolveProductIdentity(env = process.env) {
  const preview = env.NIBI_PREVIEW_IDENTITY?.trim() === "1";
  const isTest = (env.NIBI_ENV?.trim().toLowerCase() ?? "production") === "test";
  const flavor = preview || isTest ? "preview" : "production";
  if (flavor === "preview") {
    return {
      flavor,
      productName: "NIBI Preview",
      packageName: "nibi-preview",
      aumid: "dev.nibi.app.gpui.preview",
      artifactEnvSuffix: isTest ? "_TEST" : "",
    };
  }
  return {
    flavor,
    productName: "NIBI",
    packageName: "nibi",
    aumid: "dev.nibi.app.gpui",
    artifactEnvSuffix: "",
  };
}

/**
 * 从根目录 CHANGELOG.md 提取指定版本的发布日期与 Markdown 说明。
 */
export function extractChangelogReleaseNotes(changelogText, version) {
  const normalized = changelogText.replace(/\r\n/gu, "\n");
  const lines = normalized.split("\n");
  const headerRe = /^## \[([^\]]+)\]\s*-\s*(\d{4}-\d{2}-\d{2})\s*$/u;
  let capturing = false;
  let releaseDate = null;
  const body = [];

  for (const line of lines) {
    const match = headerRe.exec(line);
    if (match) {
      if (capturing) break;
      if (match[1].trim() === version.trim()) {
        capturing = true;
        releaseDate = `${match[2]}T00:00:00.000Z`;
      }
      continue;
    }
    if (capturing) {
      body.push(line);
    }
  }

  const markdown = body.join("\n").trim();
  if (!capturing || !markdown) {
    return null;
  }
  return {
    version,
    releaseDate,
    markdown,
  };
}

/**
 * 为 Windows 暂存目录生成所有权清单 `.nibi-install-manifest`（相对反斜杠、排序、CRLF、不含自身）。
 */
export function generateWindowsInstallManifest(stageDir) {
  const files = [];
  const walk = (dir, relPrefix = "") => {
    const entries = readdirSync(dir, { withFileTypes: true }).sort((a, b) =>
      a.name.localeCompare(b.name),
    );
    for (const entry of entries) {
      const rel = relPrefix ? `${relPrefix}/${entry.name}` : entry.name;
      if (rel.toLowerCase() === WINDOWS_INSTALL_MANIFEST_NAME) continue;
      const full = join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(full, rel);
      } else if (entry.isFile() || entry.isSymbolicLink()) {
        files.push(rel.replaceAll("/", "\\"));
      }
    }
  };
  walk(stageDir);
  files.sort();
  const content = `${files.join("\r\n")}\r\n`;
  writeFileSync(join(stageDir, WINDOWS_INSTALL_MANIFEST_NAME), content, "utf8");
  return files;
}

export function computeFileHashes(filePath) {
  const data = readFileSync(filePath);
  const sha512Base64 = createHash("sha512").update(data).digest("base64");
  const sha256Hex = createHash("sha256").update(data).digest("hex");
  return {
    sha512Base64,
    sha256Hex,
    size: data.length,
  };
}

function indentYamlBlock(text, spaces) {
  const prefix = " ".repeat(spaces);
  return text
    .replace(/\r\n/gu, "\n")
    .split("\n")
    .map((line) => (line.length > 0 ? `${prefix}${line}` : ""))
    .join("\n");
}

function yamlQuoted(text) {
  return JSON.stringify(String(text));
}

/**
 * 生成与 `apps/nibi-desktop-gpui/src/updater.rs` 及 electron-builder 同构的 `latest.yml`。
 */
export function renderUpdateManifestYaml({
  version,
  files,
  releaseDate,
  releaseName,
  releaseNotesZh,
  releaseNotesEn,
}) {
  if (!Array.isArray(files) || files.length === 0) {
    throw new Error("renderUpdateManifestYaml requires at least one file");
  }
  const primary = files[0];
  const lines = [`version: ${version}`, "files:"];
  for (const f of files) {
    lines.push(`  - url: ${f.url}`);
    lines.push(`    sha512: ${f.sha512}`);
    lines.push(`    size: ${f.size}`);
  }
  lines.push(`path: ${primary.url}`);
  lines.push(`sha512: ${primary.sha512}`);
  lines.push(`releaseDate: ${yamlQuoted(releaseDate ?? new Date().toISOString())}`);
  if (releaseName) {
    lines.push(`releaseName: ${yamlQuoted(releaseName)}`);
  }
  const defaultNotes = releaseNotesZh || releaseNotesEn;
  if (defaultNotes) {
    lines.push("releaseNotes: |-");
    lines.push(indentYamlBlock(defaultNotes, 2));
  }
  if (releaseNotesZh || releaseNotesEn) {
    lines.push("releaseNotesByLocale:");
    if (releaseNotesZh) {
      lines.push("  zh-CN:");
      lines.push(`    title: ${yamlQuoted(`NIBI v${version}`)}`);
      lines.push("    markdown: |-");
      lines.push(indentYamlBlock(releaseNotesZh, 6));
    }
    if (releaseNotesEn) {
      lines.push("  en-US:");
      lines.push(`    title: ${yamlQuoted(`NIBI v${version}`)}`);
      lines.push("    markdown: |-");
      lines.push(indentYamlBlock(releaseNotesEn, 6));
    }
  }
  return `${lines.join("\n")}\n`;
}

export function renderTemplate(templatePath, replacements) {
  let text = readFileSync(templatePath, "utf8");
  for (const [key, value] of Object.entries(replacements)) {
    text = text.replaceAll(`{{${key}}}`, String(value));
  }
  return text;
}

export function hasCommand(cmd) {
  const probe = spawnSync(process.platform === "win32" ? "where" : "which", [cmd], {
    stdio: "ignore",
  });
  return probe.status === 0;
}

export function copyDirRecursive(src, dst) {
  mkdirSync(dst, { recursive: true });
  for (const entry of readdirSync(src, { withFileTypes: true })) {
    const s = join(src, entry.name);
    const d = join(dst, entry.name);
    if (entry.isDirectory()) {
      copyDirRecursive(s, d);
    } else if (entry.isSymbolicLink()) {
      const target = readFileSync(s);
      writeFileSync(d, target);
    } else {
      copyFileSync(s, d);
      const mode = statSync(s).mode;
      chmodSync(d, mode);
    }
  }
}

export function computeDirectorySizeBytes(dir) {
  let total = 0;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      total += computeDirectorySizeBytes(full);
    } else if (entry.isFile()) {
      total += statSync(full).size;
    }
  }
  return total;
}
