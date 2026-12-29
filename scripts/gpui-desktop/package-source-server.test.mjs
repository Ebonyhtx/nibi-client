import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { gunzipSync } from "node:zlib";
import { DEFAULT_REPO_ROOT, hasCommand } from "./package-helpers.mjs";
import {
  RELEASE_MANIFEST_FILENAME,
  buildUstarTarBuffer,
  normalizeTargetArch,
  normalizeTargetOs,
  packageSourceServer,
  parseCliArgs,
  parseUstarTarEntries,
  resolveSourceServerArchiveName,
  smokeSourceServerBinary,
  validateSourceServerManifest,
} from "./package-source-server.mjs";

const PACKAGER_SCRIPT = resolve(fileURLToPath(import.meta.url), "../package-source-server.mjs");

test("normalizeTargetOs, normalizeTargetArch, and archive naming", () => {
  assert.equal(normalizeTargetOs("linux"), "linux");
  assert.equal(normalizeTargetOs("win32"), "windows");
  assert.equal(normalizeTargetOs("darwin"), "macos");
  assert.throws(() => normalizeTargetOs("freebsd"), /Unsupported target OS/u);

  assert.equal(normalizeTargetArch("x86_64"), "x64");
  assert.equal(normalizeTargetArch("amd64"), "x64");
  assert.equal(normalizeTargetArch("aarch64"), "arm64");
  assert.throws(() => normalizeTargetArch("riscv64"), /Unsupported target arch/u);

  assert.equal(
    resolveSourceServerArchiveName({ os: "linux", arch: "x64" }),
    "nibi-rs-server-linux-x64.tar.gz",
  );
  assert.equal(
    resolveSourceServerArchiveName({ os: "win32", arch: "aarch64" }),
    "nibi-rs-server-windows-arm64.tar.gz",
  );
});

test("parseCliArgs parses flags and rejects unknown arguments", () => {
  const parsed = parseCliArgs([
    "--os",
    "linux",
    "--arch",
    "x64",
    "--kernel",
    "./fake/nibi-rs",
    "--out",
    "./dist-out",
    "--version",
    "4.3.0",
    "--smoke",
  ]);
  assert.equal(parsed.os, "linux");
  assert.equal(parsed.arch, "x64");
  assert.equal(parsed.version, "4.3.0");
  assert.equal(parsed.smoke, true);
  assert.ok(parsed.kernelPath.endsWith("nibi-rs"));
  assert.ok(parsed.outputDir.endsWith("dist-out"));

  assert.throws(() => parseCliArgs(["--unknown-flag"]), /Unknown or incomplete argument/u);
});

test("buildUstarTarBuffer and parseUstarTarEntries round-trip POSIX modes and contents", () => {
  const tar = buildUstarTarBuffer([
    { name: "nibi-rs-server-linux-x64/", mode: 0o755, typeflag: "5", mtime: 1_700_000_000 },
    {
      name: "nibi-rs-server-linux-x64/nibi-rs",
      mode: 0o755,
      typeflag: "0",
      data: Buffer.from("#!/bin/sh\necho ok\n"),
      mtime: 1_700_000_000,
    },
    {
      name: "nibi-rs-server-linux-x64/LICENSE",
      mode: 0o644,
      typeflag: "0",
      data: Buffer.from("Apache-2.0\n"),
      mtime: 1_700_000_000,
    },
  ]);
  assert.equal(tar.length % 512, 0);
  const entries = parseUstarTarEntries(tar);
  assert.equal(entries.length, 3);
  assert.equal(entries[0].typeflag, "5");
  assert.equal(entries[1].name, "nibi-rs-server-linux-x64/nibi-rs");
  assert.equal(entries[1].mode, 0o755);
  assert.equal(entries[1].data.toString("utf8"), "#!/bin/sh\necho ok\n");
  assert.equal(entries[2].mode, 0o644);
  assert.equal(entries[2].data.toString("utf8"), "Apache-2.0\n");
});

test("packageSourceServer builds valid tar.gz archives with 0755 mode and merges release manifest", () => {
  const work = mkdtempSync(join(tmpdir(), "nibi-source-server-pkg-"));
  try {
    const fakeLinuxKernel = join(work, "nibi-rs");
    const fakeWinKernel = join(work, "nibi-rs.exe");
    const outDir = join(work, "dist");
    writeFileSync(fakeLinuxKernel, "#!/bin/sh\necho nibi-rs-linux\n", "utf8");
    writeFileSync(fakeWinKernel, "MZ-fake-windows-nibi-rs", "utf8");

    const linuxRes = packageSourceServer({
      repoRoot: DEFAULT_REPO_ROOT,
      os: "linux",
      arch: "x64",
      kernelPath: fakeLinuxKernel,
      outputDir: outDir,
      version: "4.3.0",
    });

    assert.ok(existsSync(linuxRes.archivePath));
    assert.ok(existsSync(linuxRes.manifestPath));
    assert.equal(linuxRes.archiveEntry.target, "linux-x64");
    assert.equal(linuxRes.archiveEntry.fileName, "nibi-rs-server-linux-x64.tar.gz");
    const actualSha = createHash("sha256").update(readFileSync(linuxRes.archivePath)).digest("hex");
    assert.equal(linuxRes.archiveEntry.sha256, actualSha);
    assert.equal(linuxRes.archiveEntry.sizeBytes, readFileSync(linuxRes.archivePath).length);

    const unpacked = parseUstarTarEntries(gunzipSync(readFileSync(linuxRes.archivePath)));
    const binEntry = unpacked.find((e) => e.name === "nibi-rs-server-linux-x64/nibi-rs");
    const licenseEntry = unpacked.find((e) => e.name === "nibi-rs-server-linux-x64/LICENSE");
    const noticesEntry = unpacked.find(
      (e) => e.name === "nibi-rs-server-linux-x64/THIRD-PARTY-NOTICES.txt",
    );
    assert.ok(binEntry);
    assert.equal(binEntry.mode, 0o755);
    assert.ok(licenseEntry && licenseEntry.size > 0);
    assert.equal(licenseEntry.mode, 0o644);
    assert.ok(noticesEntry && noticesEntry.size > 0);
    assert.equal(noticesEntry.mode, 0o644);

    if (hasCommand("tar")) {
      const tarList = spawnSync("tar", ["-tzf", linuxRes.archivePath], { encoding: "utf8" });
      assert.equal(tarList.status, 0, tarList.stderr);
      assert.match(tarList.stdout, /nibi-rs-server-linux-x64\/nibi-rs/u);
      assert.match(tarList.stdout, /nibi-rs-server-linux-x64\/LICENSE/u);
      assert.match(tarList.stdout, /nibi-rs-server-linux-x64\/THIRD-PARTY-NOTICES\.txt/u);
    }

    // Packaging a second target with the same version merges into rust-source-server-release.json.
    const winRes = packageSourceServer({
      repoRoot: DEFAULT_REPO_ROOT,
      os: "windows",
      arch: "x64",
      kernelPath: fakeWinKernel,
      outputDir: outDir,
      version: "4.3.0",
    });
    assert.equal(winRes.archiveEntry.fileName, "nibi-rs-server-windows-x64.tar.gz");
    const manifest = JSON.parse(readFileSync(join(outDir, RELEASE_MANIFEST_FILENAME), "utf8"));
    assert.equal(manifest.schemaVersion, 1);
    assert.equal(manifest.engine, "nibi-rs");
    assert.equal(manifest.zeroNode, true);
    assert.equal(manifest.version, "4.3.0");
    assert.deepEqual(
      manifest.archives.map((a) => a.target),
      ["linux-x64", "windows-x64"],
    );
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test("validateSourceServerManifest and smokeSourceServerBinary enforce serve manifest contract", () => {
  const validManifest = {
    schemaVersion: 1,
    productVersion: "4.3.0",
    minCompatibleVersion: "4.3.0",
    engine: "nibi-rs",
    mode: "rust-native",
    nodeRequired: false,
    lifecycleControl: true,
    wsProfiles: ["web-remote-replayable"],
  };
  assert.deepEqual(validateSourceServerManifest(validManifest), validManifest);
  assert.throws(
    () => validateSourceServerManifest({ ...validManifest, nodeRequired: true }),
    /nodeRequired=false/u,
  );
  assert.throws(
    () => validateSourceServerManifest({ ...validManifest, engine: "node" }),
    /engine mismatch/u,
  );
  assert.throws(
    () => validateSourceServerManifest({ ...validManifest, wsProfiles: [] }),
    /web-remote-replayable/u,
  );

  const work = mkdtempSync(join(tmpdir(), "nibi-source-server-smoke-test-"));
  try {
    const fakeBin = join(work, "nibi-rs");
    writeFileSync(fakeBin, "stub", "utf8");
    const observed = [];
    const manifest = smokeSourceServerBinary(fakeBin, {
      spawnFn: (cmd, args) => {
        observed.push({ cmd, args });
        return { status: 0, stdout: JSON.stringify(validManifest), stderr: "" };
      },
    });
    assert.equal(manifest.engine, "nibi-rs");
    assert.deepEqual(observed, [{ cmd: fakeBin, args: ["serve", "manifest"] }]);

    assert.throws(
      () =>
        smokeSourceServerBinary(fakeBin, {
          spawnFn: () => ({ status: 0, stdout: "not-json", stderr: "" }),
        }),
      /not valid JSON/u,
    );
    assert.throws(
      () =>
        smokeSourceServerBinary(fakeBin, {
          spawnFn: () => ({ status: 2, stdout: "", stderr: "boom" }),
        }),
      /exited with code 2/u,
    );

    // CLI fails closed when --kernel is missing.
    const cliFail = spawnSync(
      process.execPath,
      [PACKAGER_SCRIPT, "--os", "linux", "--arch", "x64", "--kernel", join(work, "missing")],
      { encoding: "utf8" },
    );
    assert.equal(cliFail.status, 1);
    assert.match(cliFail.stderr, /Rust kernel binary not found/u);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});
