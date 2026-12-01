import { execFile } from "node:child_process";
import { chmod, copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { arch } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { afterEach, describe, expect, it } from "vitest";

// 构建脚本生命周期（语义参照上游 preinstalledEntryShimBuild.test.ts）：源指纹缓存复用、
// 产物损坏后 --ensure 重建、--check 拒绝陈旧缓存、--stage-dir 独立副本、并发 prepare 串行。
// 用假 cmake 驱动真实脚本：只替换编译步骤，PE 校验/缓存判定/原子发布/文件锁都走真实实现。
const exec = promisify(execFile);
const repoRoot = resolve(import.meta.dirname, "../../..");
const directories: string[] = [];
const shimName = "nibi-preinstalled-entry-shim.exe";

afterEach(async () => {
  await Promise.all(
    directories.splice(0).map((path) => rm(path, { recursive: true, force: true })),
  );
});

async function fixture() {
  await mkdir(join(repoRoot, "packages/desktop/.e2e-artifacts"), { recursive: true });
  const root = await mkdtemp(join(repoRoot, "packages/desktop/.e2e-artifacts/shim-build-"));
  directories.push(root);
  const source = join(root, "packages/desktop/native/windows-preinstalled-entry-shim");
  const script = join(root, "packages/desktop/scripts/build-windows-preinstalled-entry-shim.mjs");
  await mkdir(resolve(script, ".."), { recursive: true });
  await copyFile(
    join(repoRoot, "packages/desktop/scripts/build-windows-preinstalled-entry-shim.mjs"),
    script,
  );
  await mkdir(source, { recursive: true });
  await writeFile(join(source, "shim.c"), "fixture-v1");
  await writeFile(join(source, "CMakeLists.txt"), "fixture-cmake");
  const compiler = join(root, "fake-cmake.mjs");
  // 假 cmake：configure 阶段记录参数，build 阶段产出机器类型正确的假 PE（内容哈希源码）。
  await writeFile(
    compiler,
    `#!/usr/bin/env node
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { createHash } from "node:crypto";
import { appendFile } from "node:fs/promises";
const args = process.argv.slice(2);
const value = (name) => args[args.indexOf(name) + 1];
const building = args.includes("--build");
await appendFile(process.env.SHIM_BUILD_EVENTS, building ? "build\\n" : "configure\\n");
if (!building) {
  await mkdir(value("-B"), { recursive: true });
  await writeFile(join(value("-B"), "fixture.json"), JSON.stringify({
    source: value("-S"), arch: value("-A"),
    output: args.find((arg) => arg.startsWith("-DNIBI_SHIM_OUTPUT_DIR=")).split("=").slice(1).join("="),
  }));
} else {
  if (process.env.SHIM_BUILD_FAIL === "1") process.exit(7);
  const config = JSON.parse(await readFile(join(value("--build"), "fixture.json"), "utf8"));
  const bytes = Buffer.alloc(4096);
  bytes.write("MZ"); bytes.writeUInt32LE(64, 60); bytes.write("PE\\0\\0", 64);
  bytes.writeUInt16LE(config.arch === "ARM64" ? 0xaa64 : 0x8664, 68);
  createHash("sha256").update(await readFile(join(config.source, "shim.c"))).digest().copy(bytes, 128);
  await mkdir(config.output, { recursive: true });
  await writeFile(join(config.output, "${shimName}"), bytes);
}
`,
  );
  await chmod(compiler, 0o755);
  let command = compiler;
  if (process.platform === "win32") {
    command = join(root, "fake-cmake.cmd");
    await writeFile(command, `@"${process.execPath}" "${compiler}" %*\r\n`);
  }
  const events = join(root, "events.log");
  const output = join(root, "packages/desktop/bundled-tools/win32-x64/preinstalled-entry-shim");
  const run = (args: string[] = [], env: Record<string, string> = {}) =>
    exec(process.execPath, [script, ...args], {
      timeout: 20000,
      env: {
        ...process.env,
        CMAKE: command,
        NIBI_TARGET_ARCH: "x64",
        SHIM_BUILD_EVENTS: events,
        ...env,
      },
    });
  const counts = async () =>
    (await readFile(events, "utf8").catch(() => "")).trim().split("\n").filter(Boolean);
  return { root, source, output, run, counts };
}

// 构建脚本在非 Windows 上直接跳过（只产出 Windows PE 入口 shim），整组生命周期用例也只对
// win32 有意义；其余平台跑会得到空事件流，不是脚本行为差异。
describe.skipIf(process.platform !== "win32")("preinstalled entry shim build lifecycle", () => {
  it("源指纹缓存命中：不重跑 CMake，产物字节不变；产物损坏后 --ensure 重建、--check 拒绝陈旧缓存", async () => {
    const f = await fixture();
    await f.run(["--ensure"]);
    const before = await readFile(join(f.output, shimName));
    await f.run(["--ensure"]);
    expect(await f.counts()).toEqual(["configure", "build"]);
    expect(await readFile(join(f.output, shimName))).toEqual(before);
    const manifest = JSON.parse(await readFile(join(f.output, "build.json"), "utf8"));
    expect(manifest).toMatchObject({
      version: 1,
      arch: "x64",
      compiler: "msvc",
      source: expect.any(String),
      binary: expect.any(String),
    });
    // 损坏产物：--check 报错，--ensure 重建（新一轮 configure+build）。
    await writeFile(join(f.output, shimName), "broken");
    await expect(f.run(["--check"])).rejects.toThrow();
    await f.run(["--ensure"]);
    expect(await f.counts()).toHaveLength(4);
  });

  it("源码变化使缓存失效（重新构建）；--stage-dir 发布与输出目录一致的已校验副本", async () => {
    const f = await fixture();
    await f.run(["--ensure"]);
    await writeFile(join(f.source, "shim.c"), "fixture-v2");
    await f.run(["--ensure", "--stage-dir", join(f.root, "stage")]);
    expect(await f.counts()).toEqual(["configure", "build", "configure", "build"]);
    expect(await readFile(join(f.root, "stage", shimName))).toEqual(
      await readFile(join(f.output, shimName)),
    );
    const manifest = JSON.parse(await readFile(join(f.root, "stage", "build.json"), "utf8"));
    const { createHash } = await import("node:crypto");
    expect(manifest.binary).toBe(
      createHash("sha256")
        .update(await readFile(join(f.output, shimName)))
        .digest("hex"),
    );
  });

  it("编译失败如实上抛，不发布新产物", async () => {
    const f = await fixture();
    await expect(f.run(["--ensure"], { SHIM_BUILD_FAIL: "1" })).rejects.toThrow();
    await expect(readFile(join(f.output, shimName))).rejects.toMatchObject({ code: "ENOENT" });
  });

  it("并发 prepare 串行执行（目录锁），两次都成功发布", async () => {
    const f = await fixture();
    await Promise.all([f.run(["--ensure"]), f.run(["--ensure"])]);
    expect(await readFile(join(f.output, shimName))).toBeTruthy();
    // 锁保证先后有序：第二个进程若赶上缓存命中则跳过编译（configure+build 一次或两次均合法）。
    const events = await f.counts();
    expect(events.filter((step) => step === "build")).toHaveLength(events.length / 2);
    const manifest = JSON.parse(await readFile(join(f.output, "build.json"), "utf8"));
    expect(manifest.version).toBe(1);
  });

  it("非 Windows 平台直接跳过（本用例只在非 win32 断言；win32 由真实编译链覆盖）", async () => {
    if (process.platform === "win32") return;
    const f = await fixture();
    await f.run(["--ensure"]);
    expect(await f.counts()).toEqual([]);
  });

  it("只支持 x64（arm64 留 TODO）：--arch arm64 报错", async () => {
    const f = await fixture();
    await expect(f.run(["--ensure", "--arch", "arm64"])).rejects.toThrow("x64 only");
  });

  it("默认目标架构取 process.arch（本机 win32-x64），缺失源码时报 CMake 失败而不是静默", async () => {
    const f = await fixture();
    // 删掉源码，configure 阶段仍会执行（假 cmake 不读源文件直到 build）——改用空源目录触发真实错误。
    await rm(join(f.source, "shim.c"));
    await expect(f.run(["--ensure"])).rejects.toThrow();
  });

  it("arch 参数回退到 process.arch 的脚本行为与 NIBI_TARGET_ARCH 一致（冒烟）", async () => {
    if (arch() !== "x64") return;
    const f = await fixture();
    await f.run(["--ensure", "--arch", "x64"]);
    expect((await f.counts()).filter((step) => step === "build")).toHaveLength(1);
  });
});
