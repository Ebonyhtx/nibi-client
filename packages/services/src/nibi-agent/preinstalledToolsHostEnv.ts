/**
 * 桌面预装工具入口（机制借用：Host→Agent 的 PATH 前置 + 哨兵变量）。
 *
 * 固定入口目录 `<数据根>/preinstalled-tools/<发布身份>/bin` 由 Desktop Local Host 注入
 * Agent PATH 最前面，Agent 靠 PATH 找到预装工具；`NIBI_PREINSTALLED_TOOLS_AVAILABLE=1`
 * 只作插件提示判定（有变量 → 「帮助 → 预装工具」提示），查找程序不使用它。
 * 本机桌面总是注入，与安装状态无关；`<bin>` 可以暂时不存在或为空（半预装）。
 *
 * 远端/非桌面不注入：spawnEnv 里显式写 `undefined`（Node spawn 跳过 undefined），
 * 配合 spawn 边界（nibiAgentProcessManager）只采用 Host 值，继承到同名值也会被清除。
 */
import {
  NIBI_PREINSTALLED_ENTRY_SHIM_ENV,
  NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV,
  type PreinstalledToolsRelease,
  resolvePreinstalledToolsBinDir,
  resolvePreinstalledToolsPaths,
} from "@nibi/shared/preinstalled-tools";
import { win32 } from "node:path";

export interface PreinstalledToolsHostEnvInput {
  /**
   * Desktop Local Host 注入的固定入口目录。远端 / 独立 CLI 不注入（undefined），
   * 此时本函数返回清除哨兵的补丁而不是空对象。
   */
  preinstalledToolsBinDir?: string;
  /**
   * Windows 入口 shim 的绝对路径（Main → Host env 原样转发）。win32 且 shim 已构建时
   * 注入 NIBI_PREINSTALLED_ENTRY_SHIM，登记链按它写 `<name>.exe` + `<name>.shim`
   * 双文件入口；未注入时同样显式清除继承的同名值（登记链回退 sh 脚本入口）。
   */
  preinstalledEntryShimPath?: string;
  /** 测试注入；缺省基于当前进程 env 计算 PATH（Windows 上可能是 `Path`）。 */
  processEnv?: Record<string, string | undefined>;
  platform?: NodeJS.Platform;
}

/**
 * 生成 agent spawn env 补丁：
 * - 注入时：`NIBI_PREINSTALLED_TOOLS_AVAILABLE=1` + PATH 前置 `<bin>`（+ 可选入口 shim 路径）。
 * - 未注入时（远端/非桌面）：哨兵键显式置 undefined，清除继承的同名值；
 *   PATH 不改动（Agent 进程继承 Host 自己的 PATH，不是预装入口的语义）。
 */
export function buildPreinstalledToolsHostEnv(
  input: PreinstalledToolsHostEnvInput,
): Record<string, string | undefined> {
  const binDir = input.preinstalledToolsBinDir;
  if (!binDir) {
    // 未注入也必须显式清除：不能让用户 shell / 部署命令里的同名值漏给远端 Agent。
    return {
      [NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV]: undefined,
      [NIBI_PREINSTALLED_ENTRY_SHIM_ENV]: undefined,
    };
  }
  const pathValue = selectPathValue(input.processEnv ?? process.env, input.platform);
  return {
    [NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV]: "1",
    ...prependPathEntries(pathValue, [binDir], input.platform),
    // shim 缺席也显式清除：Host env 没带时不能让继承值漏给登记链（入口形态要可预期）。
    [NIBI_PREINSTALLED_ENTRY_SHIM_ENV]: input.preinstalledEntryShimPath,
  };
}

/** 上游同款 PATH 前置：`<bin>` 放最前，Windows 返回大写 `PATH` 并清掉 `Path` 变体。 */
export function prependPathEntries(
  currentPath: string,
  entries: readonly string[],
  platform: NodeJS.Platform = process.platform,
): Record<string, string | undefined> {
  const delimiter = platform === "win32" ? win32.delimiter : ":";
  const prepend = entries.join(delimiter);
  const nextPath = currentPath ? `${prepend}${delimiter}${currentPath}` : prepend;
  return platform === "win32" ? { PATH: nextPath, Path: undefined } : { PATH: nextPath };
}

/** Windows 环境变量不区分大小写：普通对象里可能是 `Path`；插入顺序最后的键是后合并的值。 */
function selectPathValue(
  env: Record<string, string | undefined>,
  platform: NodeJS.Platform = process.platform,
): string {
  const keys = Object.keys(env).filter((key) =>
    platform === "win32" ? key.toUpperCase() === "PATH" : key === "PATH",
  );
  return (keys.length > 0 ? env[keys[keys.length - 1]!] : undefined) ?? "";
}

/** 供测试使用：目录解析的薄转发（避免测试直接拉 shared 内部路径）。 */
export function resolvePreinstalledToolsBinDirForTest(input: {
  dataRoot: string;
  release: PreinstalledToolsRelease;
}): { binDir: string; rootDir: string; toolsDir: string } {
  return resolvePreinstalledToolsPaths(input);
}
