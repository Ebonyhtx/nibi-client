#!/usr/bin/env node
// 构建对话分享 SPA（web-share）。
// 强制关闭 production source map（NIBI_WEB_SOURCEMAP=off），防止源码随 dist 泄漏并减少发布包体积。

import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { readFile, readdir } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const DIST = join(REPO_ROOT, "packages/web-share/dist");
const BASE = "/cn/share/";
const checkOnly = process.argv.includes("--check-only");

function fail(message) {
  console.error(`[build:web-share] ${message}`);
  process.exitCode = 1;
}

async function verifyDist() {
  const indexPath = join(DIST, "index.html");
  if (!existsSync(indexPath)) {
    fail(`缺少构建产物：${indexPath}`);
    return;
  }
  const html = await readFile(indexPath, "utf8");
  const rootRelative = [];
  for (const match of html.matchAll(/\b(?:src|href)="([^"]+)"/giu)) {
    const value = match[1];
    if (/^(?:data:|https?:|#)/iu.test(value)) continue;
    if (value.startsWith("/")) rootRelative.push(value);
  }
  if (rootRelative.length === 0) fail("index.html 没有根相对资源，构建异常");
  for (const value of rootRelative) {
    if (!value.startsWith(BASE)) {
      fail(`资源 ${value} 不在 ${BASE} 前缀下`);
      continue;
    }
    const relative = value.slice(BASE.length).split(/[?#]/u)[0];
    if (relative && !existsSync(join(DIST, relative))) {
      fail(`资源 ${value} 在 dist 里不存在`);
    }
  }

  const maps = (await readdir(DIST, { recursive: true })).filter((name) => name.endsWith(".map"));
  if (maps.length > 0) {
    fail(`dist 里有 ${maps.length} 个 source map；NIBI_WEB_SOURCEMAP=off 没有生效`);
  }

  if (process.exitCode !== 1) {
    console.log(
      `[build:web-share] 自检通过：${rootRelative.length} 个根相对资源都在 ${BASE} 下，无 .map 文件。`,
    );
  }
}

function runBuild() {
  const env = {
    ...process.env,
    NIBI_ENV: process.env.NIBI_ENV?.trim() || "production",
    NIBI_WEB_SOURCEMAP: "off",
  };
  const command = process.platform === "win32" ? "pnpm.cmd" : "pnpm";
  return new Promise((resolvePromise) => {
    const child = spawn(command, ["--filter", "@nibi/web-share", "exec", "vite", "build"], {
      cwd: REPO_ROOT,
      env,
      stdio: "inherit",
      shell: process.platform === "win32",
    });
    child.on("exit", (code) => resolvePromise(code ?? 1));
    child.on("error", (error) => {
      console.error(`[build:web-share] 启动构建失败：${error.message}`);
      resolvePromise(1);
    });
  });
}

if (!checkOnly) {
  const code = await runBuild();
  if (code !== 0) process.exit(code);
}
await verifyDist();
if (process.exitCode === 1) process.exit(1);
