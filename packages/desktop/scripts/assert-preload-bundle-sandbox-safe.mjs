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
 * 同一天还量到：把 zod 内联进 preload 能让它加载，但主 preload 因此有 490 KB，其中 440 KB
 * 是 zod 运行时（大半是几十种语言的报错文案）。沙箱里每个窗口、每次 reload 都要重新解析它。
 * 所以除了外部引用，这里也守体积预算：schema 校验放在 renderer / Main 两端，preload 只透传。
 *
 * 用法：node scripts/assert-preload-bundle-sandbox-safe.mjs
 */
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SANDBOX_REQUIRE_ALLOWLIST = new Set(["electron", "events", "timers", "url"]);
const REQUIRE_PATTERN = /\brequire\(\s*(["'])([^"']+)\1\s*\)/gu;

/**
 * 单个 preload 产物的体积预算（字节）。生产构建是压缩产物，主入口实测约 35 KB；
 * 开发态不压缩，同一份代码约三倍。两档都远低于 zod 运行时的体积，它一回流就会超限。
 */
export const PRELOAD_BUDGET_BYTES = Object.freeze({
  minified: 64 * 1024,
  unminified: 256 * 1024,
});

/** 预算跟着“产物是否压缩”走：E2E 覆盖率构建虽是 production，但为了 sourcemap 不压缩。 */
export function resolvePreloadBudgetBytes(env = process.env) {
  const minified = env.NODE_ENV === "production" && env.NIBI_E2E_COVERAGE !== "1";
  return minified ? PRELOAD_BUDGET_BYTES.minified : PRELOAD_BUDGET_BYTES.unminified;
}

/**
 * 找出超过预算的产物。`sources`：文件名 → CommonJS 产物文本；返回 `[{ file, bytes, budgetBytes }]`。
 */
export function findOversizedPreloadBundles(sources, budgetBytes) {
  return Object.entries(sources)
    .map(([file, code]) => ({ file, bytes: Buffer.byteLength(code, "utf8") }))
    .filter((item) => item.bytes > budgetBytes)
    .map((item) => ({ ...item, budgetBytes }));
}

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
 * 校验 `outDir/preload` 下的全部 `.cjs` 产物：不得引用沙箱加载不了的模块，也不得超过体积预算。
 * 违规时抛错，返回检查过的文件名。
 */
export function assertPreloadBundleSandboxSafe(
  outDir = resolve(import.meta.dirname, "..", "out"),
  { budgetBytes = resolvePreloadBudgetBytes() } = {},
) {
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
  const oversized = findOversizedPreloadBundles(sources, budgetBytes);
  if (oversized.length > 0) {
    throw new Error(
      [
        `沙箱 preload 产物超过体积预算（${Math.round(budgetBytes / 1024)} KB）：`,
        ...oversized.map(
          (item) =>
            `  ${item.file}: ${(item.bytes / 1024).toFixed(1)} KB（上限 ${(item.budgetBytes / 1024).toFixed(0)} KB）`,
        ),
        "修法：preload 不引入 schema 运行时（zod），校验放到 renderer / Main 两端，这里只透传。",
      ].join("\n"),
    );
  }
  return names;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const checked = assertPreloadBundleSandboxSafe();
  const largest = Math.max(
    ...checked.map(
      (name) => statSync(join(resolve(import.meta.dirname, "..", "out", "preload"), name)).size,
    ),
  );
  console.log(
    `[preload-guard] ${checked.length} 个 preload 产物只引用 electron 与沙箱内置模块，最大 ${(largest / 1024).toFixed(1)} KB：${checked.join(", ")}`,
  );
}
