export interface UnsafePreloadRequire {
  file: string;
  specifier: string;
}

/** 找出沙箱 preload 里加载不了的 require；空数组表示安全。 */
export function findUnsafePreloadRequires(sources: Record<string, string>): UnsafePreloadRequire[];

/** 校验 `outDir/preload` 下全部 `.cjs` 产物，不安全时抛错；返回检查过的文件名。 */
export function assertPreloadBundleSandboxSafe(outDir?: string): string[];
