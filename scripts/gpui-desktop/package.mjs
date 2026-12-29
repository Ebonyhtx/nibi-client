#!/usr/bin/env node
/**
 * NIBI Desktop (GPUI) 暂存、安装包构建与更新清单生成脚本（W2-11）。
 *
 * 零第三方依赖（仅使用 Node 内置模块），覆盖：
 * 1. 暂存 `nibi-desktop-gpui[.exe]`、`resources/rust-kernel/nibi-rs[.exe]`、`LICENSE`、
 *    `THIRD-PARTY-NOTICES.txt` 与可选 DWF `resources/nibi/nibi.cjs`；
 * 2. Windows 写入 `.nibi-install-manifest`（相对反斜杠 CRLF 路径，不含自身）并调用 `makensis`（可用时）
 *    生成 NSIS 安装包，支持可选 `NIBI_WINDOWS_SIGN_SCRIPT` 签名钩子（默认 unsigned beta）；
 * 3. Linux 按目标格式（`deb` / `pacman` / `appimage` / `rpm`）写入 `resources/package-type` 标记、
 *    桌面 entry 与图标，调用本机可用打包工具（`dpkg-deb`、`bsdtar`/`tar`+`zstd`、`appimagetool`、`rpmbuild`）；
 * 4. 从根目录 `CHANGELOG.md` 提取当前版本说明并生成含 `releaseNotesByLocale`、`sha512`（base64）与
 *    `size` 的 `latest.yml`（Linux 同时兼容 `latest-linux.yml`）及 `SHA256SUMS.txt`。
 */

import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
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

function renderTemplate(templatePath, replacements) {
  let text = readFileSync(templatePath, "utf8");
  for (const [key, value] of Object.entries(replacements)) {
    text = text.replaceAll(`{{${key}}}`, String(value));
  }
  return text;
}

function hasCommand(cmd) {
  const probe = spawnSync(process.platform === "win32" ? "where" : "which", [cmd], {
    stdio: "ignore",
  });
  return probe.status === 0;
}

function copyDirRecursive(src, dst) {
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

function computeDirectorySizeBytes(dir) {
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

/**
 * 暂存 GPUI 发行目录：
 * - `<stageDir>/nibi-desktop-gpui[.exe]`
 * - `<stageDir>/resources/rust-kernel/nibi-rs[.exe]`
 * - `<stageDir>/resources/rust-kernel/LICENSE`
 * - `<stageDir>/resources/rust-kernel/THIRD-PARTY-NOTICES.txt`
 * - 可选 `<stageDir>/resources/nibi/nibi.cjs`
 */
export function stageGpuiBundle({
  repoRoot = DEFAULT_REPO_ROOT,
  os,
  binaryPath,
  kernelPath,
  dwfBundlePath,
  stageDir,
}) {
  const isWin = os === "windows" || os === "win32";
  const exeExt = isWin ? ".exe" : "";
  if (!existsSync(binaryPath)) {
    throw new Error(`GPUI binary not found: ${binaryPath}`);
  }
  if (!existsSync(kernelPath)) {
    throw new Error(`Rust kernel binary not found: ${kernelPath}`);
  }

  rmSync(stageDir, { recursive: true, force: true });
  const kernelDir = join(stageDir, "resources", "rust-kernel");
  mkdirSync(kernelDir, { recursive: true });

  const stagedBin = join(stageDir, `nibi-desktop-gpui${exeExt}`);
  copyFileSync(binaryPath, stagedBin);
  if (!isWin) chmodSync(stagedBin, 0o755);

  const stagedKernel = join(kernelDir, `nibi-rs${exeExt}`);
  copyFileSync(kernelPath, stagedKernel);
  if (!isWin) chmodSync(stagedKernel, 0o755);

  const licenseSrc = join(repoRoot, "kernel", "LICENSE");
  const noticesSrc = join(repoRoot, "kernel", "vendor", "THIRD-PARTY-NOTICES.txt");
  if (!existsSync(licenseSrc)) {
    throw new Error(`Kernel LICENSE missing: ${licenseSrc}`);
  }
  if (!existsSync(noticesSrc)) {
    throw new Error(`Kernel THIRD-PARTY-NOTICES.txt missing: ${noticesSrc}`);
  }
  copyFileSync(licenseSrc, join(kernelDir, "LICENSE"));
  copyFileSync(noticesSrc, join(kernelDir, "THIRD-PARTY-NOTICES.txt"));

  if (dwfBundlePath && existsSync(dwfBundlePath)) {
    const nibiDir = join(stageDir, "resources", "nibi");
    mkdirSync(nibiDir, { recursive: true });
    copyFileSync(dwfBundlePath, join(nibiDir, "nibi.cjs"));
  }

  if (isWin) {
    generateWindowsInstallManifest(stageDir);
  }

  return {
    stageDir,
    stagedBin,
    stagedKernel,
  };
}

export function buildLinuxDeb({
  repoRoot = DEFAULT_REPO_ROOT,
  stageDir,
  outputDir,
  version,
  arch,
  identity,
}) {
  if (!hasCommand("dpkg-deb")) {
    return { skipped: true, reason: "dpkg-deb not installed" };
  }
  const debArch = arch === "aarch64" || arch === "arm64" ? "arm64" : "amd64";
  const workDir = join(outputDir, `.deb-work-${arch}`);
  rmSync(workDir, { recursive: true, force: true });
  const debianDir = join(workDir, "DEBIAN");
  const optDir = join(workDir, "opt", identity.packageName);
  const binDir = join(workDir, "usr", "bin");
  const appsDir = join(workDir, "usr", "share", "applications");
  const iconsDir = join(workDir, "usr", "share", "icons", "hicolor", "512x512", "apps");

  mkdirSync(debianDir, { recursive: true });
  mkdirSync(binDir, { recursive: true });
  mkdirSync(appsDir, { recursive: true });
  mkdirSync(iconsDir, { recursive: true });

  copyDirRecursive(stageDir, optDir);
  writeFileSync(join(optDir, "resources", "package-type"), "deb\n", "utf8");
  symlinkSync(`/opt/${identity.packageName}/nibi-desktop-gpui`, join(binDir, identity.packageName));

  const templatesDir = join(repoRoot, "apps", "nibi-desktop-gpui", "packaging", "linux");
  writeFileSync(
    join(debianDir, "control"),
    renderTemplate(join(templatesDir, "deb", "control.in"), {
      PACKAGE_NAME: identity.packageName,
      VERSION: version,
      DEB_ARCH: debArch,
    }),
    "utf8",
  );
  for (const scriptName of ["postinst", "postrm"]) {
    const dst = join(debianDir, scriptName);
    copyFileSync(join(templatesDir, "deb", scriptName), dst);
    chmodSync(dst, 0o755);
  }
  writeFileSync(
    join(appsDir, `${identity.packageName}.desktop`),
    renderTemplate(join(templatesDir, "nibi.desktop.in"), {
      PRODUCT_NAME: identity.productName,
      EXEC_PATH: `/usr/bin/${identity.packageName}`,
      ICON_NAME: identity.packageName,
    }),
    "utf8",
  );
  const iconSrc = join(repoRoot, "packages", "desktop", "build", "icon.png");
  if (existsSync(iconSrc)) {
    copyFileSync(iconSrc, join(iconsDir, `${identity.packageName}.png`));
  }

  const outFile = join(
    outputDir,
    `${identity.productName.replaceAll(" ", "-")}-${version}-linux-${arch}${identity.artifactEnvSuffix}.deb`,
  );
  const res = spawnSync("dpkg-deb", ["--root-owner-group", "--build", workDir, outFile], {
    encoding: "utf8",
  });
  rmSync(workDir, { recursive: true, force: true });
  if (res.status !== 0) {
    throw new Error(`dpkg-deb failed: ${res.stderr || res.stdout}`);
  }
  return { skipped: false, artifactPath: outFile };
}

export function buildLinuxPacman({
  repoRoot = DEFAULT_REPO_ROOT,
  stageDir,
  outputDir,
  version,
  arch,
  identity,
}) {
  const pacmanArch = arch === "aarch64" || arch === "arm64" ? "aarch64" : "x86_64";
  const hasBsdtar = hasCommand("bsdtar");
  const hasZstd = hasCommand("zstd");
  if (!hasBsdtar && !hasZstd) {
    return { skipped: true, reason: "neither bsdtar nor zstd installed" };
  }

  const workDir = join(outputDir, `.pacman-work-${arch}`);
  rmSync(workDir, { recursive: true, force: true });
  const optDir = join(workDir, "opt", identity.packageName);
  const binDir = join(workDir, "usr", "bin");
  const appsDir = join(workDir, "usr", "share", "applications");
  const iconsDir = join(workDir, "usr", "share", "icons", "hicolor", "512x512", "apps");
  mkdirSync(binDir, { recursive: true });
  mkdirSync(appsDir, { recursive: true });
  mkdirSync(iconsDir, { recursive: true });

  copyDirRecursive(stageDir, optDir);
  writeFileSync(join(optDir, "resources", "package-type"), "pacman\n", "utf8");
  symlinkSync(`/opt/${identity.packageName}/nibi-desktop-gpui`, join(binDir, identity.packageName));

  const templatesDir = join(repoRoot, "apps", "nibi-desktop-gpui", "packaging", "linux");
  writeFileSync(
    join(appsDir, `${identity.packageName}.desktop`),
    renderTemplate(join(templatesDir, "nibi.desktop.in"), {
      PRODUCT_NAME: identity.productName,
      EXEC_PATH: `/usr/bin/${identity.packageName}`,
      ICON_NAME: identity.packageName,
    }),
    "utf8",
  );
  const iconSrc = join(repoRoot, "packages", "desktop", "build", "icon.png");
  if (existsSync(iconSrc)) {
    copyFileSync(iconSrc, join(iconsDir, `${identity.packageName}.png`));
  }

  const installedSize = computeDirectorySizeBytes(workDir);
  const pacmanVersion = version.replaceAll("-", ".");
  writeFileSync(
    join(workDir, ".PKGINFO"),
    renderTemplate(join(templatesDir, "pacman", "PKGINFO.in"), {
      PACKAGE_NAME: identity.packageName,
      PACMAN_VERSION: pacmanVersion,
      BUILD_DATE: Math.floor(Date.now() / 1000),
      INSTALLED_SIZE: installedSize,
      PACMAN_ARCH: pacmanArch,
    }),
    "utf8",
  );
  const installHookSrc = join(templatesDir, "pacman", "INSTALL");
  const archiveMembers = [".PKGINFO"];
  if (existsSync(installHookSrc)) {
    copyFileSync(installHookSrc, join(workDir, ".INSTALL"));
    chmodSync(join(workDir, ".INSTALL"), 0o644);
    archiveMembers.push(".INSTALL");
  }
  archiveMembers.push("opt", "usr");

  const outFile = join(
    outputDir,
    `${identity.productName.replaceAll(" ", "-")}-${version}-linux-${arch}${identity.artifactEnvSuffix}.pkg.tar.zst`,
  );
  const packRes = hasBsdtar
    ? spawnSync(
        "bsdtar",
        [
          "--zstd",
          "--uid",
          "0",
          "--gid",
          "0",
          "--uname",
          "root",
          "--gname",
          "root",
          "-cf",
          outFile,
          "-C",
          workDir,
          ...archiveMembers,
        ],
        { encoding: "utf8" },
      )
    : spawnSync(
        "tar",
        [
          "--zstd",
          "--owner=0",
          "--group=0",
          "-cf",
          outFile,
          "-C",
          workDir,
          ...archiveMembers,
        ],
        { encoding: "utf8" },
      );
  rmSync(workDir, { recursive: true, force: true });
  if (packRes.status !== 0) {
    throw new Error(`pacman packaging failed: ${packRes.stderr || packRes.stdout}`);
  }
  return { skipped: false, artifactPath: outFile };
}

export function buildLinuxAppImage({
  repoRoot = DEFAULT_REPO_ROOT,
  stageDir,
  outputDir,
  version,
  arch,
  identity,
}) {
  const appDir = join(outputDir, `${identity.productName.replaceAll(" ", "-")}-${arch}.AppDir`);
  rmSync(appDir, { recursive: true, force: true });
  const usrBin = join(appDir, "usr", "bin");
  copyDirRecursive(stageDir, usrBin);
  writeFileSync(join(usrBin, "resources", "package-type"), "appimage\n", "utf8");

  const templatesDir = join(repoRoot, "apps", "nibi-desktop-gpui", "packaging", "linux");
  const appRunDst = join(appDir, "AppRun");
  copyFileSync(join(templatesDir, "AppImage", "AppRun"), appRunDst);
  chmodSync(appRunDst, 0o755);

  writeFileSync(
    join(appDir, `${identity.packageName}.desktop`),
    renderTemplate(join(templatesDir, "nibi.desktop.in"), {
      PRODUCT_NAME: identity.productName,
      EXEC_PATH: "nibi-desktop-gpui",
      ICON_NAME: identity.packageName,
    }),
    "utf8",
  );
  const iconSrc = join(repoRoot, "packages", "desktop", "build", "icon.png");
  if (existsSync(iconSrc)) {
    copyFileSync(iconSrc, join(appDir, `${identity.packageName}.png`));
  }

  if (!hasCommand("appimagetool")) {
    return { skipped: true, appDir, reason: "appimagetool not installed (AppDir staged)" };
  }
  const outFile = join(
    outputDir,
    `${identity.productName.replaceAll(" ", "-")}-${version}-linux-${arch}${identity.artifactEnvSuffix}.AppImage`,
  );
  const res = spawnSync("appimagetool", [appDir, outFile], {
    encoding: "utf8",
    env: { ...process.env, ARCH: arch === "aarch64" || arch === "arm64" ? "aarch64" : "x86_64" },
  });
  if (res.status !== 0) {
    throw new Error(`appimagetool failed: ${res.stderr || res.stdout}`);
  }
  return { skipped: false, artifactPath: outFile, appDir };
}

export function buildLinuxRpm({
  repoRoot = DEFAULT_REPO_ROOT,
  stageDir,
  outputDir,
  version,
  arch,
  identity,
}) {
  const templatesDir = join(repoRoot, "apps", "nibi-desktop-gpui", "packaging", "linux");
  const rpmRoot = join(outputDir, `.rpm-work-${arch}`);
  rmSync(rpmRoot, { recursive: true, force: true });
  for (const sub of ["BUILD", "RPMS", "SOURCES", "SPECS", "SRPMS"]) {
    mkdirSync(join(rpmRoot, sub), { recursive: true });
  }
  const desktopFile = join(rpmRoot, "SOURCES", `${identity.packageName}.desktop`);
  writeFileSync(
    desktopFile,
    renderTemplate(join(templatesDir, "nibi.desktop.in"), {
      PRODUCT_NAME: identity.productName,
      EXEC_PATH: `/usr/bin/${identity.packageName}`,
      ICON_NAME: identity.packageName,
    }),
    "utf8",
  );
  const iconSrc = join(repoRoot, "packages", "desktop", "build", "icon.png");
  const iconFile = join(rpmRoot, "SOURCES", `${identity.packageName}.png`);
  if (existsSync(iconSrc)) {
    copyFileSync(iconSrc, iconFile);
  }
  const specFile = join(rpmRoot, "SPECS", `${identity.packageName}.spec`);
  writeFileSync(
    specFile,
    renderTemplate(join(templatesDir, "rpm", "nibi-desktop-gpui.spec.in"), {
      PACKAGE_NAME: identity.packageName,
      RPM_VERSION: version.replaceAll("-", "~"),
      STAGE_DIR: stageDir,
      DESKTOP_FILE: desktopFile,
      ICON_FILE: iconFile,
    }),
    "utf8",
  );
  if (!hasCommand("rpmbuild")) {
    return { skipped: true, specFile, reason: "rpmbuild not installed (spec rendered)" };
  }
  const res = spawnSync("rpmbuild", ["-bb", "--define", `_topdir ${rpmRoot}`, specFile], {
    encoding: "utf8",
  });
  if (res.status !== 0) {
    throw new Error(`rpmbuild failed: ${res.stderr || res.stdout}`);
  }
  const rpmArchDir = join(rpmRoot, "RPMS", arch === "aarch64" || arch === "arm64" ? "aarch64" : "x86_64");
  const built = existsSync(rpmArchDir)
    ? readdirSync(rpmArchDir).find((name) => name.endsWith(".rpm"))
    : null;
  if (!built) {
    throw new Error(`rpmbuild succeeded but no .rpm found under ${rpmArchDir}`);
  }
  const outFile = join(
    outputDir,
    `${identity.productName.replaceAll(" ", "-")}-${version}-linux-${arch}${identity.artifactEnvSuffix}.rpm`,
  );
  copyFileSync(join(rpmArchDir, built), outFile);
  rmSync(rpmRoot, { recursive: true, force: true });
  return { skipped: false, artifactPath: outFile };
}

export function resolveMakensisPath(env = process.env, platform = process.platform) {
  const explicit = env.MAKENSIS?.trim();
  if (explicit && existsSync(explicit)) {
    return explicit;
  }
  if (hasCommand("makensis")) {
    return "makensis";
  }
  if (platform === "win32") {
    const candidates = [
      env["ProgramFiles(x86)"] ? join(env["ProgramFiles(x86)"], "NSIS", "makensis.exe") : null,
      env.ProgramFiles ? join(env.ProgramFiles, "NSIS", "makensis.exe") : null,
      "C:\\Program Files (x86)\\NSIS\\makensis.exe",
      "C:\\Program Files\\NSIS\\makensis.exe",
    ].filter(Boolean);
    for (const candidate of candidates) {
      if (existsSync(candidate)) {
        return candidate;
      }
    }
  }
  return null;
}

export function buildWindowsNsis({
  repoRoot = DEFAULT_REPO_ROOT,
  stageDir,
  outputDir,
  version,
  arch,
  identity,
  env = process.env,
}) {
  const nsiPath = join(
    repoRoot,
    "apps",
    "nibi-desktop-gpui",
    "packaging",
    "windows",
    "installer.nsi",
  );
  const iconPath = join(repoRoot, "packages", "desktop", "build", "icon.ico");
  const outFile = join(
    outputDir,
    `${identity.productName.replaceAll(" ", "-")}-${version}-windows-${arch}${identity.artifactEnvSuffix}-setup.exe`,
  );

  // 可选签名钩子（预收入阶段默认 unsigned beta；仅当运维显式提供本机/CI 签名脚本时执行）
  const signScript = env.NIBI_WINDOWS_SIGN_SCRIPT?.trim();
  if (signScript && existsSync(signScript)) {
    const signApp = spawnSync(signScript, [join(stageDir, "nibi-desktop-gpui.exe")], {
      encoding: "utf8",
    });
    if (signApp.status !== 0) {
      throw new Error(`Windows binary signing failed: ${signApp.stderr || signApp.stdout}`);
    }
  }

  const makensisBin = resolveMakensisPath(env);
  if (!makensisBin) {
    return { skipped: true, nsiPath, reason: "makensis not installed (stage + manifest ready)" };
  }
  const def = process.platform === "win32" ? "/D" : "-D";
  const args = [
    `${def}NIBI_STAGE_DIR=${stageDir}`,
    `${def}NIBI_OUT_FILE=${outFile}`,
    `${def}NIBI_VERSION=${version}`,
    `${def}NIBI_PRODUCT_NAME=${identity.productName}`,
    `${def}NIBI_AUMID=${identity.aumid}`,
  ];
  if (existsSync(iconPath)) {
    args.push(`${def}NIBI_ICON_PATH=${iconPath}`);
  }
  args.push(nsiPath);

  const res = spawnSync(makensisBin, args, { encoding: "utf8" });
  if (res.status !== 0) {
    throw new Error(`makensis failed: ${res.stderr || res.stdout}`);
  }
  if (signScript && existsSync(signScript)) {
    const signInst = spawnSync(signScript, [outFile], { encoding: "utf8" });
    if (signInst.status !== 0) {
      throw new Error(`Windows installer signing failed: ${signInst.stderr || signInst.stdout}`);
    }
  }
  return { skipped: false, artifactPath: outFile };
}

export function writeReleaseManifestsAndChecksums({
  repoRoot = DEFAULT_REPO_ROOT,
  outputDir,
  version,
  os,
  artifactPaths,
  cdnBaseUrl = "",
}) {
  const checksumLines = [];
  const manifestFiles = [];

  for (const artifactPath of artifactPaths) {
    const fileName = artifactPath.split(/[/\\]/u).pop();
    const { sha512Base64, sha256Hex, size } = computeFileHashes(artifactPath);
    checksumLines.push(`${sha256Hex}  ${fileName}`);
    const url = cdnBaseUrl
      ? `${cdnBaseUrl.replace(/\/+$/u, "")}/${fileName}`
      : fileName;
    manifestFiles.push({ url, sha512: sha512Base64, size });
  }

  const sumsPath = join(outputDir, "SHA256SUMS.txt");
  writeFileSync(sumsPath, `${checksumLines.join("\n")}\n`, "utf8");

  let manifestPath = null;
  if (manifestFiles.length > 0) {
    const changelogPath = join(repoRoot, "CHANGELOG.md");
    const extractedZh = existsSync(changelogPath)
      ? extractChangelogReleaseNotes(readFileSync(changelogPath, "utf8"), version)
      : null;
    const changelogEnPath = join(repoRoot, "CHANGELOG.en.md");
    const extractedEn = existsSync(changelogEnPath)
      ? extractChangelogReleaseNotes(readFileSync(changelogEnPath, "utf8"), version)
      : null;
    const yaml = renderUpdateManifestYaml({
      version,
      files: manifestFiles,
      releaseDate: extractedZh?.releaseDate ?? extractedEn?.releaseDate ?? new Date().toISOString(),
      releaseName: `NIBI v${version}`,
      releaseNotesZh: extractedZh?.markdown ?? null,
      releaseNotesEn: extractedEn?.markdown ?? null,
    });
    manifestPath = join(outputDir, "latest.yml");
    writeFileSync(manifestPath, yaml, "utf8");
    if (os === "linux") {
      writeFileSync(join(outputDir, "latest-linux.yml"), yaml, "utf8");
    }
  }

  return { sumsPath, manifestPath, manifestFiles };
}

function parseCliArgs(argv) {
  const opts = {
    os: process.platform === "win32" ? "windows" : process.platform === "darwin" ? "macos" : "linux",
    arch: process.arch === "arm64" ? "arm64" : "x64",
    formats: null,
    stageOnly: false,
    outputDir: join(DEFAULT_REPO_ROOT, "apps", "nibi-desktop-gpui", "dist"),
    binaryPath: null,
    kernelPath: null,
    dwfBundlePath: null,
    cdnBaseUrl: process.env.NIBI_UPDATE_CDN_BASE_URL ?? "",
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
    } else if (arg === "--formats" && next) {
      opts.formats = next.split(",").map((s) => s.trim().toLowerCase()).filter(Boolean);
      i += 1;
    } else if (arg === "--output-dir" && next) {
      opts.outputDir = resolve(next);
      i += 1;
    } else if (arg === "--binary" && next) {
      opts.binaryPath = resolve(next);
      i += 1;
    } else if (arg === "--kernel" && next) {
      opts.kernelPath = resolve(next);
      i += 1;
    } else if (arg === "--dwf-bundle" && next) {
      opts.dwfBundlePath = resolve(next);
      i += 1;
    } else if (arg === "--cdn-base-url" && next) {
      opts.cdnBaseUrl = next;
      i += 1;
    } else if (arg === "--stage-only") {
      opts.stageOnly = true;
    }
  }
  return opts;
}

async function main() {
  const opts = parseCliArgs(process.argv.slice(2));
  const version = resolveProductVersion(DEFAULT_REPO_ROOT);
  const identity = resolveProductIdentity();
  const isWin = opts.os === "windows" || opts.os === "win32";
  const exeExt = isWin ? ".exe" : "";

  const binaryPath =
    opts.binaryPath ??
    join(
      DEFAULT_REPO_ROOT,
      "apps",
      "nibi-desktop-gpui",
      "target",
      "release",
      `nibi-desktop-gpui${exeExt}`,
    );
  const kernelPath =
    opts.kernelPath ??
    join(DEFAULT_REPO_ROOT, "kernel", "target", "release", `nibi-rs${exeExt}`);
  const dwfBundlePath =
    opts.dwfBundlePath ??
    join(DEFAULT_REPO_ROOT, "apps", "nibi-cli", "packages", "cli", "dist", "nibi.cjs");

  mkdirSync(opts.outputDir, { recursive: true });
  const stageDir = join(opts.outputDir, `stage-${opts.os}-${opts.arch}`);
  stageGpuiBundle({
    repoRoot: DEFAULT_REPO_ROOT,
    os: opts.os,
    binaryPath,
    kernelPath,
    dwfBundlePath: existsSync(dwfBundlePath) ? dwfBundlePath : null,
    stageDir,
  });
  console.log(`[gpui-package] staged v${version} (${identity.flavor}) -> ${stageDir}`);

  if (opts.stageOnly) return;

  const artifacts = [];
  if (isWin) {
    const res = buildWindowsNsis({
      repoRoot: DEFAULT_REPO_ROOT,
      stageDir,
      outputDir: opts.outputDir,
      version,
      arch: opts.arch,
      identity,
    });
    if (res.skipped) {
      console.log(`[gpui-package] NSIS skipped: ${res.reason}`);
    } else {
      artifacts.push(res.artifactPath);
      console.log(`[gpui-package] NSIS built -> ${res.artifactPath}`);
    }
  } else if (opts.os === "linux") {
    const formats = opts.formats ?? ["appimage", "deb", "rpm", "pacman"];
    const builders = {
      appimage: buildLinuxAppImage,
      deb: buildLinuxDeb,
      rpm: buildLinuxRpm,
      pacman: buildLinuxPacman,
    };
    for (const fmt of formats) {
      const builder = builders[fmt];
      if (!builder) throw new Error(`Unknown Linux package format: ${fmt}`);
      const res = builder({
        repoRoot: DEFAULT_REPO_ROOT,
        stageDir,
        outputDir: opts.outputDir,
        version,
        arch: opts.arch,
        identity,
      });
      if (res.skipped) {
        console.log(`[gpui-package] ${fmt} skipped: ${res.reason}`);
      } else {
        artifacts.push(res.artifactPath);
        console.log(`[gpui-package] ${fmt} built -> ${res.artifactPath}`);
      }
    }
  }

  const { sumsPath, manifestPath } = writeReleaseManifestsAndChecksums({
    repoRoot: DEFAULT_REPO_ROOT,
    outputDir: opts.outputDir,
    version,
    os: opts.os,
    artifactPaths: artifacts,
    cdnBaseUrl: opts.cdnBaseUrl,
  });
  console.log(`[gpui-package] checksums -> ${sumsPath}`);
  if (manifestPath) {
    console.log(`[gpui-package] manifest -> ${manifestPath}`);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((error) => {
    console.error(`[gpui-package] ERROR: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  });
}
