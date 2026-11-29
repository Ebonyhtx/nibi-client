/**
 * 预装工具管理面（帮助 → 预装工具）的 IPC 装配。
 *
 * 数据通道按 NIBI 既有 Dialog 惯例：renderer invoke（GetPreinstalledToolsState /
 * RemovePreinstalledToolEntry）直答 Main；原生菜单的 ShowPreinstalledTools 命令由
 * desktopCommandHandlers 以 OpenPreinstalledToolsDialog 事件发给目标窗口。
 *
 * 发布身份与 Host 注入同一套解析（runtimeEnv + 安装包身份），保证管理面展示/移除的
 * 目录就是 Agent PATH 前置的那个 bin。
 */
import { ipcMain } from "electron";
import { NIBI_PRODUCT_FLAVOR, PlatformChannels, resolveNibiRuntimeEnv } from "@nibi/shared";
import { resolvePreinstalledToolsRelease } from "@nibi/shared/preinstalled-tools";
import { getNibiDataRootDir } from "@nibi/services/node";
import {
  readPreinstalledToolsState,
  removePreinstalledToolEntries,
  PreinstalledToolsCatalogUnavailableError,
} from "./desktopPreinstalledTools.js";
import {
  preparePreinstalledToolDownload,
  PreinstalledToolDownloadFailure,
} from "./desktopPreinstalledToolsDownload.js";

export function registerPreinstalledToolsIpcHandlers(options: {
  logger: {
    info: (...args: unknown[]) => void;
    warn: (...args: unknown[]) => void;
  };
}): void {
  const resolveRelease = () =>
    resolvePreinstalledToolsRelease({
      runtimeEnv: resolveNibiRuntimeEnv(process.env),
      productFlavor: NIBI_PRODUCT_FLAVOR,
    });
  ipcMain.handle(PlatformChannels.GetPreinstalledToolsState, async () => {
    const release = resolveRelease();
    const state = await readPreinstalledToolsState({
      dataRoot: getNibiDataRootDir(),
      release,
    });
    options.logger.info(
      `[preinstalled-tools] state: release=${release} catalogAvailable=${state.catalogAvailable} cdnConfigured=${state.cdnConfigured} tools=${state.tools?.length ?? "unknown"}`,
    );
    return state;
  });
  ipcMain.handle(PlatformChannels.RemovePreinstalledToolEntry, async (_event, toolId: string) => {
    if (typeof toolId !== "string" || toolId.length === 0) {
      throw new Error("移除入口需要非空 toolId");
    }
    const release = resolveRelease();
    try {
      const result = await removePreinstalledToolEntries({
        dataRoot: getNibiDataRootDir(),
        release,
        toolId,
      });
      options.logger.info(
        `[preinstalled-tools] removed entries for ${toolId}: ${result.removedEntryNames.join(", ")}`,
      );
      return result;
    } catch (error) {
      if (error instanceof PreinstalledToolsCatalogUnavailableError) {
        // fail-safe 有意为之的拒绝：清单不可用时不回收任何入口/目录，原样报给 UI 呈现。
        options.logger.warn(`[preinstalled-tools] removal refused for ${toolId}: ${error.message}`);
      } else {
        options.logger.warn(`[preinstalled-tools] removal failed for ${toolId}`, error);
      }
      throw error;
    }
  });
  ipcMain.handle(PlatformChannels.DownloadPreinstalledTool, async (_event, toolId: string) => {
    if (typeof toolId !== "string" || toolId.length === 0) {
      throw new Error("下载归档需要非空 toolId");
    }
    const release = resolveRelease();
    try {
      const result = await preparePreinstalledToolDownload({
        dataRoot: getNibiDataRootDir(),
        release,
        toolId,
        log: {
          warn: (message, details) =>
            options.logger.warn(`[preinstalled-tools] ${message}`, details),
        },
      });
      options.logger.info(
        `[preinstalled-tools] downloaded archive for ${toolId}: ${result.archivePath} (${result.sizeBytes} bytes)`,
      );
      return result;
    } catch (error) {
      if (error instanceof PreinstalledToolsCatalogUnavailableError) {
        options.logger.warn(
          `[preinstalled-tools] download refused for ${toolId}: ${error.message}`,
        );
      } else if (error instanceof PreinstalledToolDownloadFailure) {
        options.logger.warn(
          `[preinstalled-tools] download failed for ${toolId} (${error.kind}): ${error.message}`,
        );
      } else {
        options.logger.warn(`[preinstalled-tools] download failed for ${toolId}`, error);
      }
      throw error;
    }
  });
}
