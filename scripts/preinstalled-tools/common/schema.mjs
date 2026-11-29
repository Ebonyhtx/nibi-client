/**
 * 预装工具制作管线 —— catalog 条目 schema（NIBI 版）。
 *
 * 形状对齐：
 * - 资源条目结构与上游 v4.0.0 packages/desktop/src/preinstalled-tools/catalog.json 逐字段
 *   同形（resourceId/version/platforms/binaryArch/installedSizeBytes/requiredFiles/rewrite/
 *   entries/runtimeChecks + 归档元数据），差异只有两处 NIBI 化改名：
 *   1. 上游归档块叫 `archive`，NIBI 按共享契约命名为 `download`（packages/shared/src/
 *      preinstalled-tools/catalog.ts 的 preinstalledToolArchiveSchema：format/sizeBytes/
 *      sha256/path，path 为 CDN 分区相对路径 `preinstalled-tools/<toolId>/<resourceId>.tar.gz`）。
 *   2. 入口名与包内资源描述文件名走 NIBI 口径（nibi-python 等，见各 tool builder）。
 * - `download` 字段的校验与共享 schema 语义一致：format 固定 tar.gz、sizeBytes 正整数、
 *   sha256 64 位小写 hex、path 为 / 分隔且无 \ : . .. 段。
 * 这里不 import packages/shared 的 TS 源（管线脚本用纯 node 运行）；对齐由
 * common/schema.test.mjs 用 zod 共同校验样例互证（见该测试）。
 */
import { z } from "zod";

export const preinstalledToolArchiveMetaSchema = z.object({
  format: z.literal("tar.gz"),
  sizeBytes: z.number().int().positive(),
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

export const preinstalledToolEntryEnvSchema = z.object({
  name: z.string().min(1),
  action: z.enum(["set", "default", "unset"]),
  value: z.string().optional(),
});

export const preinstalledToolCatalogEntrySchema = z.object({
  name: z.string().min(1),
  target: z.string().min(1),
  args: z.array(z.string()).default([]),
  env: z.array(preinstalledToolEntryEnvSchema).default([]),
});

export const preinstalledToolRewriteSchema = z.object({
  path: z.string().min(1),
  placeholder: z.string().min(1),
  mode: z.enum(["text", "binary", "binary-dir-prefix"]),
});

export const preinstalledToolRuntimeCheckSchema = z.object({
  entry: z.string().min(1),
  args: z.array(z.string()),
  expectedOutput: z.string().min(1),
  timeoutMs: z.number().int().positive(),
});

export const preinstalledToolResourceSchema = z.object({
  toolId: z.string().min(1),
  /** 工具展示名（catalog 工具级字段，随 entry.json 一起落盘；上游 displayName 同语义）。 */
  displayName: z.string().min(1),
  resourceId: z.string().min(1),
  version: z.string().min(1),
  platforms: z
    .array(z.object({ platform: z.string().min(1), arch: z.string().min(1) }))
    .min(1),
  binaryArch: z.string().min(1),
  installedSizeBytes: z.number().int().nonnegative(),
  requiredFiles: z.array(z.string().min(1)).min(1),
  rewrite: z.array(preinstalledToolRewriteSchema),
  entries: z.array(preinstalledToolCatalogEntrySchema).min(1),
  runtimeChecks: z.array(preinstalledToolRuntimeCheckSchema).min(1),
  download: preinstalledToolArchiveMetaSchema,
});

export const preinstalledToolsPipelineCatalogToolSchema = z.object({
  toolId: z.string().min(1),
  displayName: z.string().min(1),
  /** darwin 留 TODO：本批只有 win32-x64 资源，资源条目里如实只写 win32。 */
  resources: z.array(preinstalledToolResourceSchema).min(1),
});

export const preinstalledToolsPipelineCatalogSchema = z.array(
  preinstalledToolsPipelineCatalogToolSchema,
);

/** 生成 CDN 分区相对路径（NIBI 口径：preinstalled-tools/<toolId>/<resourceId>.tar.gz）。 */
export function archiveCdnPath(toolId, resourceId) {
  return `preinstalled-tools/${toolId}/${resourceId}.tar.gz`;
}

/** 校验一个资源条目；返回解析后的值或抛出带字段路径的错误。 */
export function parseResourceEntry(entry) {
  return preinstalledToolResourceSchema.parse(entry);
}
