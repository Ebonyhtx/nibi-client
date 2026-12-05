#!/usr/bin/env node
/**
 * 沙箱 preload 产物守卫。
 *
 * Electron 的沙箱 preload 只能 require `electron` 和 events / timers / url 三个内置模块；其它任何
 * 外部依赖都会让 preload 整段加载失败，`window.nibi` 随之缺席，渲染入口一启动就抛
 * “Cannot read properties of undefined (reading 'printPageToPdf')”。
 *
 * 2026-12-05 实测：zod 成为 packages/desktop 的直接依赖后，tsup 默认把它外部化，
 * `require("zod")` 留在产物里，桌面容器 E2E 的 8 个 spec 全部在会话桥预检失败。
 * tsup 的 preload 配置在每次构建成功后调用本脚本，开发态与生产构建同样生效。
 *
 * 用法：node scripts/assert-preload-bundle-sandbox-safe.mjs
 */
import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SANDBOX_REQUIRE_ALLOWLIST = new Set(["electron", "events", "timers", "url"]);
const REQUIRE_PATTERN = /\brequire\(\s*(["'])([^"']+)\1\s*\)/gu;

/**
 * 找出沙箱里加载不了的 require。`sources`：文件名 → CommonJS 产物文本。
 * `node:` 前缀的内置模块按去掉前缀后的名字判断；返回 `[{ file, specifier }]`，空数组表示安全。
 */
export function findUnsafePreloadRequires(sources) {
  const unsafe = [];
  for (const [file, code] of Object.entries(sources)) {
    for (const match of code.matchAll(REQUIRE_PATTERN)) {
      const specifier = match[2];
      const bare = specifier.startsWith("node:") ? specifier.slice("node:".length) : specifier;
      if (SANDBOX_REQUIRE_ALLOWLIST.has(bare)) continue;
      unsafe.push({ file, specifier });
    }
  }
  return unsafe;
}

/**
 * 校验 `outDir/preload` 下的全部 `.cjs` 产物；不安全时抛错，返回检查过的文件名。
 */
export function assertPreloadBundleSandboxSafe(outDir = resolve(import.meta.dirname, "..", "out")) {
  const preloadDir = join(outDir, "preload");
  const names = readdirSync(preloadDir)
    .filter((name) => name.endsWith(".cjs"))
    .sort();
  if (names.length === 0) {
    throw new Error(`preload 产物目录里没有 .cjs：${preloadDir}`);
  }
  const sources = Object.fromEntries(
    names.map((name) => [name, readFileSync(join(preloadDir, name), "utf8")]),
  );
  const unsafe = findUnsafePreloadRequires(sources);
  if (unsafe.length > 0) {
    throw new Error(
      [
        "沙箱 preload 产物引用了外部依赖，Electron 加载 preload 时会报 module not found：",
        ...unsafe.map((item) => `  ${item.file}: require("${item.specifier}")`),
        "修法：在 packages/desktop/tsup.config.ts 的 preload noExternal 里把它内联。",
      ].join("\n"),
    );
  }
  return names;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const checked = assertPreloadBundleSandboxSafe();
  console.log(
    `[preload-guard] ${checked.length} 个 preload 产物只引用 electron 与沙箱内置模块：${checked.join(", ")}`,
  );
}
