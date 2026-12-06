import type { WebContents } from "electron";
import { isAbsolute, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type {
  RendererNavigationAllowlistOptions,
  RendererNavigationGuardOptions,
  StrictInlineWindowGuardOptions,
  WindowNavigationGuardLogger,
} from "./contract.js";

/**
 * 校验本地 renderer 窗口允许加载的导航 URL：仅允许 `about:blank`、开发服务器同源 URL
 * 以及签名包 `out/renderer/` 目录下的本地 `file://` 文档。
 */
export function isAllowedRendererNavigationUrl(
  targetUrl: string,
  options: RendererNavigationAllowlistOptions,
): boolean {
  let parsed: URL;
  try {
    parsed = new URL(targetUrl);
  } catch {
    return false;
  }
  if (parsed.protocol === "about:" && targetUrl === "about:blank") {
    return true;
  }
  if (!options.isPackaged && options.devRendererUrl) {
    try {
      const devOrigin = new URL(options.devRendererUrl).origin;
      if (parsed.origin === devOrigin) {
        return true;
      }
    } catch {
      // ignore invalid ELECTRON_RENDERER_URL
    }
  }
  if (parsed.protocol === "file:") {
    try {
      const targetPath = resolve(fileURLToPath(parsed));
      const baseDir =
        process.platform === "win32"
          ? options.mainRendererDir.toLowerCase()
          : options.mainRendererDir;
      const normalizedTarget = process.platform === "win32" ? targetPath.toLowerCase() : targetPath;
      const rel = relative(baseDir, normalizedTarget);
      return rel !== "" && !rel.startsWith("..") && !isAbsolute(rel);
    } catch {
      return false;
    }
  }
  return false;
}

function attachWindowOpenDenyHandler(
  webContents: WebContents,
  options: {
    label: string;
    logger: WindowNavigationGuardLogger;
  },
): void {
  webContents.setWindowOpenHandler?.((details) => {
    options.logger.warn(`[${options.label}] blocked unexpected window.open`, {
      url: details.url,
    });
    return { action: "deny" };
  });
}

/**
 * 为本地 renderer 窗口（主窗 / 资源管理器 / 更新弹窗 / 面板）统一挂载外链弹窗拦截与导航白名单守卫。
 */
export function attachRendererWindowNavigationGuards(
  webContents: WebContents | null | undefined,
  options: RendererNavigationGuardOptions,
): void {
  if (!webContents) {
    return;
  }
  attachWindowOpenDenyHandler(webContents, options);
  webContents.on?.("will-navigate", (event, targetUrl) => {
    if (!isAllowedRendererNavigationUrl(targetUrl, options)) {
      options.logger.warn(`[${options.label}] blocked unexpected navigation`, {
        targetUrl,
      });
      event.preventDefault();
    }
  });
}

/**
 * 为纯 `data:text/html` 内联弹窗（About / 强制升级提示 / Endpoint 提示）禁止全部弹窗与后续跳转。
 */
export function attachStrictInlineWindowGuards(
  webContents: WebContents | null | undefined,
  options: StrictInlineWindowGuardOptions,
): void {
  if (!webContents) {
    return;
  }
  attachWindowOpenDenyHandler(webContents, options);
  webContents.on?.("will-navigate", (event, targetUrl) => {
    if (!targetUrl.startsWith("data:text/html")) {
      options.logger.warn(`[${options.label}] blocked unexpected inline-modal navigation`, {
        targetUrl,
      });
      event.preventDefault();
    }
  });
}
