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
});
export type PreinstalledToolCatalogEntry = z.infer<typeof preinstalledToolCatalogEntrySchema>;

export const preinstalledToolsCatalogToolSchema = z.object({
  toolId: z.string().min(1),
  displayName: z.string().min(1),
  version: z.string().min(1),
  /** 真实程序所在目录（与 bin 入口分离：真实程序仍可装在用户目录）。 */
  installDir: z.string().min(1),
  entries: z.array(preinstalledToolCatalogEntrySchema).min(1),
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

/** 入口名 → bin 目录中占用的全部文件名。NIBI 当前只有一种形态（无扩展名 sh 脚本）。 */
export function preinstalledToolEntryFiles(name: string): string[] {
  return [name];
}
