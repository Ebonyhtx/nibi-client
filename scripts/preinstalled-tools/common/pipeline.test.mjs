/**
 * 预装工具制作管线 vitest 单测（进 vitest unit 项目：vitest.config.ts include 已加本目录）。
 * 覆盖：条目 schema 校验（与 shared preinstalledToolArchiveSchema 互证）/ 输入缓存命中 /
 * 步骤幂等（确定性归档、拒绝覆盖、--resume 判定）。
 */
import { mkdtemp, mkdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { createHash } from "node:crypto";
import { ensureInput, isInputCached } from "./inputs.mjs";
import { packTarGz } from "./tar.mjs";
import { archiveCdnPath, parseResourceEntry, preinstalledToolResourceSchema } from "./schema.mjs";
import { alreadyBuilt } from "../build.mjs";

const tempRoots = [];
async function makeTemp() {
  const dir = await mkdtemp(join(tmpdir(), "nibi-preinstall-test-"));
  tempRoots.push(dir);
  return dir;
}
afterAll(async () => {
  await Promise.all(tempRoots.map((dir) => rm(dir, { recursive: true, force: true })));
});

/** 与 packages/shared/src/preinstalled-tools/catalog.ts 的 download 字段同构样例。 */
function validResource(overrides = {}) {
  return {
    toolId: "qpdf",
    displayName: "qpdf",
    resourceId: "qpdf-12.4.2-win32-x64-r1",
    version: "12.4.2",
    platforms: [{ platform: "win32", arch: "x64" }],
    binaryArch: "x64",
    installedSizeBytes: 123,
    requiredFiles: ["bin/qpdf.exe"],
    rewrite: [],
    entries: [{ name: "qpdf", target: "bin/qpdf.exe", args: [], env: [] }],
    runtimeChecks: [{ entry: "qpdf", args: ["--version"], expectedOutput: "qpdf version 12.4.2", timeoutMs: 10000 }],
    download: {
      format: "tar.gz",
      sizeBytes: 3504653,
      sha256: "c0d390f4cce9490d060c816163ce9f50d782b1ad5e2d76423dc49548b149db1f",
      path: "preinstalled-tools/qpdf/qpdf-12.4.2-win32-x64-r1.tar.gz",
    },
    ...overrides,
  };
}

describe("schema：catalog 条目与 shared preinstalledToolArchiveSchema 对齐", () => {
  it("合法资源条目通过校验，download 字段四件套齐备", () => {
    const parsed = parseResourceEntry(validResource());
    expect(parsed.download).toEqual({
      format: "tar.gz",
      sizeBytes: 3504653,
      sha256: "c0d390f4cce9490d060c816163ce9f50d782b1ad5e2d76423dc49548b149db1f",
      path: "preinstalled-tools/qpdf/qpdf-12.4.2-win32-x64-r1.tar.gz",
    });
  });

  it("拒绝非法 sha256 / 非正数 sizeBytes / 带 .. 或盘符的 path", () => {
    expect(() =>
      preinstalledToolResourceSchema.parse(validResource({ download: { format: "tar.gz", sizeBytes: 1, sha256: "nothex", path: "a/b.tar.gz" } })),
    ).toThrow();
    expect(() =>
      preinstalledToolResourceSchema.parse(validResource({ download: { format: "tar.gz", sizeBytes: 0, sha256: "a".repeat(64), path: "a/b.tar.gz" } })),
    ).toThrow();
    expect(() =>
      preinstalledToolResourceSchema.parse(validResource({ download: { format: "tar.gz", sizeBytes: 1, sha256: "a".repeat(64), path: "preinstalled-tools/../secret.tar.gz" } })),
    ).toThrow();
    expect(() =>
      preinstalledToolResourceSchema.parse(validResource({ download: { format: "tar.gz", sizeBytes: 1, sha256: "a".repeat(64), path: "C:/preinstalled-tools/a.tar.gz" } })),
    ).toThrow();
  });

  it("archiveCdnPath 是 NIBI 口径的 CDN 分区相对路径", () => {
    expect(archiveCdnPath("python", "python-3.12.16-20261026-win32-x64-r1")).toBe(
      "preinstalled-tools/python/python-3.12.16-20261026-win32-x64-r1.tar.gz",
    );
  });

  it("runtimeChecks / entries 必填、platforms 非空", () => {
    const missing = validResource();
    delete missing.runtimeChecks;
    expect(() => preinstalledToolResourceSchema.parse(missing)).toThrow();
    const emptyPlatforms = validResource({ platforms: [] });
    expect(() => preinstalledToolResourceSchema.parse(emptyPlatforms)).toThrow();
  });

  it("shared 契约（zod TS 源）对同一样例的校验结论一致", async () => {
    // 直接加载 shared 的 preinstalledToolArchiveSchema（vitest 负责 TS transform），
    // 证明管线侧 download 校验与消费方语义同构。
    const shared = await import("../../../packages/shared/src/preinstalled-tools/catalog.ts");
    const sample = validResource().download;
    expect(() => shared.preinstalledToolArchiveSchema.parse(sample)).not.toThrow();
    expect(() =>
      shared.preinstalledToolArchiveSchema.parse({ ...sample, path: "preinstalled-tools/a\\b.tar.gz" }),
    ).toThrow();
    expect(() =>
      shared.preinstalledToolArchiveSchema.parse({ ...sample, sha256: "A".repeat(64) }),
    ).toThrow();
  });
});

describe("inputs：下载缓存命中与校验", () => {
  it("缓存命中时零网络：已存在 key 文件 + meta 一致 → 直接返回", async () => {
    const cacheDir = await makeTemp();
    const url = "https://example.invalid/fixture.bin";
    const key = createHash("sha256").update(url).digest("hex");
    const bytes = Buffer.from("fixture-bytes");
    await writeFile(join(cacheDir, key), bytes);
    await writeFile(
      join(cacheDir, `${key}.json`),
      JSON.stringify({ url, filename: "fixture.bin", sizeBytes: bytes.length, sha256: createHash("sha256").update(bytes).digest("hex") }),
    );
    const result = await ensureInput({ url, cacheDir, log: { info: () => {}, warn: () => {} } });
    expect(result.fromCache).toBe(true);
    expect(result.sizeBytes).toBe(bytes.length);
    const cached = await isInputCached({ url, cacheDir });
    expect(cached.cached).toBe(true);
  });

  it("缓存内容与期望 sha256 不符时不复用（会重新下载）", async () => {
    const cacheDir = await makeTemp();
    const url = "https://example.invalid/stale.bin";
    const key = createHash("sha256").update(url).digest("hex");
    await writeFile(join(cacheDir, key), "stale");
    await writeFile(join(cacheDir, `${key}.json`), JSON.stringify({ url, sizeBytes: 5, sha256: "b".repeat(64) }));
    const cached = await isInputCached({ url, cacheDir, expectedSha256: "c".repeat(64) });
    expect(cached.cached).toBe(false);
  });
});

describe("步骤幂等：确定性归档与 --resume 判定", () => {
  it("同一 staging 树两次打包 sha256 一致（固定顺序/权限/时间）", async () => {
    const work = await makeTemp();
    const tree = join(work, "tree");
    await mkdir(join(tree, "a/b"), { recursive: true });
    await writeFile(join(tree, "a/b/x.txt"), "hello");
    await writeFile(join(tree, "top.txt"), "nibi");
    const first = await packTarGz({ sourcePath: tree, outputPath: join(work, "one.tar.gz") });
    const second = await packTarGz({ sourcePath: tree, outputPath: join(work, "two.tar.gz") });
    expect(first.sha256).toBe(second.sha256);
    expect(first.entryCount).toBe(second.entryCount);
  });

  it("--resume 判定：entry.json + 归档 + 摘要一致才跳过", async () => {
    const outputDir = await makeTemp();
    const toolDir = join(outputDir, "preinstalled-tools", "qpdf");
    await mkdir(toolDir, { recursive: true });
    // 没有任何产物 → 不算已构建。
    expect(await alreadyBuilt(outputDir, "qpdf")).toBe(false);
    // entry.json + 归档 + 摘要一致 → 跳过。
    const bytes = Buffer.from("archive-bytes");
    const sha256 = createHash("sha256").update(bytes).digest("hex");
    const entry = {
      toolId: "qpdf",
      displayName: "qpdf",
      resourceId: "qpdf-12.4.2-win32-x64-r1",
      download: { format: "tar.gz", sizeBytes: bytes.length, sha256, path: "preinstalled-tools/qpdf/qpdf-12.4.2-win32-x64-r1.tar.gz" },
    };
    await writeFile(join(toolDir, "entry.json"), JSON.stringify(entry));
    await writeFile(join(toolDir, "qpdf-12.4.2-win32-x64-r1.tar.gz"), bytes);
    expect(await alreadyBuilt(outputDir, "qpdf")).toBe(true);
    // 归档字节被改 → 摘要不符 → 重做。
    await writeFile(join(toolDir, "qpdf-12.4.2-win32-x64-r1.tar.gz"), "corrupted");
    expect(await alreadyBuilt(outputDir, "qpdf")).toBe(false);
  });

  it("归档拒绝覆盖已有产出（重跑请清目录，照上游「每次使用新输出目录」）", async () => {
    const work = await makeTemp();
    const tree = join(work, "tree");
    await mkdir(tree, { recursive: true });
    await writeFile(join(tree, "f.txt"), "x");
    const target = join(work, "same.tar.gz");
    await packTarGz({ sourcePath: tree, outputPath: target });
    await expect(packTarGz({ sourcePath: tree, outputPath: target })).rejects.toThrow(/EEXIST|already exists|file already exists/i);
  });
});
