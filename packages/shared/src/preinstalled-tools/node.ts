import { createHash, createPublicKey, verify as cryptoVerify } from "node:crypto";
import { isAbsolute, join } from "node:path";
import { NIBI_PRODUCT_FLAVOR, type NibiProductFlavor } from "../env.js";
import { resolveNibiRuntimeEnv, type NibiRuntimeEnv } from "../runtimeEnv.js";
import { preinstalledToolsReleaseSchema, type PreinstalledToolsRelease } from "./contract.js";

export {
  NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV,
  NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL_ENV,
  NIBI_PREINSTALLED_ENTRY_SHIM_ENV,
  preinstalledToolsReleaseSchema,
} from "./contract.js";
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

/* ============================== 清单完整性（校验端） ============================== */
/*
 * 上游（zcode v4.0.0）preinstalled-tools 的 catalog.ts / rewrite.ts **没有**清单签名
 * 或完整性语义（已查证：catalog.json 是构建期静态清单，信任源是随包分发本身）。NIBI
 * 的本地清单写在用户数据根，下载内容另有归档 sha256 校验，按任务口径落以下语义：
 * - 本地清单：写盘方（Python 安装链 / Main 移除流程）每次写 catalog.json 后同步写
 *   `catalog.json.sha256` sidecar；读取方发现 sidecar 在场就校验，不匹配按清单不可用
 *   （fail-safe，工具归属未知）；sidecar 缺席 = 无签名清单，接受（降级语义）。
 * - 下载清单（未来远程清单同步）：下载内容必须带 checksum 并逐字节校验（见
 *   preinstalledToolArchiveSchema 的归档 sha256；清单文件本身复用同一对函数）。
 * - 非对称签名：只留结构（sidecar 名、公钥位、验签函数骨架）。密钥生成与 CI 签发
 *   流程是运营面，密钥未配置时验签跳过并如实上报，不做任何「视为通过」的假阳性。
 */

/** 计算 catalog.json 文件字节的 sha256（写盘方写 sidecar、读取方校验共用）。 */
export function computePreinstalledToolsCatalogChecksum(content: string | Buffer): string {
  return createHash("sha256").update(content).digest("hex");
}

/**
 * 校验清单字节与 sidecar 声明的 sha256 是否一致。
 * 返回 `null` 表示通过；字符串是拒绝原因（清单必须按不可用处理，不得回退合并）。
 */
export function verifyPreinstalledToolsCatalogIntegrity(
  content: string | Buffer,
  sidecar: string,
): string | null {
  const declared = sidecar.trim().toLowerCase();
  if (!/^[a-f0-9]{64}$/.test(declared)) return "checksum sidecar 不是合法的 sha256 摘要";
  const actual = computePreinstalledToolsCatalogChecksum(content);
  return actual === declared ? null : `清单内容与 checksum sidecar 不一致 (${actual})`;
}

/**
 * 非对称签名公钥的内置位置（PEM）。**占位**：密钥生成与 CI 签发是运营面，密钥就位后
 * 把 PEM 写入此常量（或改为构建期注入）；为空串时验签一律跳过并如实上报。
 */
export const NIBI_PREINSTALLED_TOOLS_CATALOG_PUBLIC_KEY_PEM = "";

/**
 * 验签函数骨架（留位，本批不接运营流程）。
 * TODO(运营面接入时)：
 * 1. 生成 ed25519 密钥对，私钥进 CI secret，公钥 PEM 填进上面的常量（或由调用方经
 *    `publicKeyPem` 注入——测试与未来构建期注入走这个参数）；
 * 2. CI 对 catalog.json 字节做 sign（detached，base64 写 `catalog.json.sig`）；
 * 3. `key-configured` 之外的结果都按清单不可用处理。
 * 当前默认公钥为空 → 返回 `unavailable`（调用方记录后按「无签名清单」降级，不算通过）。
 */
export function verifyPreinstalledToolsCatalogSignature(
  content: string | Buffer,
  signatureBase64: string,
  publicKeyPem: string = NIBI_PREINSTALLED_TOOLS_CATALOG_PUBLIC_KEY_PEM,
):
  | { status: "verified" }
  | { status: "unavailable"; reason: "public-key-not-configured" }
  | {
      status: "rejected";
      reason: string;
    } {
  if (!publicKeyPem.trim()) return { status: "unavailable", reason: "public-key-not-configured" };
  try {
    const publicKey = createPublicKey(publicKeyPem);
    const signature = Buffer.from(signatureBase64, "base64");
    const ok = cryptoVerify(null, Buffer.from(content), publicKey, signature);
    return ok ? { status: "verified" } : { status: "rejected", reason: "签名与内容不匹配" };
  } catch (error) {
    return { status: "rejected", reason: `签名无法解析: ${String(error)}` };
  }
}
