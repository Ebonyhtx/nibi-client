/**
 * desktop-window-navigation-guards 标准调用示例。
 */
import type { WindowNavigationGuardsContract } from "./contract.js";

export function exampleDesktopWindowNavigationGuards(
  guards: WindowNavigationGuardsContract,
  webContents: unknown,
): void {
  guards.attachRendererWindowNavigationGuards(webContents, {
    label: "main-window",
    isPackaged: false,
    devRendererUrl: "http://127.0.0.1:5173",
    mainRendererDir: "/app/out/renderer",
    logger: console,
  });
}
