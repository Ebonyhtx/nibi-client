import { mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  assertPreloadBundleSandboxSafe,
  findOversizedPreloadBundles,
  findUnsafePreloadRequires,
  resolvePreloadBudgetBytes,
} from "../scripts/assert-preload-bundle-sandbox-safe.mjs";

const tempDirs: string[] = [];

function createPreloadDir(files: Record<string, string>): string {
  const outDir = mkdtempSync(join(tmpdir(), "nibi-preload-guard-"));
  tempDirs.push(outDir);
  mkdirSync(join(outDir, "preload"));
  for (const [name, content] of Object.entries(files)) {
    writeFileSync(join(outDir, "preload", name), content);
  }
  return outDir;
}

afterEach(async () => {
  await Promise.all(
    tempDirs
      .splice(0)
      .map((dir) => rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 })),
  );
});

describe("sandbox preload bundle guard", () => {
  it("allows electron and the three built-ins the sandbox can require", () => {
    const safe =
      'const { contextBridge } = require("electron");\n' +
      "const { EventEmitter } = require('events');\n" +
      'const timers = require("node:timers");\n' +
      "const url = require('node:url');\n";

    expect(findUnsafePreloadRequires({ "index.cjs": safe })).toEqual([]);
  });

  it.each(["zod", "@nibi/shared", "node:fs", "electron/renderer", "electron/main"])(
    "flags require(%j), which the sandbox cannot load",
    (specifier) => {
      expect(
        findUnsafePreloadRequires({ "index.cjs": `var x = require("${specifier}");` }),
      ).toEqual([{ file: "index.cjs", specifier }]);
    },
  );

  it("ignores the bundler __require helper and text that merely looks like a require", () => {
    const source =
      'var __require = /* @__PURE__ */ ((x) => typeof require !== "undefined" ? require : undefined);\n' +
      "var dynamic = __require(mod);\n" +
      'console.log("do not require(\\"zod\\") here");\n';

    expect(findUnsafePreloadRequires({ "index.cjs": source })).toEqual([]);
  });

  it("passes when every preload artifact only references allowed modules", () => {
    const outDir = createPreloadDir({
      "index.cjs": 'require("electron");',
      "membershipWebview.cjs": "require('events');",
    });

    expect(assertPreloadBundleSandboxSafe(outDir)).toEqual(["index.cjs", "membershipWebview.cjs"]);
  });

  it("fails with the offending file and specifier when a dependency leaked in", () => {
    const outDir = createPreloadDir({
      "index.cjs": 'require("electron");require("zod");',
      "resourceManager.cjs": 'require("electron");',
    });

    expect(() => assertPreloadBundleSandboxSafe(outDir)).toThrow(/index\.cjs: require\("zod"\)/u);
  });

  it("fails instead of approving an empty preload directory", () => {
    const outDir = createPreloadDir({ "notes.txt": "not a bundle" });

    expect(() => assertPreloadBundleSandboxSafe(outDir)).toThrow(/没有 \.cjs/u);
  });
});

describe("sandbox preload bundle size budget", () => {
  it("ties the budget to whether the artifact is minified", () => {
    expect(resolvePreloadBudgetBytes({ NODE_ENV: "production" })).toBe(64 * 1024);
    // 覆盖率构建是 production 但不压缩（要 sourcemap），按压缩预算算会误报。
    expect(resolvePreloadBudgetBytes({ NODE_ENV: "production", NIBI_E2E_COVERAGE: "1" })).toBe(
      256 * 1024,
    );
    for (const env of [{}, { NODE_ENV: "development" }, { NODE_ENV: "test" }, { NODE_ENV: "" }]) {
      expect(resolvePreloadBudgetBytes(env)).toBe(256 * 1024);
    }
  });

  it("measures bytes rather than characters", () => {
    // 3 个三字节字符是 9 字节：按字符数算会让中文多的产物蒙混过关。
    const sources = { "index.cjs": "中中中" };

    expect(findOversizedPreloadBundles(sources, 8)).toEqual([
      { file: "index.cjs", bytes: 9, budgetBytes: 8 },
    ]);
    expect(findOversizedPreloadBundles(sources, 9)).toEqual([]);
  });

  it("flags each artifact that is over the budget and names the limit", () => {
    const outDir = createPreloadDir({
      "index.cjs": 'require("electron");',
      "bloated.cjs": 'require("electron");/*'.padEnd(2 * 1024, "x"),
    });

    expect(() => assertPreloadBundleSandboxSafe(outDir, { budgetBytes: 1024 })).toThrow(
      /bloated\.cjs: 2\.0 KB（上限 1 KB）/u,
    );
    expect(() => assertPreloadBundleSandboxSafe(outDir, { budgetBytes: 4 * 1024 })).not.toThrow();
  });

  it("a zod-sized bundle busts the production budget even when nothing is external", () => {
    // zod 运行时内联后是 440 KB 量级：没有任何外部 require，沙箱守卫的第一道拦不住它。
    const outDir = createPreloadDir({
      "index.cjs": 'require("electron");'.padEnd(440 * 1024, " "),
    });

    expect(() =>
      assertPreloadBundleSandboxSafe(outDir, {
        budgetBytes: resolvePreloadBudgetBytes({ NODE_ENV: "production" }),
      }),
    ).toThrow(/超过体积预算（64 KB）/u);
  });
});
