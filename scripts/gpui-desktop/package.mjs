#!/usr/bin/env node
/**
 * NIBI Desktop (GPUI) 暂存、安装包构建与更新清单生成脚本（W2-11）。
 *
 * 零第三方依赖（仅使用 Node 内置模块），覆盖：
 * 1. 暂存 `nibi-desktop-gpui[.exe]`、`resources/rust-kernel/nibi-rs[.exe]`（已内置纯 Rust `RustWorkflowEngine` 与 `nibi-rs serve` 零 Node 网关/Folio Desk Web UI）、`LICENSE`、
 *    `THIRD-PARTY-NOTICES.txt` 与可选遗留 JS/TS DWF 兼容包 `resources/nibi/nibi.cjs`（仅在显式配置 `NIBI_DWF_ENGINE_CMD` 或外部工具链时需要）；
 * 2. Windows 写入 `.nibi-install-manifest`（相对反斜杠 CRLF 路径，不含自身）并调用 `makensis`（可用时）
 *    生成 NSIS 安装包，支持可选 `NIBI_WINDOWS_SIGN_SCRIPT` 签名钩子（默认 unsigned beta）；
 * 3. Linux 按目标格式（`deb` / `pacman` / `appimage` / `rpm`）写入 `resources/package-type` 标记、
 *    桌面 entry 与图标，调用本机可用打包工具（`dpkg-deb`、`bsdtar`/`tar`+`zstd`、`appimagetool`、`rpmbuild`）；
 * 4. 从根目录 `CHANGELOG.md` 提取当前版本说明并生成含 `releaseNotesByLocale`、`sha512`（base64）与
 *    `size` 的 `latest.yml`（Linux 同时兼容 `latest-linux.yml`）及 `SHA256SUMS.txt`。
 */

import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  DEFAULT_REPO_ROOT,
  WINDOWS_INSTALL_MANIFEST_NAME,
  computeDirectorySizeBytes,
  computeFileHashes,
  copyDirRecursive,
  extractChangelogReleaseNotes,
  generateWindowsInstallManifest,
  hasCommand,
  renderTemplate,
  renderUpdateManifestYaml,
  resolveProductIdentity,
  resolveProductVersion,
} from "./package-helpers.mjs";
import {
  SBOM_FILENAME,
  buildGpuiThirdPartyNotices,
  generateGpuiCycloneDxSbom,
  verifyGpuiReleaseCompliance,
} from "./compliance.mjs";

export {
  DEFAULT_REPO_ROOT,
  SBOM_FILENAME,
  WINDOWS_INSTALL_MANIFEST_NAME,
  buildGpuiThirdPartyNotices,
  computeFileHashes,
  extractChangelogReleaseNotes,
  generateGpuiCycloneDxSbom,
  generateWindowsInstallManifest,
  renderUpdateManifestYaml,
  resolveProductIdentity,
  resolveProductVersion,
  verifyGpuiReleaseCompliance,
};

export function resolveGpuiIconPath(repoRoot = DEFAULT_REPO_ROOT, ext = "png") {
  const gpuiIcon = join(repoRoot, "apps", "nibi-desktop-gpui", "assets", `icon.${ext}`);
  if (existsSync(gpuiIcon)) {
    return gpuiIcon;
  }
  return join(repoRoot, "packages", "desktop", "build", `icon.${ext}`);
}

/**
 * 暂存 GPUI 发行目录（含顶层与随包内核 LICENSE / THIRD-PARTY-NOTICES.txt 及可选 nibi.cjs）。
 */
export function stageGpuiBundle({
  repoRoot = DEFAULT_REPO_ROOT,
  os,
  version,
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
  const rootLicenseSrc = join(repoRoot, "LICENSE");
  const noticesSrc = join(repoRoot, "kernel", "vendor", "THIRD-PARTY-NOTICES.txt");
  if (!existsSync(licenseSrc)) {
    throw new Error(`Kernel LICENSE missing: ${licenseSrc}`);
  }
  if (!existsSync(noticesSrc)) {
    throw new Error(`Kernel THIRD-PARTY-NOTICES.txt missing: ${noticesSrc}`);
  }
  copyFileSync(licenseSrc, join(kernelDir, "LICENSE"));
  copyFileSync(noticesSrc, join(kernelDir, "THIRD-PARTY-NOTICES.txt"));

  // W4-05：在生成 Windows 所有权清单前写入顶层 LICENSE 与统一 THIRD-PARTY-NOTICES.txt。
  const effectiveVersion = version ?? resolveProductVersion(repoRoot, {});
  copyFileSync(existsSync(rootLicenseSrc) ? rootLicenseSrc : licenseSrc, join(stageDir, "LICENSE"));
  writeFileSync(
    join(stageDir, "THIRD-PARTY-NOTICES.txt"),
    buildGpuiThirdPartyNotices({ repoRoot, version: effectiveVersion }),
    "utf8",
  );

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
  const iconSrc = resolveGpuiIconPath(repoRoot, "png");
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
  const iconSrc = resolveGpuiIconPath(repoRoot, "png");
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
        ["--zstd", "--owner=0", "--group=0", "-cf", outFile, "-C", workDir, ...archiveMembers],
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
  const iconSrc = resolveGpuiIconPath(repoRoot, "png");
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
  const iconSrc = resolveGpuiIconPath(repoRoot, "png");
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
  const rpmArchDir = join(
    rpmRoot,
    "RPMS",
    arch === "aarch64" || arch === "arm64" ? "aarch64" : "x86_64",
  );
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
  const iconPath = resolveGpuiIconPath(repoRoot, "ico");
  const outFile = join(
    outputDir,
    `${identity.productName.replaceAll(" ", "-")}-${version}-windows-${arch}${identity.artifactEnvSuffix}-setup.exe`,
  );

  // W4-04：两段式 Authenticode 签名与验签钩子（预收入阶段默认 unsigned beta）。
  const signScript = env.NIBI_WINDOWS_SIGN_SCRIPT?.trim();
  const verifyScript = env.NIBI_WINDOWS_SIGN_VERIFY_SCRIPT?.trim();
  const runHook = (script, label, target) => {
    const res = /\.(?:m?js)$/iu.test(script)
      ? spawnSync(process.execPath, [script, target], { encoding: "utf8", env })
      : spawnSync(script, [target], { encoding: "utf8", env });
    if (res.status !== 0) {
      throw new Error(`${label} failed: ${res.stderr || res.stdout || res.error?.message || "unknown error"}`);
    }
  };
  const signAndVerify = (label, target) => {
    if (signScript && existsSync(signScript)) runHook(signScript, `${label} signing`, target);
    if (verifyScript && existsSync(verifyScript)) {
      runHook(verifyScript, `${label} signature verification`, target);
    }
  };
  signAndVerify("Windows app binary", join(stageDir, "nibi-desktop-gpui.exe"));
  signAndVerify("Windows kernel binary", join(stageDir, "resources", "rust-kernel", "nibi-rs.exe"));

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
  if (existsSync(iconPath)) args.push(`${def}NIBI_ICON_PATH=${iconPath}`);
  args.push(nsiPath);

  const res = /\.(?:m?js)$/iu.test(makensisBin)
    ? spawnSync(process.execPath, [makensisBin, ...args], { encoding: "utf8" })
    : spawnSync(makensisBin, args, { encoding: "utf8" });
  if (res.status !== 0) {
    throw new Error(`makensis failed: ${res.stderr || res.stdout || res.error?.message || "unknown error"}`);
  }
  signAndVerify("Windows installer", outFile);
  return { skipped: false, artifactPath: outFile };
}

export function writeReleaseManifestsAndChecksums({
  repoRoot = DEFAULT_REPO_ROOT,
  outputDir,
  version,
  os,
  artifactPaths,
  checksumExtraPaths = [],
  cdnBaseUrl = "",
}) {
  const checksumLines = [];
  const checksumSeen = new Set();
  const manifestFiles = [];
  const appendChecksum = (filePath) => {
    const fileName = filePath.split(/[/\\]/u).pop();
    const hashes = computeFileHashes(filePath);
    if (!checksumSeen.has(fileName)) {
      checksumSeen.add(fileName);
      checksumLines.push(`${hashes.sha256Hex}  ${fileName}`);
    }
    return { fileName, ...hashes };
  };

  for (const artifactPath of artifactPaths) {
    const { fileName, sha512Base64, size } = appendChecksum(artifactPath);
    const url = cdnBaseUrl ? `${cdnBaseUrl.replace(/\/+$/u, "")}/${fileName}` : fileName;
    manifestFiles.push({ url, sha512: sha512Base64, size });
  }
  for (const extraPath of checksumExtraPaths) {
    appendChecksum(extraPath);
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
    if (os === "linux") writeFileSync(join(outputDir, "latest-linux.yml"), yaml, "utf8");
  }

  return { sumsPath, manifestPath, manifestFiles };
}

function parseCliArgs(argv) {
  const opts = {
    os:
      process.platform === "win32" ? "windows" : process.platform === "darwin" ? "macos" : "linux",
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
      opts.formats = next
        .split(",")
        .map((s) => s.trim().toLowerCase())
        .filter(Boolean);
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
    opts.kernelPath ?? join(DEFAULT_REPO_ROOT, "kernel", "target", "release", `nibi-rs${exeExt}`);
  const dwfBundlePath = opts.dwfBundlePath;
  if (dwfBundlePath && !existsSync(dwfBundlePath)) {
    throw new Error(`Explicit legacy DWF bundle not found: ${dwfBundlePath}`);
  }

  mkdirSync(opts.outputDir, { recursive: true });
  const stageDir = join(opts.outputDir, `stage-${opts.os}-${opts.arch}`);
  stageGpuiBundle({
    repoRoot: DEFAULT_REPO_ROOT,
    os: opts.os,
    version,
    binaryPath,
    kernelPath,
    dwfBundlePath: dwfBundlePath ?? null,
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

  const sbomPath = join(opts.outputDir, SBOM_FILENAME);
  const sbom = generateGpuiCycloneDxSbom({ repoRoot: DEFAULT_REPO_ROOT, version });
  writeFileSync(sbomPath, `${JSON.stringify(sbom, null, 2)}\n`, "utf8");
  console.log(`[gpui-package] sbom -> ${sbomPath}`);

  const { sumsPath, manifestPath } = writeReleaseManifestsAndChecksums({
    repoRoot: DEFAULT_REPO_ROOT,
    outputDir: opts.outputDir,
    version,
    os: opts.os,
    artifactPaths: artifacts,
    checksumExtraPaths: [sbomPath],
    cdnBaseUrl: opts.cdnBaseUrl,
  });
  console.log(`[gpui-package] checksums -> ${sumsPath}`);
  if (manifestPath) console.log(`[gpui-package] manifest -> ${manifestPath}`);

  const compliance = verifyGpuiReleaseCompliance({
    repoRoot: DEFAULT_REPO_ROOT,
    stageDir,
    distDir: opts.outputDir,
    os: opts.os,
    version,
    requireArtifacts: artifacts.length > 0,
    allowLegacyNodeBundle: Boolean(dwfBundlePath),
  });
  if (!compliance.ok) {
    throw new Error(`Compliance gate failed:\n- ${compliance.violations.join("\n- ")}`);
  }
  console.log(`[gpui-package] compliance verified (v${compliance.version})`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((error) => {
    console.error(
      `[gpui-package] ERROR: ${error instanceof Error ? error.message : String(error)}`,
    );
    process.exit(1);
  });
}
