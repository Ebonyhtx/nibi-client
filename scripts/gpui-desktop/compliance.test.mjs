import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  DEFAULT_REPO_ROOT,
  WINDOWS_INSTALL_MANIFEST_NAME,
  computeFileHashes,
  generateWindowsInstallManifest,
  renderUpdateManifestYaml,
  resolveProductVersion,
} from "./package-helpers.mjs";
import {
  SBOM_FILENAME,
  SHA256SUMS_FILENAME,
  buildGpuiThirdPartyNotices,
  findForbiddenNodeArtifacts,
  generateGpuiCycloneDxSbom,
  parseCargoLockPackages,
  parseUpdateManifestYaml,
  verifyGpuiReleaseCompliance,
} from "./compliance.mjs";

const COMPLIANCE_SCRIPT = resolve(fileURLToPath(import.meta.url), "../compliance.mjs");

function createValidRepoFixture(work, version = "4.3.0") {
  const repo = join(work, "repo");
  mkdirSync(join(repo, "apps", "nibi-desktop-gpui", "assets"), { recursive: true });
  mkdirSync(join(repo, "kernel", "vendor"), { recursive: true });
  writeFileSync(join(repo, "package.json"), JSON.stringify({ version }), "utf8");
  writeFileSync(join(repo, "LICENSE"), "Apache License 2.0\n", "utf8");
  writeFileSync(join(repo, "kernel", "LICENSE"), "Apache License 2.0\n", "utf8");
  writeFileSync(
    join(repo, "kernel", "vendor", "THIRD-PARTY-NOTICES.txt"),
    "ripgrep 15.2.0 (MIT OR Unlicense)\n",
    "utf8",
  );
  writeFileSync(
    join(repo, "apps", "nibi-desktop-gpui", "deny.toml"),
    '[licenses]\nallow = [\n  "Apache-2.0",\n  "MIT",\n]\n',
    "utf8",
  );
  writeFileSync(
    join(repo, "apps", "nibi-desktop-gpui", "assets", "preinstalled_tools_licenses.json"),
    JSON.stringify([
      {
        toolId: "qpdf",
        displayName: "qpdf",
        license: "Apache-2.0",
        sourceUrl: "https://example.invalid/qpdf",
        obligations: "Include license notice",
      },
    ]),
    "utf8",
  );
  const changelog = [
    "# 更新日志",
    "",
    `## [${version}] - 2026-12-19`,
    "",
    "新建任务后侧栏自动定位，使用体验更顺手。",
    "",
    "### 新功能",
    "",
    "- 新建任务后侧栏会自动定位到新条目，减少查找步骤。",
    "",
    "### 问题修复",
    "",
    "- 修复关闭项目后偶发显示文件提示的问题。",
    "",
  ].join("\n");
  writeFileSync(join(repo, "CHANGELOG.md"), changelog, "utf8");
  const gpuiCrates = [
    '[[package]]\nname = "nibi-desktop-gpui"\nversion = "0.1.0"\n',
    '[[package]]\nname = "shared-crate"\nversion = "1.2.3"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"\ndependencies = [\n "dep-a",\n]\n',
  ];
  for (let i = 0; i < 105; i += 1) {
    const num = String(i).padStart(3, "0");
    gpuiCrates.push(
      `[[package]]\nname = "crate-${num}"\nversion = "0.1.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "${num.padEnd(64, "b")}"\n`,
    );
  }
  writeFileSync(
    join(repo, "apps", "nibi-desktop-gpui", "Cargo.lock"),
    gpuiCrates.join("\n"),
    "utf8",
  );
  writeFileSync(
    join(repo, "kernel", "Cargo.lock"),
    [
      '[[package]]\nname = "shared-crate"\nversion = "1.2.3"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"\n',
      '[[package]]\nname = "kernel-only"\nversion = "0.5.0"\n',
    ].join("\n"),
    "utf8",
  );
  return {
    repo,
    expectedNotes: [
      "新建任务后侧栏自动定位，使用体验更顺手。",
      "",
      "### 新功能",
      "",
      "- 新建任务后侧栏会自动定位到新条目，减少查找步骤。",
      "",
      "### 问题修复",
      "",
      "- 修复关闭项目后偶发显示文件提示的问题。",
    ].join("\n"),
  };
}

function populateValidDist({ repo, work, os = "linux", version = "4.3.0", expectedNotes }) {
  const distDir = join(work, `dist-${os}`);
  const stageDir = join(distDir, `stage-${os}-x64`);
  mkdirSync(join(stageDir, "resources", "rust-kernel"), { recursive: true });
  writeFileSync(join(stageDir, "LICENSE"), "Apache-2.0\n", "utf8");
  writeFileSync(
    join(stageDir, "THIRD-PARTY-NOTICES.txt"),
    buildGpuiThirdPartyNotices({ repoRoot: repo, version }),
    "utf8",
  );
  writeFileSync(join(stageDir, "resources", "rust-kernel", "LICENSE"), "Apache-2.0\n", "utf8");
  writeFileSync(
    join(stageDir, "resources", "rust-kernel", "THIRD-PARTY-NOTICES.txt"),
    "kernel notices\n",
    "utf8",
  );
  if (os === "windows") generateWindowsInstallManifest(stageDir);

  const artifactName =
    os === "windows" ? `NIBI-${version}-windows-x64-setup.exe` : `NIBI-${version}-linux-x64.deb`;
  const artifactPath = join(distDir, artifactName);
  writeFileSync(artifactPath, `fake-installer-bytes-${os}-${version}`, "utf8");
  const sbomPath = join(distDir, SBOM_FILENAME);
  writeFileSync(
    sbomPath,
    `${JSON.stringify(generateGpuiCycloneDxSbom({ repoRoot: repo, version }), null, 2)}\n`,
    "utf8",
  );
  const artHashes = computeFileHashes(artifactPath);
  const sbomHashes = computeFileHashes(sbomPath);
  writeFileSync(
    join(distDir, SHA256SUMS_FILENAME),
    `${artHashes.sha256Hex}  ${artifactName}\n${sbomHashes.sha256Hex}  ${SBOM_FILENAME}\n`,
    "utf8",
  );
  const yaml = renderUpdateManifestYaml({
    version,
    files: [{ url: artifactName, sha512: artHashes.sha512Base64, size: artHashes.size }],
    releaseDate: "2026-12-19T00:00:00.000Z",
    releaseName: `NIBI v${version}`,
    releaseNotesZh: expectedNotes,
  });
  writeFileSync(join(distDir, "latest.yml"), yaml, "utf8");
  if (os === "linux") writeFileSync(join(distDir, "latest-linux.yml"), yaml, "utf8");
  return { distDir, stageDir, artifactName, artifactPath, sbomPath };
}

test("parseCargoLockPackages reads real GPUI and kernel lockfiles cleanly", () => {
  const gpui = parseCargoLockPackages(
    join(DEFAULT_REPO_ROOT, "apps", "nibi-desktop-gpui", "Cargo.lock"),
  );
  const kernel = parseCargoLockPackages(join(DEFAULT_REPO_ROOT, "kernel", "Cargo.lock"));
  assert.ok(gpui.length >= 800, `expected >=800 gpui packages, got ${gpui.length}`);
  assert.ok(kernel.length >= 400, `expected >=400 kernel packages, got ${kernel.length}`);
  assert.ok(gpui.some((p) => p.name === "gpui-kit" && p.checksum));
  assert.ok(kernel.some((p) => p.name === "nibi-kernel-cli"));
});

test("generateGpuiCycloneDxSbom is deterministic, deduplicated, and detects checksum conflicts", () => {
  const version = resolveProductVersion(DEFAULT_REPO_ROOT, {});
  const sbomA = generateGpuiCycloneDxSbom({ repoRoot: DEFAULT_REPO_ROOT, version });
  const sbomB = generateGpuiCycloneDxSbom({ repoRoot: DEFAULT_REPO_ROOT, version });
  assert.equal(JSON.stringify(sbomA), JSON.stringify(sbomB));
  assert.equal(sbomA.bomFormat, "CycloneDX");
  assert.equal(sbomA.specVersion, "1.5");
  assert.equal(sbomA.version, 1);
  assert.equal(sbomA.metadata.component.name, "nibi-desktop-gpui");
  assert.equal(sbomA.metadata.component.version, version);
  assert.ok(sbomA.components.length >= 100);
  const purls = sbomA.components.map((c) => c.purl);
  assert.equal(new Set(purls).size, purls.length);
  const withHash = sbomA.components.find((c) => c.hashes?.length);
  assert.ok(withHash);
  assert.equal(withHash.hashes[0].alg, "SHA-256");
  assert.match(withHash.hashes[0].content, /^[0-9a-f]{64}$/u);
  assert.ok(!purls.includes(`pkg:cargo/nibi-desktop-gpui@0.1.0`));

  const work = mkdtempSync(join(tmpdir(), "nibi-sbom-conflict-"));
  try {
    const { repo } = createValidRepoFixture(work);
    const merged = generateGpuiCycloneDxSbom({ repoRoot: repo, version: "4.3.0" });
    const shared = merged.components.find((c) => c.name === "shared-crate");
    assert.equal(shared.properties[0].value, "gpui,kernel");

    writeFileSync(
      join(repo, "kernel", "Cargo.lock"),
      '[[package]]\nname = "shared-crate"\nversion = "1.2.3"\nchecksum = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"\n',
      "utf8",
    );
    assert.throws(
      () => generateGpuiCycloneDxSbom({ repoRoot: repo, version: "4.3.0" }),
      /Conflicting checksums/u,
    );
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test("buildGpuiThirdPartyNotices includes header, deny allowlist, crate inventories, tools, and kernel vendor notices", () => {
  const version = resolveProductVersion(DEFAULT_REPO_ROOT, {});
  const notices = buildGpuiThirdPartyNotices({ repoRoot: DEFAULT_REPO_ROOT, version });
  assert.match(notices, new RegExp(`NIBI Desktop \\(GPUI\\) v${version}`, "u"));
  assert.match(notices, /Apache-2\.0/u);
  assert.match(notices, /Locked Rust Crates: nibi-desktop-gpui/u);
  assert.match(notices, /Locked Rust Crates: nibi-rs kernel/u);
  assert.match(notices, /Preinstalled Tools License Summary/u);
  assert.match(notices, /qpdf/u);
  const kernelVendor = readFileSync(
    join(DEFAULT_REPO_ROOT, "kernel", "vendor", "THIRD-PARTY-NOTICES.txt"),
    "utf8",
  )
    .replace(/\r\n?/gu, "\n")
    .trimEnd();
  assert.ok(notices.includes(kernelVendor));
});

test("verifyGpuiReleaseCompliance passes valid Linux/Windows fixtures and catches every tamper class", () => {
  const work = mkdtempSync(join(tmpdir(), "nibi-compliance-verify-"));
  try {
    const { repo, expectedNotes } = createValidRepoFixture(work, "4.3.0");
    const linux = populateValidDist({ repo, work, os: "linux", version: "4.3.0", expectedNotes });
    const win = populateValidDist({ repo, work, os: "windows", version: "4.3.0", expectedNotes });

    assert.equal(
      verifyGpuiReleaseCompliance({
        repoRoot: repo,
        stageDir: linux.stageDir,
        distDir: linux.distDir,
        os: "linux",
        version: "4.3.0",
      }).ok,
      true,
    );
    assert.equal(
      verifyGpuiReleaseCompliance({
        repoRoot: repo,
        stageDir: win.stageDir,
        distDir: win.distDir,
        os: "windows",
        version: "4.3.0",
      }).ok,
      true,
    );

    // 1. package.json 版本不一致
    const badPkg = verifyGpuiReleaseCompliance({
      repoRoot: repo,
      stageDir: linux.stageDir,
      distDir: linux.distDir,
      os: "linux",
      version: "4.4.0",
    });
    assert.equal(badPkg.ok, false);
    assert.ok(badPkg.violations.some((v) => /Version mismatch/u.test(v)));

    // 2. 缺失顶层 THIRD-PARTY-NOTICES.txt 与 Windows 清单自引用/缺项
    rmSync(join(win.stageDir, "THIRD-PARTY-NOTICES.txt"));
    writeFileSync(
      join(win.stageDir, WINDOWS_INSTALL_MANIFEST_NAME),
      `nibi-desktop-gpui.exe\r\n${WINDOWS_INSTALL_MANIFEST_NAME}\r\n`,
      "utf8",
    );
    const badWin = verifyGpuiReleaseCompliance({
      repoRoot: repo,
      stageDir: win.stageDir,
      distDir: win.distDir,
      os: "windows",
      version: "4.3.0",
    });
    assert.equal(badWin.ok, false);
    assert.ok(badWin.violations.some((v) => /THIRD-PARTY-NOTICES\.txt/u.test(v)));
    assert.ok(badWin.violations.some((v) => /must not list itself/u.test(v)));

    // 3. SBOM 版本错误与组件数过少
    const sbom = JSON.parse(readFileSync(linux.sbomPath, "utf8"));
    writeFileSync(
      linux.sbomPath,
      JSON.stringify({ ...sbom, metadata: { component: { version: "4.2.0" } }, components: [] }),
      "utf8",
    );
    const badSbom = verifyGpuiReleaseCompliance({
      repoRoot: repo,
      stageDir: linux.stageDir,
      distDir: linux.distDir,
      os: "linux",
      version: "4.3.0",
    });
    assert.equal(badSbom.ok, false);
    assert.ok(badSbom.violations.some((v) => /SBOM version mismatch/u.test(v)));
    assert.ok(badSbom.violations.some((v) => /SBOM components below minimum/u.test(v)));
    assert.ok(badSbom.violations.some((v) => /SHA-256 mismatch/u.test(v)));

    // 4. 篡改产物字节、latest.yml releaseNotes 与错误将 SBOM 放入 files[]
    writeFileSync(linux.sbomPath, JSON.stringify(sbom), "utf8");
    const sbomSha = computeFileHashes(linux.sbomPath).sha256Hex;
    writeFileSync(linux.artifactPath, "tampered-installer", "utf8");
    const tamperedYaml = readFileSync(join(linux.distDir, "latest.yml"), "utf8").replace(
      "新建任务后侧栏自动定位",
      "篡改后的发布说明",
    );
    writeFileSync(join(linux.distDir, "latest.yml"), tamperedYaml, "utf8");
    writeFileSync(
      join(linux.distDir, "latest-linux.yml"),
      readFileSync(join(linux.distDir, "latest-linux.yml"), "utf8").replace(
        linux.artifactName,
        SBOM_FILENAME,
      ),
      "utf8",
    );
    writeFileSync(
      join(linux.distDir, SHA256SUMS_FILENAME),
      `${sbomSha}  ${SBOM_FILENAME}\n${"0".repeat(64)}  ${linux.artifactName}\n`,
      "utf8",
    );
    const badTamper = verifyGpuiReleaseCompliance({
      repoRoot: repo,
      stageDir: linux.stageDir,
      distDir: linux.distDir,
      os: "linux",
      version: "4.3.0",
    });
    assert.equal(badTamper.ok, false);
    assert.ok(badTamper.violations.some((v) => /releaseNotes does not match/u.test(v)));
    assert.ok(
      badTamper.violations.some((v) => /must not list gpui-desktop-sbom\.cdx\.json/u.test(v)),
    );
    assert.ok(badTamper.violations.some((v) => /sha512 mismatch/u.test(v)));
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test("verifyGpuiReleaseCompliance enforces zero-Node staging gate unless allowLegacyNodeBundle is true", () => {
  const work = mkdtempSync(join(tmpdir(), "nibi-compliance-zero-node-"));
  try {
    const { repo, expectedNotes } = createValidRepoFixture(work, "4.3.0");
    const linux = populateValidDist({ repo, work, os: "linux", version: "4.3.0", expectedNotes });

    mkdirSync(join(linux.stageDir, "resources", "nibi"), { recursive: true });
    writeFileSync(join(linux.stageDir, "resources", "nibi", "nibi.cjs"), "module.exports = {};\n");
    writeFileSync(join(linux.stageDir, "node"), "fake-node-bin\n");
    writeFileSync(join(linux.stageDir, "resources", "node.exe"), "fake-node-exe\n");

    assert.deepEqual(findForbiddenNodeArtifacts(linux.stageDir), [
      "node",
      "resources/nibi/nibi.cjs",
      "resources/node.exe",
    ]);

    const blocked = verifyGpuiReleaseCompliance({
      repoRoot: repo,
      stageDir: linux.stageDir,
      distDir: linux.distDir,
      os: "linux",
      version: "4.3.0",
    });
    assert.equal(blocked.ok, false);
    assert.ok(blocked.violations.some((v) => /zero-Node gate.*node$/u.test(v)));
    assert.ok(blocked.violations.some((v) => /zero-Node gate.*resources\/nibi\/nibi\.cjs/u.test(v)));
    assert.ok(blocked.violations.some((v) => /zero-Node gate.*resources\/node\.exe/u.test(v)));

    const allowed = verifyGpuiReleaseCompliance({
      repoRoot: repo,
      stageDir: linux.stageDir,
      distDir: linux.distDir,
      os: "linux",
      version: "4.3.0",
      allowLegacyNodeBundle: true,
    });
    assert.equal(allowed.ok, true, allowed.violations.join("; "));
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test("parseUpdateManifestYaml round-trips renderUpdateManifestYaml and CLI rejects tampered dist", () => {
  const rendered = renderUpdateManifestYaml({
    version: "4.3.0",
    files: [
      { url: "https://cdn.example.invalid/NIBI-4.3.0-linux-x64.deb", sha512: "abc=", size: 42 },
    ],
    releaseDate: "2026-12-19T00:00:00.000Z",
    releaseName: "NIBI v4.3.0",
    releaseNotesZh: "第一行。\n\n### 新功能\n\n- 条目一。",
  });
  const parsed = parseUpdateManifestYaml(rendered);
  assert.equal(parsed.version, "4.3.0");
  assert.equal(parsed.files.length, 1);
  assert.equal(parsed.files[0].size, 42);
  assert.equal(parsed.releaseNotes, "第一行。\n\n### 新功能\n\n- 条目一。");

  const work = mkdtempSync(join(tmpdir(), "nibi-compliance-cli-"));
  try {
    const version = resolveProductVersion(DEFAULT_REPO_ROOT, {});
    const distDir = join(work, "dist");
    const stageDir = join(distDir, "stage-linux-x64");
    mkdirSync(join(stageDir, "resources", "rust-kernel"), { recursive: true });
    assert.ok(existsSync(COMPLIANCE_SCRIPT));
    const failRun = spawnSync(
      process.execPath,
      [COMPLIANCE_SCRIPT, "--verify-dist", "--os", "linux", "--arch", "x64", "--dist", distDir],
      { encoding: "utf8" },
    );
    assert.equal(failRun.status, 1);
    assert.match(failRun.stderr, /FAILED/u);
    assert.match(failRun.stderr, new RegExp(version.replaceAll(".", "\\."), "u"));
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});
