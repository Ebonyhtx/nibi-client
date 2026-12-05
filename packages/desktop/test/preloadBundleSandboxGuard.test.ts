import { mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  assertPreloadBundleSandboxSafe,
  findUnsafePreloadRequires,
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
