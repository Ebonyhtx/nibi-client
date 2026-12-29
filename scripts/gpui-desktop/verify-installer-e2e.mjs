#!/usr/bin/env node
/**
 * NIBI Desktop (GPUI) W4-03 自动化安装包端到端验收脚本。
 *
 * 零第三方依赖（仅使用 Node 内置模块与 `./package-helpers.mjs`）：
 * - Windows (`--os windows --installer <*-setup.exe>` 或 `--dist <distDir>`):
 *   1. 在隔离临时目录执行静默安装 `<installer> /S /D=<instDir>`，校验二进制、内核、许可、
 *      `.nibi-install-manifest`、`Uninstall.exe`、开始菜单/桌面快捷方式及 HKCU 注册表项；
 *   2. 删除桌面快捷方式并写入 `<instDir>\user-preserve.txt`，再次执行静默覆盖升级，
 *      校验桌面快捷方式不被重建、开始菜单快捷方式仍在、`user-preserve.txt` 完好；
 *   3. 将 `Uninstall.exe` 复制到临时运行目录并执行同步静默卸载 `<runner> /S _?=<instDir>`
 *      （确保 `_?=` 同步等待且 NSIS 可正常删除 `<instDir>\Uninstall.exe`），校验所有受管文件、
 *      清单、卸载器、快捷方式与 HKCU 注册表全部清除，同时 `<instDir>\user-preserve.txt`
 *      与 `%USERPROFILE%\.nibi\v2` 测试夹具完好保留；最后清理临时目录与测试夹具。
 * - Linux (`--os linux --dist <distDir> [--dpkg-e2e]`):
 *   1. 静态检查 `.deb`（`dpkg-deb -f Depends` 无 `curl`）、`.rpm`（`rpm -qpR` 无 `curl`、
 *      `rpm -qlp` 含二进制与 `.desktop`）、`.pkg.tar.zst`（`tar --zstd -tf` 含二进制与 `.PKGINFO`
 *      且 `.PKGINFO` 无 `depend = curl`），全部拒绝遗留 `node`/`node.exe`/`*.cjs`；
 *   2. 传入 `--dpkg-e2e` 时执行真实 `sudo dpkg -i` 安装、二次 `sudo dpkg -i` 覆盖升级与
 *      `sudo dpkg -r` 干净卸载校验。
 */

import { spawnSync } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmdirSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  WINDOWS_INSTALL_MANIFEST_NAME,
  resolveProductIdentity,
} from "./package-helpers.mjs";

const FORBIDDEN_NODE_NAMES = new Set(["node", "node.exe"]);

/** 规范化并校验用于 NSIS `/D=` 或 `_?=` 的绝对 Windows 路径。 */
export function normalizeWindowsNsisDir(dirPath) {
  if (typeof dirPath !== "string" || !dirPath.trim()) {
    throw new Error("NSIS directory path must be a non-empty string");
  }
  const trimmed = dirPath.trim();
  if (trimmed.includes('"')) {
    throw new Error(`NSIS directory path must not contain double quotes: ${trimmed}`);
  }
  const normalized = trimmed.replaceAll("/", "\\");
  if (!/^[A-Za-z]:\\/u.test(normalized)) {
    throw new Error(`NSIS directory path must be an absolute Windows drive path: ${trimmed}`);
  }
  return normalized.length > 3 ? normalized.replace(/\\+$/u, "") : normalized;
}

/** 构造 NSIS 静默安装命令（`/D=` 必须位于最后且不加引号）。 */
export function buildNsisSilentInstallCommand(installerPath, instDir) {
  if (!installerPath || !String(installerPath).trim()) {
    throw new Error("installerPath is required");
  }
  const cleanDir = normalizeWindowsNsisDir(instDir);
  return {
    command: String(installerPath),
    args: ["/S", `/D=${cleanDir}`],
    windowsVerbatimArguments: /\s/u.test(cleanDir),
  };
}

/** 构造 NSIS 同步静默卸载命令（`_?=` 必须位于最后且不加引号）。 */
export function buildNsisSilentUninstallCommand(uninstallerPath, instDir) {
  if (!uninstallerPath || !String(uninstallerPath).trim()) {
    throw new Error("uninstallerPath is required");
  }
  const cleanDir = normalizeWindowsNsisDir(instDir);
  return {
    command: String(uninstallerPath),
    args: ["/S", `_?=${cleanDir}`],
    windowsVerbatimArguments: /\s/u.test(cleanDir),
  };
}

export function assertNoCurlInDebDepends(dependsText) {
  if (/(?:^|[\s,])curl(?:[\s,(]|$)/iu.test(String(dependsText ?? ""))) {
    throw new Error(`.deb Depends must not include curl: ${String(dependsText).trim()}`);
  }
}

export function assertNoCurlInRpmRequires(requiresText) {
  if (/^\s*curl(?:\s|$|[<>=])/imu.test(String(requiresText ?? ""))) {
    throw new Error(`.rpm Requires must not include curl:\n${String(requiresText).trim()}`);
  }
}

export function assertNoCurlInPacmanPkginfo(pkginfoText) {
  if (/^\s*depend\s*=\s*curl(?:\s|$|[<>=])/imu.test(String(pkginfoText ?? ""))) {
    throw new Error(`.PKGINFO must not include depend = curl`);
  }
}

export function assertNoForbiddenNodeInListing(listingText, label = "package") {
  for (const rawLine of String(listingText ?? "").split(/\r?\n/u)) {
    const trimmed = rawLine.trim();
    if (!trimmed) continue;
    // Handle `dpkg-deb --contents` / `tar -tvf` lines (`... path -> target`) or plain paths.
    const pathPart = trimmed.split(/\s+->\s+/u)[0].split(/\s+/u).pop() ?? "";
    const leaf = pathPart.replace(/\/+$/u, "").split(/[/\\]/u).pop()?.toLowerCase() ?? "";
    if (FORBIDDEN_NODE_NAMES.has(leaf) || leaf.endsWith(".cjs")) {
      throw new Error(`${label} listing contains forbidden Node/CJS file: ${pathPart}`);
    }
  }
}

export function assertLinuxPackageListing(listingText, packageName, formatLabel) {
  const text = String(listingText ?? "");
  const requiredSubstrings = [
    `opt/${packageName}/nibi-desktop-gpui`,
    `opt/${packageName}/resources/rust-kernel/nibi-rs`,
    `opt/${packageName}/LICENSE`,
    `opt/${packageName}/THIRD-PARTY-NOTICES.txt`,
    `usr/bin/${packageName}`,
    `usr/share/applications/${packageName}.desktop`,
    `usr/share/icons/hicolor/512x512/apps/${packageName}.png`,
  ];
  for (const expected of requiredSubstrings) {
    if (!text.includes(expected)) {
      throw new Error(`${formatLabel} package listing missing required path: ${expected}`);
    }
  }
  assertNoForbiddenNodeInListing(text, formatLabel);
}

export function assertWindowsInstallManifest(manifestText) {
  const lines = String(manifestText ?? "")
    .split(/\r?\n/u)
    .map((line) => line.trim())
    .filter(Boolean);
  const required = [
    "nibi-desktop-gpui.exe",
    "resources\\rust-kernel\\nibi-rs.exe",
    "resources\\rust-kernel\\LICENSE",
    "resources\\rust-kernel\\THIRD-PARTY-NOTICES.txt",
    "LICENSE",
    "THIRD-PARTY-NOTICES.txt",
  ];
  for (const req of required) {
    if (!lines.includes(req)) {
      throw new Error(`${WINDOWS_INSTALL_MANIFEST_NAME} missing required entry: ${req}`);
    }
  }
  if (lines.includes(WINDOWS_INSTALL_MANIFEST_NAME)) {
    throw new Error(`${WINDOWS_INSTALL_MANIFEST_NAME} must not list itself`);
  }
  for (const entry of lines) {
    if (entry.includes("/") || entry.includes("..") || entry.includes(":")) {
      throw new Error(`${WINDOWS_INSTALL_MANIFEST_NAME} contains unsafe path: ${entry}`);
    }
    const leaf = entry.split("\\").pop()?.toLowerCase() ?? "";
    if (FORBIDDEN_NODE_NAMES.has(leaf) || leaf.endsWith(".cjs")) {
      throw new Error(`${WINDOWS_INSTALL_MANIFEST_NAME} contains forbidden Node/CJS entry: ${entry}`);
    }
  }
  return lines;
}

export function resolveWindowsInstallerFromDist(distDir) {
  if (!existsSync(distDir)) {
    throw new Error(`Windows dist directory not found: ${distDir}`);
  }
  const candidates = readdirSync(distDir)
    .filter((name) => /-setup\.exe$/iu.test(name))
    .sort();
  if (candidates.length === 0) {
    throw new Error(`No *-setup.exe installer found in ${distDir}`);
  }
  if (candidates.length > 1) {
    throw new Error(`Multiple *-setup.exe installers found in ${distDir}: ${candidates.join(", ")}`);
  }
  return join(distDir, candidates[0]);
}

export function resolveLinuxArtifactsFromDist(distDir) {
  if (!existsSync(distDir)) {
    throw new Error(`Linux dist directory not found: ${distDir}`);
  }
  const files = readdirSync(distDir).sort();
  const pickSingle = (suffix) => {
    const matches = files.filter((name) => name.endsWith(suffix));
    if (matches.length === 0) {
      throw new Error(`Missing required Linux package (*${suffix}) in ${distDir}`);
    }
    if (matches.length > 1) {
      throw new Error(`Ambiguous Linux packages (*${suffix}) in ${distDir}: ${matches.join(", ")}`);
    }
    return join(distDir, matches[0]);
  };
  return {
    deb: pickSingle(".deb"),
    rpm: pickSingle(".rpm"),
    pacman: pickSingle(".pkg.tar.zst"),
  };
}

function runOrThrow(spawnFn, cmd, args, options = {}) {
  const res = spawnFn(cmd, args, { encoding: "utf8", ...options });
  if (res.error) {
    throw new Error(`Command failed to spawn (${cmd} ${args.join(" ")}): ${res.error.message}`);
  }
  if (res.status !== 0) {
    throw new Error(
      `Command failed with exit code ${res.status} (${cmd} ${args.join(" ")}):\n${(res.stderr || res.stdout || "").trim()}`,
    );
  }
  return res;
}

function pathExistsNoFollow(targetPath) {
  try {
    lstatSync(targetPath);
    return true;
  } catch {
    return false;
  }
}

function assertFileNonEmpty(filePath, label = filePath) {
  if (!existsSync(filePath)) {
    throw new Error(`Expected file to exist: ${label} (${filePath})`);
  }
  if (statSync(filePath).size === 0) {
    throw new Error(`Expected file to be non-empty: ${label} (${filePath})`);
  }
}

function resolveWindowsShellFolders(env = process.env, spawnFn = spawnSync) {
  const userHome = env.USERPROFILE || homedir();
  const fallbackDesktop = join(userHome, "Desktop");
  const fallbackStartMenu = join(
    env.APPDATA || join(userHome, "AppData", "Roaming"),
    "Microsoft",
    "Windows",
    "Start Menu",
    "Programs",
  );
  const ps = spawnFn(
    "powershell.exe",
    [
      "-NoProfile",
      "-NonInteractive",
      "-Command",
      "[Console]::WriteLine([Environment]::GetFolderPath('DesktopDirectory')); [Console]::WriteLine([Environment]::GetFolderPath('Programs'))",
    ],
    { encoding: "utf8", timeout: 15_000 },
  );
  if (ps.status === 0 && ps.stdout) {
    const lines = ps.stdout
      .split(/\r?\n/u)
      .map((l) => l.trim())
      .filter(Boolean);
    if (lines.length >= 2) {
      return { desktopDir: lines[0], startMenuDir: lines[1], userHome };
    }
  }
  return { desktopDir: fallbackDesktop, startMenuDir: fallbackStartMenu, userHome };
}

function regQuery(keyPath, spawnFn = spawnSync) {
  return spawnFn("reg.exe", ["query", keyPath], { encoding: "utf8", timeout: 15_000 });
}

function assertRegKeyExists(keyPath, spawnFn = spawnSync) {
  const res = regQuery(keyPath, spawnFn);
  if (res.status !== 0) {
    throw new Error(`Expected HKCU registry key to exist: ${keyPath}`);
  }
  return res.stdout ?? "";
}

function assertRegKeyAbsent(keyPath, spawnFn = spawnSync) {
  const res = regQuery(keyPath, spawnFn);
  if (res.status === 0) {
    throw new Error(`Expected HKCU registry key to be deleted: ${keyPath}`);
  }
}

export function runWindowsInstallerE2e({
  installerPath,
  productName,
  aumid,
  env = process.env,
  spawnFn = spawnSync,
}) {
  if (!existsSync(installerPath)) {
    throw new Error(`Windows installer not found: ${installerPath}`);
  }
  const identity = resolveProductIdentity(env);
  const effectiveProduct = productName ?? identity.productName;
  const effectiveAumid = aumid ?? identity.aumid;

  const { desktopDir, startMenuDir, userHome } = resolveWindowsShellFolders(env, spawnFn);
  const desktopLnk = join(desktopDir, `${effectiveProduct}.lnk`);
  const startMenuLnk = join(startMenuDir, `${effectiveProduct}.lnk`);

  let baseTmp = tmpdir();
  try {
    baseTmp = realpathSync(baseTmp);
  } catch {
    // Fallback to raw tmpdir if canonical resolution fails.
  }
  const workRoot = mkdtempSync(join(baseTmp, "nibi-e2e-"));
  const instDir = normalizeWindowsNsisDir(join(workRoot, "inst"));
  const runnerDir = join(workRoot, "uninst-runner");
  mkdirSync(runnerDir, { recursive: true });

  // Preserve/restore isolated canary fixture in %USERPROFILE%\.nibi\v2.
  const nibiRoot = join(userHome, ".nibi");
  const nibiV2Dir = join(nibiRoot, "v2");
  const hadNibiRoot = existsSync(nibiRoot);
  const hadNibiV2 = existsSync(nibiV2Dir);
  mkdirSync(nibiV2Dir, { recursive: true });
  const nibiCanaryPath = join(
    nibiV2Dir,
    `installer-e2e-canary-${process.pid}-${Date.now()}.txt`,
  );
  const nibiCanaryContent = "nibi-installer-e2e-user-data-preserve\n";
  writeFileSync(nibiCanaryPath, nibiCanaryContent, "utf8");

  const regSoftwareKey = `HKCU\\Software\\${effectiveProduct}`;
  const regProtocolKey = "HKCU\\Software\\Classes\\nibi";
  const regUninstallKey = `HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\${effectiveAumid}`;
  const regDirShellKey = "HKCU\\Software\\Classes\\Directory\\shell\\NIBI.OpenInNIBI";
  const regDriveShellKey = "HKCU\\Software\\Classes\\Drive\\shell\\NIBI.OpenInNIBI";

  let uninstallCompleted = false;

  try {
    // 1. Fresh silent install
    const installCmd = buildNsisSilentInstallCommand(installerPath, instDir);
    runOrThrow(spawnFn, installCmd.command, installCmd.args, {
      timeout: 180_000,
      windowsVerbatimArguments: installCmd.windowsVerbatimArguments,
    });

    const ownedFiles = [
      join(instDir, "nibi-desktop-gpui.exe"),
      join(instDir, "resources", "rust-kernel", "nibi-rs.exe"),
      join(instDir, "resources", "rust-kernel", "LICENSE"),
      join(instDir, "resources", "rust-kernel", "THIRD-PARTY-NOTICES.txt"),
      join(instDir, "LICENSE"),
      join(instDir, "THIRD-PARTY-NOTICES.txt"),
      join(instDir, WINDOWS_INSTALL_MANIFEST_NAME),
      join(instDir, "Uninstall.exe"),
    ];
    for (const file of ownedFiles) {
      assertFileNonEmpty(file);
    }
    assertWindowsInstallManifest(readFileSync(join(instDir, WINDOWS_INSTALL_MANIFEST_NAME), "utf8"));
    assertFileNonEmpty(startMenuLnk, "Start Menu shortcut");
    assertFileNonEmpty(desktopLnk, "Desktop shortcut");

    const softwareRegOut = assertRegKeyExists(regSoftwareKey, spawnFn);
    if (!softwareRegOut.toLowerCase().includes(instDir.toLowerCase())) {
      throw new Error(
        `HKCU\\Software\\${effectiveProduct} InstallDir did not match ${instDir}:\n${softwareRegOut}`,
      );
    }
    assertRegKeyExists(regProtocolKey, spawnFn);
    assertRegKeyExists(regUninstallKey, spawnFn);
    assertRegKeyExists(regDirShellKey, spawnFn);
    assertRegKeyExists(regDriveShellKey, spawnFn);
    if (readFileSync(nibiCanaryPath, "utf8") !== nibiCanaryContent) {
      throw new Error("User .nibi/v2 canary fixture changed during install");
    }
    console.log(`[installer-e2e] Windows fresh silent install verified -> ${instDir}`);

    // 2. Delete Desktop shortcut, write user-preserve.txt, silent upgrade
    rmSync(desktopLnk, { force: true });
    if (existsSync(desktopLnk)) {
      throw new Error(`Failed to remove Desktop shortcut before upgrade: ${desktopLnk}`);
    }
    const preservePath = join(instDir, "user-preserve.txt");
    const preserveContent = "keep-user-file-across-upgrade-and-uninstall\n";
    writeFileSync(preservePath, preserveContent, "utf8");

    runOrThrow(spawnFn, installCmd.command, installCmd.args, {
      timeout: 180_000,
      windowsVerbatimArguments: installCmd.windowsVerbatimArguments,
    });

    if (existsSync(desktopLnk)) {
      throw new Error(`Silent upgrade recreated deleted Desktop shortcut: ${desktopLnk}`);
    }
    assertFileNonEmpty(startMenuLnk, "Start Menu shortcut after upgrade");
    if (!existsSync(preservePath) || readFileSync(preservePath, "utf8") !== preserveContent) {
      throw new Error(`Silent upgrade clobbered user-preserve.txt: ${preservePath}`);
    }
    assertFileNonEmpty(join(instDir, "nibi-desktop-gpui.exe"));
    assertFileNonEmpty(join(instDir, "resources", "rust-kernel", "nibi-rs.exe"));
    assertWindowsInstallManifest(readFileSync(join(instDir, WINDOWS_INSTALL_MANIFEST_NAME), "utf8"));
    console.log("[installer-e2e] Windows silent upgrade verified (shortcut & user-preserve.txt respected)");

    // 3. Synchronous silent uninstall via temp runner copy so NSIS deletes <instDir>\Uninstall.exe
    const copiedUninstaller = join(runnerDir, "Uninstall.exe");
    copyFileSync(join(instDir, "Uninstall.exe"), copiedUninstaller);
    const uninstallCmd = buildNsisSilentUninstallCommand(copiedUninstaller, instDir);
    runOrThrow(spawnFn, uninstallCmd.command, uninstallCmd.args, {
      timeout: 180_000,
      windowsVerbatimArguments: uninstallCmd.windowsVerbatimArguments,
    });
    uninstallCompleted = true;

    for (const file of ownedFiles) {
      if (existsSync(file)) {
        throw new Error(`Owned file survived uninstall: ${file}`);
      }
    }
    if (existsSync(join(instDir, "resources"))) {
      throw new Error(`Owned resources directory survived uninstall: ${join(instDir, "resources")}`);
    }
    if (existsSync(startMenuLnk)) {
      throw new Error(`Start Menu shortcut survived uninstall: ${startMenuLnk}`);
    }
    if (existsSync(desktopLnk)) {
      throw new Error(`Desktop shortcut unexpectedly present after uninstall: ${desktopLnk}`);
    }
    assertRegKeyAbsent(regSoftwareKey, spawnFn);
    assertRegKeyAbsent(regProtocolKey, spawnFn);
    assertRegKeyAbsent(regUninstallKey, spawnFn);
    assertRegKeyAbsent(regDirShellKey, spawnFn);
    assertRegKeyAbsent(regDriveShellKey, spawnFn);

    if (!existsSync(preservePath) || readFileSync(preservePath, "utf8") !== preserveContent) {
      throw new Error(`Uninstall deleted or modified user-preserve.txt: ${preservePath}`);
    }
    if (!existsSync(nibiCanaryPath) || readFileSync(nibiCanaryPath, "utf8") !== nibiCanaryContent) {
      throw new Error(`Uninstall deleted or modified ~/.nibi/v2 canary: ${nibiCanaryPath}`);
    }
    console.log("[installer-e2e] Windows silent uninstall verified (owned files/registry removed, user files preserved)");
  } finally {
    // Best-effort uninstall if an earlier assertion failed after install.
    if (!uninstallCompleted && existsSync(join(instDir, "Uninstall.exe"))) {
      try {
        const fallbackRunner = join(runnerDir, "Uninstall-cleanup.exe");
        copyFileSync(join(instDir, "Uninstall.exe"), fallbackRunner);
        const cleanupCmd = buildNsisSilentUninstallCommand(fallbackRunner, instDir);
        spawnFn(cleanupCmd.command, cleanupCmd.args, {
          encoding: "utf8",
          timeout: 120_000,
          windowsVerbatimArguments: cleanupCmd.windowsVerbatimArguments,
        });
      } catch {
        // Ignore best-effort cleanup errors.
      }
    }
    try {
      rmSync(workRoot, { recursive: true, force: true });
    } catch {
      // Ignore transient lock on temp work dir.
    }
    try {
      rmSync(nibiCanaryPath, { force: true });
      if (!hadNibiV2) rmdirSync(nibiV2Dir);
      if (!hadNibiRoot) rmdirSync(nibiRoot);
    } catch {
      // Never delete non-empty user ~/.nibi directories.
    }
  }
}

export function runLinuxInstallerE2e({
  distDir,
  dpkgE2e = false,
  packageName = null,
  spawnFn = spawnSync,
}) {
  const { deb, rpm, pacman } = resolveLinuxArtifactsFromDist(distDir);

  // 1. Verify .deb metadata & contents
  const debPkgName = runOrThrow(spawnFn, "dpkg-deb", ["-f", deb, "Package"]).stdout.trim();
  if (!debPkgName) {
    throw new Error(`dpkg-deb returned empty Package name for ${deb}`);
  }
  const effectivePkg = packageName ?? debPkgName;
  if (effectivePkg !== debPkgName) {
    throw new Error(`Expected .deb Package=${effectivePkg}, got ${debPkgName}`);
  }
  const debDepends = runOrThrow(spawnFn, "dpkg-deb", ["-f", deb, "Depends"]).stdout;
  assertNoCurlInDebDepends(debDepends);
  const debContents = runOrThrow(spawnFn, "dpkg-deb", ["--contents", deb]).stdout;
  assertLinuxPackageListing(debContents, effectivePkg, "deb");
  console.log(`[installer-e2e] .deb verified (${basename(deb)}, pkg=${effectivePkg}, zero curl)`);

  // 2. Verify .rpm metadata & contents
  const rpmRequires = runOrThrow(spawnFn, "rpm", ["-qpR", rpm]).stdout;
  assertNoCurlInRpmRequires(rpmRequires);
  const rpmListing = runOrThrow(spawnFn, "rpm", ["-qlp", rpm]).stdout;
  assertLinuxPackageListing(rpmListing, effectivePkg, "rpm");
  console.log(`[installer-e2e] .rpm verified (${basename(rpm)}, zero curl)`);

  // 3. Verify .pkg.tar.zst contents & .PKGINFO
  const pacmanListing = runOrThrow(spawnFn, "tar", ["--zstd", "-tf", pacman]).stdout;
  if (!pacmanListing.split(/\r?\n/u).some((line) => line.trim() === ".PKGINFO")) {
    throw new Error(`.pkg.tar.zst missing .PKGINFO: ${pacman}`);
  }
  assertLinuxPackageListing(pacmanListing, effectivePkg, "pacman");
  const pkginfo = runOrThrow(spawnFn, "tar", ["--zstd", "-xOf", pacman, ".PKGINFO"]).stdout;
  assertNoCurlInPacmanPkginfo(pkginfo);
  console.log(`[installer-e2e] .pkg.tar.zst verified (${basename(pacman)}, zero curl)`);

  if (!dpkgE2e) {
    return { packageName: effectivePkg, deb, rpm, pacman, dpkgE2e: false };
  }

  // 4. Real dpkg install -> upgrade -> remove lifecycle
  const useSudo = typeof process.getuid === "function" ? process.getuid() !== 0 : true;
  const runDpkg = (dpkgArgs) =>
    useSudo
      ? runOrThrow(spawnFn, "sudo", ["dpkg", ...dpkgArgs], { timeout: 120_000 })
      : runOrThrow(spawnFn, "dpkg", dpkgArgs, { timeout: 120_000 });

  const optDir = `/opt/${effectivePkg}`;
  const usrBinLink = `/usr/bin/${effectivePkg}`;
  const desktopFile = `/usr/share/applications/${effectivePkg}.desktop`;
  const verifyInstalledLayout = () => {
    assertFileNonEmpty(`${optDir}/nibi-desktop-gpui`, "installed GPUI binary");
    assertFileNonEmpty(`${optDir}/resources/rust-kernel/nibi-rs`, "installed Rust kernel");
    assertFileNonEmpty(`${optDir}/LICENSE`, "installed top-level LICENSE");
    assertFileNonEmpty(`${optDir}/THIRD-PARTY-NOTICES.txt`, "installed THIRD-PARTY-NOTICES.txt");
    assertFileNonEmpty(usrBinLink, "/usr/bin symlink target");
    assertFileNonEmpty(desktopFile, "desktop entry");
    const pkgType = readFileSync(`${optDir}/resources/package-type`, "utf8").trim();
    if (pkgType !== "deb") {
      throw new Error(`Expected package-type=deb, got ${JSON.stringify(pkgType)}`);
    }
  };

  let installed = false;
  try {
    runDpkg(["-i", deb]);
    installed = true;
    verifyInstalledLayout();
    console.log(`[installer-e2e] dpkg install verified -> ${optDir}`);

    // Re-install (upgrade)
    runDpkg(["-i", deb]);
    verifyInstalledLayout();
    console.log(`[installer-e2e] dpkg upgrade re-install verified -> ${optDir}`);

    // Clean remove
    runDpkg(["-r", effectivePkg]);
    installed = false;
    if (pathExistsNoFollow(optDir)) {
      throw new Error(`Expected ${optDir} to be cleanly removed by dpkg -r`);
    }
    if (pathExistsNoFollow(usrBinLink)) {
      throw new Error(`Expected ${usrBinLink} to be cleanly removed by dpkg -r`);
    }
    if (pathExistsNoFollow(desktopFile)) {
      throw new Error(`Expected ${desktopFile} to be cleanly removed by dpkg -r`);
    }
    console.log(`[installer-e2e] dpkg clean removal verified (${optDir} and ${usrBinLink} absent)`);
  } finally {
    if (installed) {
      try {
        if (useSudo) {
          spawnFn("sudo", ["dpkg", "-r", effectivePkg], { encoding: "utf8", timeout: 60_000 });
        } else {
          spawnFn("dpkg", ["-r", effectivePkg], { encoding: "utf8", timeout: 60_000 });
        }
      } catch {
        // Ignore best-effort cleanup error.
      }
    }
  }

  return { packageName: effectivePkg, deb, rpm, pacman, dpkgE2e: true };
}

export function parseCliArgs(argv) {
  const opts = {
    os: process.platform === "win32" ? "windows" : "linux",
    installer: null,
    dist: null,
    dpkgE2e: false,
    productName: null,
    aumid: null,
    packageName: null,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const next = argv[i + 1];
    if (arg === "--os" && next) {
      opts.os = next.trim().toLowerCase();
      i += 1;
    } else if (arg === "--installer" && next) {
      opts.installer = resolve(next);
      i += 1;
    } else if (arg === "--dist" && next) {
      opts.dist = resolve(next);
      i += 1;
    } else if (arg === "--dpkg-e2e") {
      opts.dpkgE2e = true;
    } else if (arg === "--product-name" && next) {
      opts.productName = next;
      i += 1;
    } else if (arg === "--aumid" && next) {
      opts.aumid = next;
      i += 1;
    } else if (arg === "--package-name" && next) {
      opts.packageName = next;
      i += 1;
    } else {
      throw new Error(`Unknown or incomplete argument: ${arg}`);
    }
  }
  if (opts.os === "win32") opts.os = "windows";
  if (opts.os !== "windows" && opts.os !== "linux") {
    throw new Error(`Unsupported --os: ${opts.os} (expected windows|linux)`);
  }
  if (opts.os === "linux" && !opts.dist) {
    throw new Error("--os linux requires --dist <distDir>");
  }
  if (opts.os === "windows" && !opts.installer && !opts.dist) {
    throw new Error("--os windows requires --installer <*-setup.exe> or --dist <distDir>");
  }
  return opts;
}

function main() {
  const opts = parseCliArgs(process.argv.slice(2));
  if (opts.os === "windows") {
    const installerPath = opts.installer ?? resolveWindowsInstallerFromDist(opts.dist);
    runWindowsInstallerE2e({
      installerPath,
      productName: opts.productName ?? undefined,
      aumid: opts.aumid ?? undefined,
    });
    return;
  }
  runLinuxInstallerE2e({
    distDir: opts.dist,
    dpkgE2e: opts.dpkgE2e,
    packageName: opts.packageName,
  });
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (error) {
    console.error(
      `[installer-e2e] ERROR: ${error instanceof Error ? error.message : String(error)}`,
    );
    process.exit(1);
  }
}
