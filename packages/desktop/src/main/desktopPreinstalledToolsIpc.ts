/**
 * 预装工具管理面（帮助 → 预装工具）的 IPC 装配。
 *
 * 数据通道按 NIBI 既有 Dialog 惯例：renderer invoke（GetPreinstalledToolsState /
 * RemovePreinstalledToolEntry / DownloadPreinstalledTool / InstallPreinstalledTool）直答
 * Main；原生菜单的 ShowPreinstalledTools 命令由 desktopCommandHandlers 以
 * OpenPreinstalledToolsDialog 事件发给目标窗口。安装事务的进度经
 * PreinstalledToolInstallProgress 事件投给发起窗口。
 *
 * 发布身份与 Host 注入同一套解析（runtimeEnv + 安装包身份），保证管理面展示/移除的
 * 目录就是 Agent PATH 前置的那个 bin。
 */
import { ipcMain, type IpcMainInvokeEvent } from "electron";
import { NIBI_PRODUCT_FLAVOR, PlatformChannels, resolveNibiRuntimeEnv } from "@nibi/shared";
import { resolvePreinstalledToolsRelease } from "@nibi/shared/preinstalled-tools";
import { getNibiDataRootDir } from "@nibi/services/node";
import {
  readPreinstalledToolsState,
  removePreinstalledToolEntries,
  PreinstalledToolsCatalogUnavailableError,
} from "./desktopPreinstalledTools.js";
import {
  installPreinstalledTool,
  PreinstalledToolInstallPhaseError,
} from "./desktopPreinstalledToolsInstall.js";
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
  ipcMain.handle(PlatformChannels.InstallPreinstalledTool, async (event: IpcMainInvokeEvent, toolId: string) => {
    if (typeof toolId !== "string" || toolId.length === 0) {
      throw new Error("安装预装工具需要非空 toolId");
    }
    const release = resolveRelease();
    const reportProgress = (progress: unknown) => {
      // 进度只投给发起安装的窗口（多窗口下不广播）；窗口关了就静默停止投递。
      if (!event.sender.isDestroyed()) {
        event.sender.send(PlatformChannels.PreinstalledToolInstallProgress, progress);
      }
    };
    try {
      // Windows 上 shim 在场 → shim 形态入口；不在场 → sh 脚本回退（登记链同一决策）。
      // runtimeEnv（经 desktopElectronApp 触及 electron app）按需加载：部分 main 单测只
      // mock 被测模块直接需要的 Electron API，静态引入会把 app 缺失带进无关测试的模块图
      // （desktopRuntimeEnv 自身对 @nibi/server/remote 也是同一 lazy-import 口径）。
      const { resolvePreinstalledEntryShimPath } = await import("./desktopRuntimeEnv.js");
      const shimSource =
        process.platform === "win32" ? (resolvePreinstalledEntryShimPath() ?? null) : null;
      const result = await installPreinstalledTool({
        dataRoot: getNibiDataRootDir(),
        release,
        toolId,
        shimSource,
        log: {
          warn: (message, details) =>
            options.logger.warn(`[preinstalled-tools] ${message}`, details),
          info: (message) => options.logger.info(message),
        },
        onProgress: reportProgress,
      });
      options.logger.info(
        `[preinstalled-tools] installed ${toolId} ${result.version} (${result.entryForm} entries: ${result.entryNames.join(", ")}) → ${result.installDir}`,
      );
      return { status: "ok", result } as const;
    } catch (error) {
      const failure =
        error instanceof PreinstalledToolInstallPhaseError
          ? {
              phase: error.phase,
              kind: error.kind,
              message: error.message,
            }
          : {
              phase: "catalog-write" as const,
              message: error instanceof Error ? error.message : String(error),
            };
      options.logger.warn(
        `[preinstalled-tools] install failed for ${toolId} (phase=${failure.phase}${failure.kind ? ` kind=${failure.kind}` : ""}): ${failure.message}`,
        error,
      );
      return { status: "failed", failure } as const;
    }
  });
}
