#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const knipBin = join(root, "node_modules", "knip", "bin", "knip.js");

if (!existsSync(knipBin)) {
  console.error(`knip entrypoint not found (${knipBin}); run pnpm install first`);
  process.exit(1);
}

const result = spawnSync(process.execPath, [knipBin, ...process.argv.slice(2)], {
  cwd: root,
  stdio: "inherit",
  env: {
    ...process.env,
    // Knip 加载 web-share Vite 配置做静态依赖分析时不走发布打包，允许非 production 求值。
    NIBI_ALLOW_NON_PRODUCTION_BUILD: "1",
  },
});

if (result.error) {
  console.error(`failed to launch knip: ${result.error.message}`);
  process.exit(1);
}

process.exit(result.status ?? 1);
