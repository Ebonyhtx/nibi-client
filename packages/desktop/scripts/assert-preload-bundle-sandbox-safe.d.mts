export interface UnsafePreloadRequire {
  file: string;
  specifier: string;
}

export interface OversizedPreloadBundle {
  file: string;
  bytes: number;
  budgetBytes: number;
}

/** 单个 preload 产物的体积预算（字节），按产物是否压缩分两档。 */
export const PRELOAD_BUDGET_BYTES: Readonly<{
  minified: number;
  unminified: number;
}>;

/** 按产物是否压缩取体积预算：production 且不是 E2E 覆盖率构建才算压缩产物。 */
export function resolvePreloadBudgetBytes(env?: {
  NODE_ENV?: string | undefined;
  NIBI_E2E_COVERAGE?: string | undefined;
}): number;

/** 找出沙箱 preload 里加载不了的 require；空数组表示安全。 */
export function findUnsafePreloadRequires(sources: Record<string, string>): UnsafePreloadRequire[];

/** 找出超过体积预算的产物；空数组表示都在预算内。 */
export function findOversizedPreloadBundles(
  sources: Record<string, string>,
  budgetBytes: number,
): OversizedPreloadBundle[];

/** 校验 `outDir/preload` 下全部 `.cjs` 产物的外部引用与体积预算，违规时抛错；返回检查过的文件名。 */
export function assertPreloadBundleSandboxSafe(
  outDir?: string,
  options?: { budgetBytes?: number },
): string[];
