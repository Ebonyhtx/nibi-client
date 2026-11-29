import { z } from "zod";

/**
 * 预装工具**本地清单**（NIBI 版 catalog，存储在用户域 `<数据根>/preinstalled-tools/<release>/catalog.json`）。
 *
 * 与上游（zcode）的差异：上游 catalog.json 是构建期静态清单（含 CDN URL、checksum、签名与
 * 分平台资源声明），由桌面安装事务下载解包后原子发布安装记录；NIBI 当前阶段没有 CDN 下载
 * 与清单签名（等运营者拍板，接口留位，见下方 `cdnBaseUrl` 注释），先做**本地登记清单**——
 * env_doctor 等本地安装链路把已装工具登记进来（入口 shim 指向真实安装位置，真实程序仍可
 * 装在用户目录），桌面 Main 只读取装配，不参与发布。
 *
 * fail-safe 语义（照上游 catalog.ts）：装配失败一律返回 null（工具归属未知），管理面
 * **不得**按清单回收任何入口或目录；不允许把装配失败压成空列表。
 */

export const preinstalledToolsCatalogSchemaVersion = 1 as const;

/** 入口环境变量操作：与上游 PreinstalledToolEntry 一致的 set/default/unset 三态。 */
export const preinstalledToolEntryEnvActionSchema = z.enum(["set", "default", "unset"]);
export type PreinstalledToolEntryEnvAction = z.infer<typeof preinstalledToolEntryEnvActionSchema>;

export const preinstalledToolEntryEnvSchema = z.object({
  name: z.string().min(1),
  action: preinstalledToolEntryEnvActionSchema,
  /** action=set/default 时必填；unset 时省略。 */
  value: z.string().optional(),
});
export type PreinstalledToolEntryEnv = z.infer<typeof preinstalledToolEntryEnvSchema>;

/** 单个入口：bin 目录里的入口文件名（不含平台后缀）→ 真实目标与启动参数。 */
export const preinstalledToolCatalogEntrySchema = z.object({
  /** 入口名（bin 里的可执行文件名，POSIX 与 Windows Git Bash 共用同一形态）。 */
  name: z.string().min(1),
  /** 真实目标（绝对路径或安装目录内相对路径）；入口文件只负责转发，不复制程序。 */
  target: z.string().min(1),
  args: z.array(z.string()).default([]),
  env: z.array(preinstalledToolEntryEnvSchema).default([]),
  /**
   * 入口文件形态（登记时由写盘方按实际写入的形态记录）：
   * - `script`：无扩展名 sh 脚本（默认，既有已验证形态，POSIX 与 Windows Git Bash）。
   * - `shim`：Windows 原生 `.exe` shim 副本 + 同名 `.shim` JSON 配置（上游形态；
   *   需要 `NIBI_PREINSTALLED_ENTRY_SHIM` 注入的 shim 在场才写入）。
   */
  form: z.enum(["script", "shim"]).default("script"),
});
export type PreinstalledToolCatalogEntry = z.infer<typeof preinstalledToolCatalogEntrySchema>;

/**
 * 归档下载元数据：照上游 catalog.json 资源条目的 `archive` 形状（上游真实条目参照：
 * `{"format":"tar.gz","sizeBytes":173350995,"sha256":"40af8ac9…","path":
 * "python/python-3.12.16-20261026-darwin-arm64-r1/python-3.12.16-20261026-darwin-arm64-r1.tar.gz"}`）。
 * `path` 只存相对路径，基址由 Main 的 CDN 配置决定（同一清单可切换官方 CDN 或内网服务器）。
 */
export const preinstalledToolArchiveSchema = z.object({
  format: z.literal("tar.gz"),
  /** archiveSizeBytes：下载事务用它做超长守卫与大小校验（上游同名字段语义）。 */
  sizeBytes: z.number().int().positive(),
  /** checksum：下载内容逐字节 sha256，不匹配即完整性失败（上游 archive.sha256）。 */
  sha256: z.string().regex(/^[a-f0-9]{64}$/),
  path: z
    .string()
    .min(1)
    .refine(
      (value) =>
        !value.includes("\0") &&
        !/[\\:]/.test(value) &&
        value.split("/").every((part) => part !== "" && part !== "." && part !== ".."),
      "必须是归档下载的相对路径（/ 分隔，不允许 .、.. 与盘符）",
    ),
});
export type PreinstalledToolArchive = z.infer<typeof preinstalledToolArchiveSchema>;

export const preinstalledToolsCatalogToolSchema = z.object({
  toolId: z.string().min(1),
  displayName: z.string().min(1),
  version: z.string().min(1),
  /** 真实程序所在目录（与 bin 入口分离：真实程序仍可装在用户目录）。 */
  installDir: z.string().min(1),
  entries: z.array(preinstalledToolCatalogEntrySchema).min(1),
  /**
   * 可下载归档元数据（CDN 下载事务的数据源）。本地登记链通常不写它（真实程序已在
   * 本机）；只有当工具声明了可从 CDN 获取的归档（如未来接入远程清单同步）才出现，
   * 管理面据此决定是否给该工具展示「下载/更新」按钮。
   */
  download: preinstalledToolArchiveSchema.optional(),
});
export type PreinstalledToolsCatalogTool = z.infer<typeof preinstalledToolsCatalogToolSchema>;

export const preinstalledToolsCatalogFileSchema = z.object({
  schemaVersion: z.literal(preinstalledToolsCatalogSchemaVersion),
  tools: z.array(preinstalledToolsCatalogToolSchema),
});
export type PreinstalledToolsCatalogFile = z.infer<typeof preinstalledToolsCatalogFileSchema>;

/** 管理面（帮助 → 预装工具）单工具视图：清单记录 + bin 实扫的入口在位情况。 */
export const preinstalledToolViewStateSchema = z.object({
  toolId: z.string().min(1),
  displayName: z.string().min(1),
  version: z.string().min(1),
  installDir: z.string().min(1),
  entries: z.array(
    z.object({
      name: z.string().min(1),
      target: z.string().min(1),
      /** 入口文件是否真实存在于 bin 目录。 */
      present: z.boolean(),
    }),
  ),
  /** 任一入口缺席即为失同步：入口是记录的派生文件，缺了要如实标出（照上游 entryOutOfSync）。 */
  entryOutOfSync: z.boolean(),
  /** 清单为该工具声明了可下载归档（配合 cdnConfigured 决定是否出现「下载/更新」按钮）。 */
  downloadable: z.boolean(),
});
export type PreinstalledToolViewState = z.infer<typeof preinstalledToolViewStateSchema>;

/** Main → Dialog 的完整状态快照（一次查询 + 后续命令回执都投这个形状）。 */
export const preinstalledToolsViewStateSchema = z.object({
  /** 本发布身份的固定 bin 目录（半预装时允许不存在）。 */
  binDir: z.string().min(1),
  /**
   * false = 清单不可用（缺失或损坏）：工具归属未知。此状态下管理面不提供任何移除操作，
   * 也不清理无主文件（照上游 fail-safe：绝不把装配失败当成「全部工具已移除」处理）。
   */
  catalogAvailable: z.boolean(),
  /**
   * CDN 下载基址已配置（`NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL` 解析出至少一个候选）。
   * false 时管理面不出现「下载/更新」按钮（真桶 URL 占位：运营者配置后按钮才出现）。
   */
  cdnConfigured: z.boolean(),
  tools: z.array(preinstalledToolViewStateSchema).nullable(),
  /** bin 目录实扫出的、不属于任何清单工具的文件（仅展示，不提供操作）。 */
  unmanagedEntryNames: z.array(z.string()),
});
export type PreinstalledToolsViewState = z.infer<typeof preinstalledToolsViewStateSchema>;

/** 移除入口命令的结果：只统计真正被撤下的文件；清单写入失败时入口已撤但记录仍在。 */
export const preinstalledToolRemovalResultSchema = z.object({
  toolId: z.string().min(1),
  removedEntryNames: z.array(z.string()),
});
export type PreinstalledToolRemovalResult = z.infer<typeof preinstalledToolRemovalResultSchema>;

/** 「下载/更新」命令的结果：归档已通过 sha256 校验并原子发布到 tools 目录。 */
export const preinstalledToolDownloadResultSchema = z.object({
  toolId: z.string().min(1),
  version: z.string().min(1),
  /** 发布位置（`<toolsDir>/<toolId>/<version>.tar.gz`）。 */
  archivePath: z.string().min(1),
  sizeBytes: z.number().int().positive(),
  sha256: z.string().regex(/^[a-f0-9]{64}$/),
});
export type PreinstalledToolDownloadResult = z.infer<typeof preinstalledToolDownloadResultSchema>;

/**
 * 入口名 → 该形态入口在 bin 目录中占用的文件名（在位判断与展示用，逐形态精确）。
 * - `script`：无扩展名 sh 脚本（POSIX 与 Windows Git Bash 共用）。
 * - `shim`：Windows 原生 `.exe` shim 副本 + 同名 `.shim` JSON 配置（上游形态）。
 */
export function preinstalledToolEntryFiles(
  name: string,
  form: PreinstalledToolCatalogEntry["form"] = "script",
): string[] {
  return form === "shim" ? [`${name}.shim`, `${name}.exe`] : [name];
}

/**
 * 入口名 → 撤下该入口时应清除的全部文件名（各形态的并集）。
 * 移除是破坏性操作，多清一种形态的遗留文件是安全的（幂等 force 删除）：
 * 混合状态（先按 script 登记、shim 在场后重新按 shim 登记）留下的旧文件不残留成无主文件。
 */
export function preinstalledToolEntryRemovalFiles(
  name: string,
  platform: string = process.platform,
): string[] {
  return platform === "win32" ? [name, `${name}.shim`, `${name}.exe`] : [name];
}

/**
 * 本地清单完整性 sidecar（sha256 校验端）：
 * 清单写盘方（Python 安装链、Main 移除流程）在每次写 catalog.json 后，把文件字节的
 * sha256 写进 `catalog.json.sha256`；读取方发现 sidecar 在场就校验，不匹配按清单不可用
 * 处理（fail-safe，工具归属未知）。sidecar 缺席 = 「无签名清单」降级语义：接受
 * （上游 catalog.ts/rewrite.ts 没有清单签名语义，查证后按此实现；下载内容校验走
 * 归档 checksum，见 preinstalledToolArchiveSchema）。
 */
export const PREINSTALLED_TOOLS_CATALOG_CHECKSUM_SUFFIX = ".sha256";
/** 非对称签名 sidecar（留位，见 node.ts 的验签骨架）。 */
export const PREINSTALLED_TOOLS_CATALOG_SIGNATURE_SUFFIX = ".sig";
