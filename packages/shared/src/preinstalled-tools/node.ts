import { isAbsolute, join } from "node:path";
import { NIBI_PRODUCT_FLAVOR, type NibiProductFlavor } from "../env.js";
import { resolveNibiRuntimeEnv, type NibiRuntimeEnv } from "../runtimeEnv.js";
import { preinstalledToolsReleaseSchema, type PreinstalledToolsRelease } from "./contract.js";

export { NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV, preinstalledToolsReleaseSchema } from "./contract.js";
export type { PreinstalledToolsRelease } from "./contract.js";

/**
 * 发布根与 catalog 无关，Host 在资源准备前即可注入固定目录（bin 暂不存在或为空同样合法）。
 * 目录形状不可变：`<数据根>/preinstalled-tools/<release>/bin|tools`。
 * NIBI 数据根由调用方取存储根单源（Host 侧 `getNibiDataRootDir()`：NIBI_DATA_BASE_DIR
 * → homedir 的 `.nibi`），不要照抄上游的 `.zcode` 路径。
 */
export function resolvePreinstalledToolsPaths(input: {
  dataRoot: string;
  release: PreinstalledToolsRelease;
}) {
  if (!isAbsolute(input.dataRoot)) throw new Error("预装工具数据根目录必须是绝对路径");
  const rootDir = join(
    input.dataRoot,
    "preinstalled-tools",
    preinstalledToolsReleaseSchema.parse(input.release),
  );
  return { rootDir, binDir: join(rootDir, "bin"), toolsDir: join(rootDir, "tools") };
}

export function resolvePreinstalledToolsBinDir(input: {
  dataRoot: string;
  release: PreinstalledToolsRelease;
}): string {
  return resolvePreinstalledToolsPaths(input).binDir;
}

/**
 * 发布身份：runtimeEnv 决定轴（development/test → development），生产 runtime 按
 * 安装包身份分 preview / production。与上游 resolveZCodeRuntimeEnv+ZCODE_PRODUCT_FLAVOR
 * 的组合语义对齐，函数名按 NIBI 身份（resolveNibiRuntimeEnv + NIBI_PRODUCT_FLAVOR）。
 */
export function resolvePreinstalledToolsRelease(input: {
  runtimeEnv?: NibiRuntimeEnv;
  productFlavor?: NibiProductFlavor;
}): PreinstalledToolsRelease {
  if (input.runtimeEnv === "development" || input.runtimeEnv === "test") return "development";
  if (input.runtimeEnv === "production") {
    return input.productFlavor === "preview" ? "preview" : "production";
  }
  // 未声明 runtimeEnv 时按进程 env 推导（与 Host 侧同一快照），flavor 用构建期常量兜底。
  const resolved = resolveNibiRuntimeEnv(process.env);
  if (resolved === "development" || resolved === "test") return "development";
  return (input.productFlavor ?? NIBI_PRODUCT_FLAVOR) === "preview" ? "preview" : "production";
}
