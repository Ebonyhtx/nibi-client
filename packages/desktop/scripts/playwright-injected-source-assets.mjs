import { copyFile, mkdir } from "node:fs/promises";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";

const requireFromDesktop = createRequire(import.meta.url);

/**
 * 构建期把 playwright-core 的 `injectedScriptSource.js` 复制到 `out/main/`，
 * 让安装包不必携带整个 8+ MB 的 `playwright-core` 依赖树。
 */
export async function copyPlaywrightInjectedScriptSource(destinationDir) {
  const packageJsonPath = requireFromDesktop.resolve("playwright-core/package.json");
  const sourcePath = join(dirname(packageJsonPath), "lib", "generated", "injectedScriptSource.js");
  await mkdir(destinationDir, { recursive: true });
  await copyFile(sourcePath, join(destinationDir, "playwrightInjectedScriptSource.js"));
}
