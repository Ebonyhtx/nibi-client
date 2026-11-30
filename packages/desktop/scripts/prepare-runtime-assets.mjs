#!/usr/bin/env node

import process from "node:process";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { isRealComputerUseProducerInstalled } from "./computer-use-producer.mjs";
import { resolveNativeSearchReleasePlan } from "../../../scripts/native-search-tools-config.mjs";
import { runCommand } from "../../../scripts/spawn-command.mjs";
import { getTargetPlatform } from "./target-platform.mjs";

const scriptDir = dirname(fileURLToPath(import.meta.url));
const desktopRoot = resolve(scriptDir, "..");
const pnpmCommand = process.platform === "win32" ? "pnpm.cmd" : "pnpm";
const target = getTargetPlatform();
const nativeSearchReleasePlan = resolveNativeSearchReleasePlan({
  platform: target.os,
  arch: target.arch,
});
// Windows Chrome 导入入口未启用，默认构建继续编译 helper 会增加 CI 时间和发布签名面。
// 保留显式开关，后续恢复入口时仍可复用既有原生实现和供应链校验。
const shouldPrepareWindowsBrowserImportHelper =
  target.os === "win32" && process.env.NIBI_ENABLE_WINDOWS_BROWSER_IMPORT === "1";
// CUA 权限浮窗的吸附数据源。仅 macOS；缺 swiftc 时脚本内部自行降级为跳过（浮窗 fail-open
// 到屏幕底部，仍可用），所以无条件挂在 darwin 上不会让构建变脆。
const shouldPrepareMacosWindowBounds = target.os === "darwin";
// Computer Use Helper：把引擎（@trycua/cua-driver）与我们的 helper 打成产品态目录
// `<resources>/tools/cua-helper`（含 runtime-manifest.json，宿主会校验 entry/addon 的 sha256）。
// 目前宿主侧的解析器只有 Windows 分支（macOS 是另一条 installer 路径），所以先只在 win32 上出包。
// 与规范同一道门（computer-use-producer-detection.md）：如果安装的是声明 nibiCuaPlaceholder 的
// 旧导出/异常包，它没有 Helper 资产，这里必须跳过；当前公开 `packages/computer-use` 是真实 producer，
// 会走准备分支。builder 配置侧按同一判定跳过，prepare 链此前漏接。
const shouldPrepareCuaHelper =
  (target.os === "win32" || process.env.NIBI_ENABLE_CUA_HELPER === "1") &&
  isRealComputerUseProducerInstalled({ desktopPackageRoot: desktopRoot });

// 本机桌面包不再内置原生 agent 二进制，改为内置 DWF 侧车/插件宿主用的 JS bundle
// （prepare:agent-bundle）；桌面本地 agent 由随包 nibi-rs 提供。Source Server 资源由独立
// stage:remote-assets 入口负责。
const localRuntimeScripts = [
  ...(shouldPrepareCuaHelper ? ["prepare:cua-helper"] : []),
  // Rust 内核二进制（桌面本地唯一内核）：本机构建过就暂存进 .staging/rust-kernel，
  // 打包按 extraResources 收进 <resources>/rust-kernel；没构建过脚本自行跳过，
  // 但这种桌面包启动 agent 会 fail-closed，正式发布必须先构建 nibi-rs。
  "prepare:rust-kernel",
  "prepare:agent-bundle",
  // 2026-10-26：不再跑 `prepare:windows-cua-helper`（上游契约路径）。它按
  // `<package>/node_modules/@trycua/...` 找原生件，而 pnpm 的 hoisted 布局把它放在仓库根，
  // 于是必然 ENOENT；我们自己的 `prepare:cua-helper`（stage-cua-helper）已经产出同样的
  // 产品态目录（含 node_modules 与 runtime-manifest.json），打包直接取 `.staging`。
  // `shouldPrepareWindowsCuaHelper` 仍用于决定是否断言打包结果（见 electron-builder afterPack）。
  ...(nativeSearchReleasePlan.enabled ? ["prepare:native-search"] : []),
  // Windows Job helper：CLI 以 suspended 创建并归入 KILL_ON_JOB_CLOSE Job，Host 崩溃时
  // 整棵树不残留。脚本自身在非 Windows 宿主上跳过，target 判定保证不进其他平台包。
  ...(target.os === "win32" ? ["prepare:windows-runtime-host"] : []),
  // 预装工具的 Windows 原生入口 shim（通用启动器 exe + <name>.shim 配置）。此前只在
  // 手工跑脚本时才进包：打包链漏挂会让正式包静默缺 shim、回退到无扩展名 sh 脚本入口。
  // 脚本自带 --ensure 缓存与 MSVC/MinGW 双编译器分派，非 Windows 目标不进入本列表。
  ...(target.os === "win32" ? ["prepare:preinstalled-entry-shim"] : []),
  ...(shouldPrepareWindowsBrowserImportHelper ? ["prepare:browser-import-helper"] : []),
  ...(shouldPrepareMacosWindowBounds ? ["prepare:macos-window-bounds"] : []),
];

function runTimedPnpmScript(scriptName) {
  const startMs = Date.now();
  console.log(`[ci][timer] prepare-runtime-assets:${scriptName} start`);
  try {
    runCommand(pnpmCommand, [scriptName], {
      cwd: desktopRoot,
      env: process.env,
    });
  } finally {
    console.log(
      `[ci][timer] prepare-runtime-assets:${scriptName} end duration_ms=${Date.now() - startMs}`,
    );
  }
}

for (const scriptName of localRuntimeScripts) {
  runTimedPnpmScript(scriptName);
}
