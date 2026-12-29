import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  DEFAULT_REPO_ROOT,
  SBOM_FILENAME,
  WINDOWS_INSTALL_MANIFEST_NAME,
  buildLinuxAppImage,
  buildLinuxDeb,
  buildLinuxPacman,
  buildLinuxRpm,
  buildWindowsNsis,
  computeFileHashes,
  extractChangelogReleaseNotes,
  generateGpuiCycloneDxSbom,
  generateWindowsInstallManifest,
  renderUpdateManifestYaml,
  resolveGpuiIconPath,
  resolveMakensisPath,
  resolveProductIdentity,
  resolveProductVersion,
  stageGpuiBundle,
  verifyGpuiReleaseCompliance,
  writeReleaseManifestsAndChecksums,
} from "./package.mjs";

test("resolveProductVersion prefers NIBI_RELEASE_VERSION then root package.json", () => {
  assert.equal(
    resolveProductVersion(DEFAULT_REPO_ROOT, { NIBI_RELEASE_VERSION: "9.8.7" }),
    "9.8.7",
  );
  const fromPkg = resolveProductVersion(DEFAULT_REPO_ROOT, {});
  assert.match(fromPkg, /^\d+\.\d+\.\d+/u);
});

test("resolveProductIdentity separates production and preview flavors", () => {
  const prod = resolveProductIdentity({ NIBI_ENV: "production" });
  assert.equal(prod.flavor, "production");
  assert.equal(prod.packageName, "nibi");
  assert.equal(prod.aumid, "dev.nibi.app.gpui");

  const preview = resolveProductIdentity({
    NIBI_ENV: "production",
    NIBI_PREVIEW_IDENTITY: "1",
  });
  assert.equal(preview.flavor, "preview");
  assert.equal(preview.packageName, "nibi-preview");
  assert.equal(preview.artifactEnvSuffix, "");

  const testEnv = resolveProductIdentity({ NIBI_ENV: "test" });
  assert.equal(testEnv.flavor, "preview");
  assert.equal(testEnv.artifactEnvSuffix, "_TEST");
});

test("resolveGpuiIconPath prefers GPUI self-contained assets and Linux templates exclude curl", () => {
  const pngPath = resolveGpuiIconPath(DEFAULT_REPO_ROOT, "png");
  const icoPath = resolveGpuiIconPath(DEFAULT_REPO_ROOT, "ico");
  assert.ok(existsSync(pngPath));
  assert.ok(existsSync(icoPath));
  assert.match(pngPath.replaceAll("\\", "/"), /apps\/nibi-desktop-gpui\/assets\/icon\.png$/u);
  assert.match(icoPath.replaceAll("\\", "/"), /apps\/nibi-desktop-gpui\/assets\/icon\.ico$/u);

  const work = mkdtempSync(join(tmpdir(), "nibi-icon-fallback-"));
  try {
    mkdirSync(join(work, "packages", "desktop", "build"), { recursive: true });
    writeFileSync(join(work, "packages", "desktop", "build", "icon.png"), "fallback-png");
    const fallback = resolveGpuiIconPath(work, "png");
    assert.match(fallback.replaceAll("\\", "/"), /packages\/desktop\/build\/icon\.png$/u);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }

  const templateFiles = [
    ["apps", "nibi-desktop-gpui", "packaging", "linux", "deb", "control.in"],
    ["apps", "nibi-desktop-gpui", "packaging", "linux", "rpm", "nibi-desktop-gpui.spec.in"],
    ["apps", "nibi-desktop-gpui", "packaging", "linux", "pacman", "PKGINFO.in"],
    ["apps", "nibi-desktop-gpui", "packaging", "linux", "pacman", "PKGBUILD.in"],
  ];
  for (const rel of templateFiles) {
    const content = readFileSync(join(DEFAULT_REPO_ROOT, ...rel), "utf8");
    assert.doesNotMatch(content, /\bcurl\b/iu, `${rel.join("/")} must not depend on curl`);
  }
});

test("resolveMakensisPath honors explicit MAKENSIS environment override", () => {
  const work = mkdtempSync(join(tmpdir(), "nibi-makensis-resolve-"));
  try {
    const fakeBin = join(work, "makensis.exe");
    writeFileSync(fakeBin, "stub");
    assert.equal(resolveMakensisPath({ MAKENSIS: fakeBin }, "win32"), fakeBin);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test("extractChangelogReleaseNotes extracts version section from CHANGELOG.md", () => {
  const sample = `# 更新日志

## [4.3.0] - 2026-12-19

一句话概述。

### 新功能

- 新能力 A

## [4.2.0] - 2026-12-10

旧版本说明。
`;
  const extracted = extractChangelogReleaseNotes(sample, "4.3.0");
  assert.ok(extracted);
  assert.equal(extracted.releaseDate, "2026-12-19T00:00:00.000Z");
  assert.match(extracted.markdown, /新能力 A/u);
  assert.doesNotMatch(extracted.markdown, /旧版本说明/u);
  assert.equal(extractChangelogReleaseNotes(sample, "9.9.9"), null);
});

test("stageGpuiBundle stages Windows ownership manifest and notices without self-entry", () => {
  const work = mkdtempSync(join(tmpdir(), "nibi-gpui-win-stage-"));
  try {
    const fakeApp = join(work, "nibi-desktop-gpui.exe");
    const fakeKernel = join(work, "nibi-rs.exe");
    const stageDir = join(work, "stage-win");
    writeFileSync(fakeApp, "fake-gpui-win-exe");
    writeFileSync(fakeKernel, "fake-rust-kernel-exe");

    stageGpuiBundle({
      repoRoot: DEFAULT_REPO_ROOT,
      os: "windows",
      binaryPath: fakeApp,
      kernelPath: fakeKernel,
      stageDir,
    });

    const manifestPath = join(stageDir, WINDOWS_INSTALL_MANIFEST_NAME);
    assert.ok(existsSync(manifestPath));
    const lines = readFileSync(manifestPath, "utf8").split("\r\n").filter(Boolean);
    assert.ok(lines.includes("nibi-desktop-gpui.exe"));
    assert.ok(lines.includes("LICENSE"));
    assert.ok(lines.includes("THIRD-PARTY-NOTICES.txt"));
    assert.ok(lines.includes("resources\\rust-kernel\\nibi-rs.exe"));
    assert.ok(lines.includes("resources\\rust-kernel\\LICENSE"));
    assert.ok(lines.includes("resources\\rust-kernel\\THIRD-PARTY-NOTICES.txt"));
    assert.ok(!lines.includes(WINDOWS_INSTALL_MANIFEST_NAME));
    assert.ok(existsSync(join(stageDir, "LICENSE")));
    assert.match(
      readFileSync(join(stageDir, "THIRD-PARTY-NOTICES.txt"), "utf8"),
      /Locked Rust Crates: nibi-desktop-gpui/u,
    );

    // 再次生成仍是幂等的且不把清单自身写入
    const second = generateWindowsInstallManifest(stageDir);
    assert.deepEqual(second, lines);

    // 若环境存在 makensis，真实编译 installer.nsi 验证脚本语法与打包产物
    const nsisRes = buildWindowsNsis({
      repoRoot: DEFAULT_REPO_ROOT,
      stageDir,
      outputDir: work,
      version: "4.3.0",
      arch: "x64",
      identity: resolveProductIdentity({ NIBI_ENV: "production" }),
      env: {},
    });
    if (!nsisRes.skipped) {
      assert.ok(existsSync(nsisRes.artifactPath));
      const hashes = computeFileHashes(nsisRes.artifactPath);
      assert.ok(hashes.size > 0);
    }
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test("buildWindowsNsis runs two-stage sign and verify hooks in order and fails closed", () => {
  const work = mkdtempSync(join(tmpdir(), "nibi-gpui-win-sign-"));
  try {
    const fakeApp = join(work, "nibi-desktop-gpui.exe");
    const fakeKernel = join(work, "nibi-rs.exe");
    const stageDir = join(work, "stage-win");
    const outputDir = join(work, "dist");
    writeFileSync(fakeApp, "fake-gpui-win-exe");
    writeFileSync(fakeKernel, "fake-rust-kernel-exe");
    stageGpuiBundle({
      repoRoot: DEFAULT_REPO_ROOT,
      os: "windows",
      version: "4.3.0",
      binaryPath: fakeApp,
      kernelPath: fakeKernel,
      stageDir,
    });
    const logFile = join(work, "hooks.jsonl");
    const mkScript = (name, body) => {
      const p = join(work, name);
      writeFileSync(p, `#!/usr/bin/env node\n${body}\n`, "utf8");
      chmodSync(p, 0o755);
      return p;
    };
    const signScript = mkScript(
      "sign.mjs",
      `import { appendFileSync } from "node:fs";
appendFileSync(${JSON.stringify(logFile)}, JSON.stringify({ step: "sign", arg: process.argv[2] }) + "\\n");`,
    );
    const verifyScript = mkScript(
      "verify.mjs",
      `import { appendFileSync } from "node:fs";
appendFileSync(${JSON.stringify(logFile)}, JSON.stringify({ step: "verify", arg: process.argv[2] }) + "\\n");
if (process.env.MOCK_VERIFY_FAIL === "1") { console.error("bad sig"); process.exit(1); }`,
    );
    const fakeMakensis = mkScript(
      "makensis.mjs",
      `import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
const outArg = process.argv.find((a) => a.includes("NIBI_OUT_FILE="));
const outFile = outArg.slice(outArg.indexOf("=") + 1);
mkdirSync(dirname(outFile), { recursive: true });
writeFileSync(outFile, "fake-setup-exe");
appendFileSync(${JSON.stringify(logFile)}, JSON.stringify({ step: "makensis", arg: outFile }) + "\\n");`,
    );
    const identity = resolveProductIdentity({ NIBI_ENV: "production" });
    const res = buildWindowsNsis({
      repoRoot: DEFAULT_REPO_ROOT,
      stageDir,
      outputDir,
      version: "4.3.0",
      arch: "x64",
      identity,
      env: {
        ...process.env,
        NIBI_WINDOWS_SIGN_SCRIPT: signScript,
        NIBI_WINDOWS_SIGN_VERIFY_SCRIPT: verifyScript,
        MAKENSIS: fakeMakensis,
      },
    });
    assert.equal(res.skipped, false);
    const calls = readFileSync(logFile, "utf8")
      .trim()
      .split("\n")
      .map((l) => JSON.parse(l));
    const appPath = join(stageDir, "nibi-desktop-gpui.exe");
    const kernelPath = join(stageDir, "resources", "rust-kernel", "nibi-rs.exe");
    assert.deepEqual(calls, [
      { step: "sign", arg: appPath },
      { step: "verify", arg: appPath },
      { step: "sign", arg: kernelPath },
      { step: "verify", arg: kernelPath },
      { step: "makensis", arg: res.artifactPath },
      { step: "sign", arg: res.artifactPath },
      { step: "verify", arg: res.artifactPath },
    ]);

    writeFileSync(logFile, "", "utf8");
    assert.throws(
      () =>
        buildWindowsNsis({
          repoRoot: DEFAULT_REPO_ROOT,
          stageDir,
          outputDir,
          version: "4.3.0",
          arch: "x64",
          identity,
          env: {
            ...process.env,
            NIBI_WINDOWS_SIGN_SCRIPT: signScript,
            NIBI_WINDOWS_SIGN_VERIFY_SCRIPT: verifyScript,
            MAKENSIS: fakeMakensis,
            MOCK_VERIFY_FAIL: "1",
          },
        }),
      /signature verification failed/u,
    );
    const failCalls = readFileSync(logFile, "utf8")
      .trim()
      .split("\n")
      .map((l) => JSON.parse(l));
    assert.equal(
      failCalls.some((c) => c.step === "makensis"),
      false,
    );
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test("Linux staging, real .deb/.pkg.tar.zst builds (when tools present), AppDir, RPM spec, and latest.yml manifest", () => {
  const work = mkdtempSync(join(tmpdir(), "nibi-gpui-linux-pkg-"));
  try {
    const fakeApp = join(work, "nibi-desktop-gpui");
    const fakeKernel = join(work, "nibi-rs");
    const stageDir = join(work, "stage-linux");
    const outputDir = join(work, "dist");
    writeFileSync(fakeApp, "#!/bin/sh\necho nibi-gpui\n");
    writeFileSync(fakeKernel, "#!/bin/sh\necho nibi-rs\n");

    stageGpuiBundle({
      repoRoot: DEFAULT_REPO_ROOT,
      os: "linux",
      binaryPath: fakeApp,
      kernelPath: fakeKernel,
      stageDir,
    });

    const identity = resolveProductIdentity({ NIBI_ENV: "production" });
    const appImageRes = buildLinuxAppImage({
      repoRoot: DEFAULT_REPO_ROOT,
      stageDir,
      outputDir,
      version: "4.3.0",
      arch: "x64",
      identity,
    });
    assert.ok(existsSync(join(appImageRes.appDir, "AppRun")));
    assert.equal(
      readFileSync(
        join(appImageRes.appDir, "usr", "bin", "resources", "package-type"),
        "utf8",
      ).trim(),
      "appimage",
    );

    const rpmRes = buildLinuxRpm({
      repoRoot: DEFAULT_REPO_ROOT,
      stageDir,
      outputDir,
      version: "4.3.0",
      arch: "x64",
      identity,
    });
    if (rpmRes.skipped) {
      assert.ok(existsSync(rpmRes.specFile));
      const specText = readFileSync(rpmRes.specFile, "utf8");
      assert.match(specText, /Name:\s+nibi/u);
      assert.match(specText, /resources\/package-type/u);
      assert.match(specText, /%global debug_package %\{nil\}/u);
      assert.doesNotMatch(specText, /\bcurl\b/iu);
    }

    const artifacts = [];
    const debRes = buildLinuxDeb({
      repoRoot: DEFAULT_REPO_ROOT,
      stageDir,
      outputDir,
      version: "4.3.0",
      arch: "x64",
      identity,
    });
    if (!debRes.skipped) {
      assert.ok(existsSync(debRes.artifactPath));
      artifacts.push(debRes.artifactPath);
      const depends = spawnSync("dpkg-deb", ["-f", debRes.artifactPath, "Depends"], {
        encoding: "utf8",
      });
      assert.equal(depends.status, 0);
      assert.doesNotMatch(depends.stdout, /\bcurl\b/iu);
      const contents = spawnSync("dpkg-deb", ["--contents", debRes.artifactPath], {
        encoding: "utf8",
      });
      assert.equal(contents.status, 0);
      assert.match(contents.stdout, /\/opt\/nibi\/nibi-desktop-gpui/u);
      assert.match(contents.stdout, /\/opt\/nibi\/LICENSE/u);
      assert.match(contents.stdout, /\/opt\/nibi\/THIRD-PARTY-NOTICES\.txt/u);
      assert.match(contents.stdout, /\/opt\/nibi\/resources\/rust-kernel\/nibi-rs/u);
      assert.match(contents.stdout, /\/opt\/nibi\/resources\/package-type/u);
      assert.match(contents.stdout, /\/usr\/share\/applications\/nibi\.desktop/u);
    }

    const pacmanRes = buildLinuxPacman({
      repoRoot: DEFAULT_REPO_ROOT,
      stageDir,
      outputDir,
      version: "4.3.0",
      arch: "x64",
      identity,
    });
    if (!pacmanRes.skipped) {
      assert.ok(existsSync(pacmanRes.artifactPath));
      artifacts.push(pacmanRes.artifactPath);
      const list = spawnSync("tar", ["--zstd", "-tvf", pacmanRes.artifactPath], {
        encoding: "utf8",
      });
      assert.equal(list.status, 0);
      assert.match(list.stdout, /\.PKGINFO/u);
      assert.match(list.stdout, /\.INSTALL/u);
      assert.match(list.stdout, /opt\/nibi\/nibi-desktop-gpui/u);
      assert.match(list.stdout, /opt\/nibi\/resources\/package-type/u);
      assert.match(list.stdout, /root\/root/u);
      const pkginfo = spawnSync("tar", ["--zstd", "-xOf", pacmanRes.artifactPath, ".PKGINFO"], {
        encoding: "utf8",
      });
      assert.equal(pkginfo.status, 0);
      assert.doesNotMatch(pkginfo.stdout, /depend\s*=\s*curl/iu);
    }

    if (artifacts.length === 0) {
      // 无本机打包工具环境也验证 manifest 生成
      const dummy = join(outputDir, "NIBI-4.3.0-linux-x64.AppImage");
      writeFileSync(dummy, "dummy-appimage-bytes");
      artifacts.push(dummy);
    }

    const sbomPath = join(outputDir, SBOM_FILENAME);
    writeFileSync(
      sbomPath,
      `${JSON.stringify(generateGpuiCycloneDxSbom({ repoRoot: DEFAULT_REPO_ROOT, version: "4.3.0" }), null, 2)}\n`,
      "utf8",
    );
    const { sumsPath, manifestPath, manifestFiles } = writeReleaseManifestsAndChecksums({
      repoRoot: DEFAULT_REPO_ROOT,
      outputDir,
      version: "4.3.0",
      os: "linux",
      artifactPaths: artifacts,
      checksumExtraPaths: [sbomPath],
      cdnBaseUrl: "https://cdn.example.invalid/releases/4.3.0/linux-x64",
    });
    assert.ok(existsSync(sumsPath));
    assert.ok(manifestPath && existsSync(manifestPath));
    assert.ok(existsSync(join(outputDir, "latest-linux.yml")));
    assert.equal(manifestFiles.length, artifacts.length);
    assert.match(readFileSync(sumsPath, "utf8"), /gpui-desktop-sbom\.cdx\.json/u);

    const yaml = readFileSync(manifestPath, "utf8");
    assert.match(yaml, /^version: 4\.3\.0$/mu);
    assert.doesNotMatch(yaml, /gpui-desktop-sbom\.cdx\.json/u);
    assert.match(yaml, /sha512: [A-Za-z0-9+/=]+/u);
    assert.match(yaml, /releaseNotesByLocale:/u);
    assert.match(yaml, /zh-CN:/u);
    const { sha512Base64, size } = computeFileHashes(artifacts[0]);
    assert.equal(manifestFiles[0].sha512, sha512Base64);
    assert.equal(manifestFiles[0].size, size);

    const compliance = verifyGpuiReleaseCompliance({
      repoRoot: DEFAULT_REPO_ROOT,
      stageDir,
      distDir: outputDir,
      os: "linux",
      version: "4.3.0",
    });
    assert.equal(compliance.ok, true, compliance.violations.join("; "));

    const rendered = renderUpdateManifestYaml({
      version: "4.4.0",
      files: manifestFiles,
      releaseDate: "2026-12-28T00:00:00.000Z",
      releaseName: "NIBI v4.4.0",
      releaseNotesZh: "## 新功能\n- 原生更新",
      releaseNotesEn: "## Features\n- Native updater",
    });
    assert.match(rendered, /en-US:/u);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});
