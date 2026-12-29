import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  assertLinuxPackageListing,
  assertNoCurlInDebDepends,
  assertNoCurlInPacmanPkginfo,
  assertNoCurlInRpmRequires,
  assertNoForbiddenNodeInListing,
  assertWindowsInstallManifest,
  buildNsisSilentInstallCommand,
  buildNsisSilentUninstallCommand,
  normalizeWindowsNsisDir,
  parseCliArgs,
  resolveLinuxArtifactsFromDist,
  resolveWindowsInstallerFromDist,
  runLinuxInstallerE2e,
} from "./verify-installer-e2e.mjs";

test("parseCliArgs validates Windows and Linux options and fails closed", () => {
  const winInst = parseCliArgs(["--os", "windows", "--installer", "./NIBI-setup.exe"]);
  assert.equal(winInst.os, "windows");
  assert.ok(winInst.installer.endsWith("NIBI-setup.exe"));

  const winDist = parseCliArgs(["--os", "win32", "--dist", "./dist"]);
  assert.equal(winDist.os, "windows");
  assert.ok(winDist.dist.endsWith("dist"));

  const linux = parseCliArgs(["--os", "linux", "--dist", "./dist", "--dpkg-e2e"]);
  assert.equal(linux.os, "linux");
  assert.equal(linux.dpkgE2e, true);

  assert.throws(() => parseCliArgs(["--os", "linux"]), /requires --dist/u);
  assert.throws(() => parseCliArgs(["--os", "windows"]), /requires --installer/u);
  assert.throws(() => parseCliArgs(["--os", "macos", "--dist", "./dist"]), /Unsupported --os/u);
  assert.throws(() => parseCliArgs(["--bogus"]), /Unknown or incomplete argument/u);
});

test("NSIS silent install and synchronous uninstall commands keep /D= and _?= last and unquoted", () => {
  assert.equal(normalizeWindowsNsisDir("C:/Temp/nibi-e2e/inst/"), "C:\\Temp\\nibi-e2e\\inst");
  assert.throws(() => normalizeWindowsNsisDir("relative\\dir"), /absolute Windows drive path/u);
  assert.throws(() => normalizeWindowsNsisDir('C:\\Temp\\"bad"'), /double quotes/u);

  const install = buildNsisSilentInstallCommand("C:\\dist\\NIBI-4.3.0-setup.exe", "C:/Temp/e2e/inst/");
  assert.equal(install.command, "C:\\dist\\NIBI-4.3.0-setup.exe");
  assert.deepEqual(install.args, ["/S", "/D=C:\\Temp\\e2e\\inst"]);
  assert.equal(install.args[install.args.length - 1], "/D=C:\\Temp\\e2e\\inst");
  assert.ok(!install.args[install.args.length - 1].includes('"'));
  assert.equal(install.windowsVerbatimArguments, false);

  const installWithSpace = buildNsisSilentInstallCommand(
    "C:\\dist\\NIBI-setup.exe",
    "C:\\Temp Dir\\inst",
  );
  assert.equal(installWithSpace.args[1], "/D=C:\\Temp Dir\\inst");
  assert.equal(installWithSpace.windowsVerbatimArguments, true);

  const uninstall = buildNsisSilentUninstallCommand(
    "C:\\Temp\\runner\\Uninstall.exe",
    "C:/Temp/e2e/inst\\",
  );
  assert.equal(uninstall.command, "C:\\Temp\\runner\\Uninstall.exe");
  assert.deepEqual(uninstall.args, ["/S", "_?=C:\\Temp\\e2e\\inst"]);
  assert.equal(uninstall.args[uninstall.args.length - 1], "_?=C:\\Temp\\e2e\\inst");
  assert.ok(!uninstall.args[uninstall.args.length - 1].includes('"'));
});

test("Linux dependency assertions reject curl and pass clean zero-curl metadata", () => {
  assertNoCurlInDebDepends("libc6, libxcb1, libxkbcommon0, xdg-utils");
  assert.throws(
    () => assertNoCurlInDebDepends("libc6, xdg-utils, curl"),
    /must not include curl/u,
  );
  assert.throws(
    () => assertNoCurlInDebDepends("curl (>= 7.80), libc6"),
    /must not include curl/u,
  );

  assertNoCurlInRpmRequires("libxcb\nlibxkbcommon\nxdg-utils\n");
  assert.throws(
    () => assertNoCurlInRpmRequires("libxcb\ncurl\nxdg-utils\n"),
    /must not include curl/u,
  );
  assert.throws(
    () => assertNoCurlInRpmRequires("curl >= 7.68\n"),
    /must not include curl/u,
  );

  assertNoCurlInPacmanPkginfo("pkgname = nibi\ndepend = libxcb\ndepend = xdg-utils\n");
  assert.throws(
    () => assertNoCurlInPacmanPkginfo("pkgname = nibi\ndepend = curl\n"),
    /must not include depend = curl/u,
  );
});

test("Package listings and Windows install manifest assertions enforce completeness and zero-Node", () => {
  const validLinuxListing = [
    "/opt/nibi/nibi-desktop-gpui",
    "/opt/nibi/resources/rust-kernel/nibi-rs",
    "/opt/nibi/LICENSE",
    "/opt/nibi/THIRD-PARTY-NOTICES.txt",
    "/usr/bin/nibi",
    "/usr/share/applications/nibi.desktop",
    "/usr/share/icons/hicolor/512x512/apps/nibi.png",
  ].join("\n");
  assertLinuxPackageListing(validLinuxListing, "nibi", "rpm");

  assert.throws(
    () => assertLinuxPackageListing(validLinuxListing.replace("/usr/share/applications/nibi.desktop", ""), "nibi", "rpm"),
    /missing required path: usr\/share\/applications\/nibi\.desktop/u,
  );
  assert.throws(
    () => assertNoForbiddenNodeInListing(`${validLinuxListing}\n/opt/nibi/resources/nibi/nibi.cjs`, "deb"),
    /forbidden Node\/CJS file/u,
  );
  assert.throws(
    () => assertNoForbiddenNodeInListing("-rwxr-xr-x root/root 100 2026-12-30 ./opt/nibi/node", "deb"),
    /forbidden Node\/CJS file/u,
  );

  const validWinManifest = [
    "LICENSE",
    "THIRD-PARTY-NOTICES.txt",
    "nibi-desktop-gpui.exe",
    "resources\\rust-kernel\\LICENSE",
    "resources\\rust-kernel\\THIRD-PARTY-NOTICES.txt",
    "resources\\rust-kernel\\nibi-rs.exe",
  ].join("\r\n");
  assert.equal(assertWindowsInstallManifest(validWinManifest).length, 6);

  assert.throws(
    () => assertWindowsInstallManifest(`${validWinManifest}\r\n.nibi-install-manifest`),
    /must not list itself/u,
  );
  assert.throws(
    () => assertWindowsInstallManifest(`${validWinManifest}\r\nresources\\nibi\\nibi.cjs`),
    /forbidden Node\/CJS entry/u,
  );
  assert.throws(
    () => assertWindowsInstallManifest(`${validWinManifest}\r\n..\\outside.txt`),
    /unsafe path/u,
  );
});

test("dist artifact discovery and mocked Linux package verification pipeline", () => {
  const work = mkdtempSync(join(tmpdir(), "nibi-e2e-dist-test-"));
  try {
    writeFileSync(join(work, "NIBI-4.3.0-windows-x64-setup.exe"), "stub-setup", "utf8");
    assert.ok(resolveWindowsInstallerFromDist(work).endsWith("NIBI-4.3.0-windows-x64-setup.exe"));

    writeFileSync(join(work, "NIBI-4.3.0-linux-x64.deb"), "stub-deb", "utf8");
    writeFileSync(join(work, "NIBI-4.3.0-linux-x64.rpm"), "stub-rpm", "utf8");
    writeFileSync(join(work, "NIBI-4.3.0-linux-x64.pkg.tar.zst"), "stub-zst", "utf8");

    const artifacts = resolveLinuxArtifactsFromDist(work);
    assert.ok(artifacts.deb.endsWith(".deb"));
    assert.ok(artifacts.rpm.endsWith(".rpm"));
    assert.ok(artifacts.pacman.endsWith(".pkg.tar.zst"));

    const calls = [];
    const listing = [
      "/opt/nibi/nibi-desktop-gpui",
      "/opt/nibi/resources/rust-kernel/nibi-rs",
      "/opt/nibi/LICENSE",
      "/opt/nibi/THIRD-PARTY-NOTICES.txt",
      "/usr/bin/nibi",
      "/usr/share/applications/nibi.desktop",
      "/usr/share/icons/hicolor/512x512/apps/nibi.png",
    ].join("\n");

    const result = runLinuxInstallerE2e({
      distDir: work,
      dpkgE2e: false,
      spawnFn: (cmd, args) => {
        calls.push([cmd, ...args]);
        if (cmd === "dpkg-deb" && args[0] === "-f" && args[2] === "Package") {
          return { status: 0, stdout: "nibi\n", stderr: "" };
        }
        if (cmd === "dpkg-deb" && args[0] === "-f" && args[2] === "Depends") {
          return { status: 0, stdout: "libc6, libxcb1, xdg-utils\n", stderr: "" };
        }
        if (cmd === "dpkg-deb" && args[0] === "--contents") {
          return { status: 0, stdout: listing, stderr: "" };
        }
        if (cmd === "rpm" && args[0] === "-qpR") {
          return { status: 0, stdout: "libxcb\nxdg-utils\n", stderr: "" };
        }
        if (cmd === "rpm" && args[0] === "-qlp") {
          return { status: 0, stdout: listing, stderr: "" };
        }
        if (cmd === "tar" && args[1] === "-tf") {
          return {
            status: 0,
            stdout: `.PKGINFO\n${listing.replaceAll("\n/", "\n").replace(/^\//u, "")}`,
            stderr: "",
          };
        }
        if (cmd === "tar" && args[1] === "-xOf") {
          return { status: 0, stdout: "pkgname = nibi\ndepend = libxcb\ndepend = xdg-utils\n", stderr: "" };
        }
        throw new Error(`Unexpected command: ${cmd} ${args.join(" ")}`);
      },
    });
    assert.equal(result.packageName, "nibi");
    assert.equal(calls.length, 7);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});
