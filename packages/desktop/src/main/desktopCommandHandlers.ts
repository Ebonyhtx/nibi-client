import { getPluginSandboxHost } from "./pluginSandbox/index.js";
/* eslint-disable max-lines -- 桌面命令分发需要共享窗口与平台上下文，集中维护更便于一致性 */
import { readNibiStdioTapDevState, setNibiStdioTapDevEnabled } from "@nibi/services/node";
import {
  buildNibiEndpointUrls,
  DEFAULT_NIBI_ENDPOINT_ORIGIN,
  DesktopCommandIds,
  NIBI_MEMBERSHIP_WEBVIEW_PARTITION,
  TEST_NIBI_ENDPOINT_ORIGIN,
  getCommunityUrlFromConfigs,
  getFeedbackUrlFromConfig,
  normalizeNibiEndpointOrigin,
  PlatformChannels,
  resolveHelpAppConfig,
  resolveNibiEndpointOrigin,
  NIBI_ENV,
  NIBI_PRODUCT_FLAVOR,
  type AppSettings,
  type DesktopCommandId,
  type Locale,
} from "@nibi/shared";
import type { MessageBoxOptions } from "electron";
import { app, BrowserWindow, dialog, session, shell } from "electron";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { showAboutDialog } from "./about.js";
import { attachStrictInlineWindowGuards } from "./window-navigation-guards/index.js";
import { resolveSecondaryWindowBackgroundColor } from "./desktopWindowChrome.js";
import { reloadRendererInDevelopment } from "./desktopDevRelaunch.js";
import { checkForUpdateMenuClick } from "./autoUpdater.js";
import { resolveCuaOsSupport } from "./cuaOsSupport.js";
import { syncWindowControlsOverlayForZoomLevel } from "./desktopWindowButtonPosition.js";
import {
  DEFAULT_DESKTOP_WINDOW_HEIGHT,
  DEFAULT_DESKTOP_WINDOW_WIDTH,
} from "./desktopWindowSize.js";
import {
  clampDesktopZoomLevel,
  resolveDesktopZoomFactorForLevel,
  resolveDesktopZoomLevelFromFactor,
} from "./desktopZoom.js";
import { exportLogs } from "./exportLogs.js";
import { openResourceManager } from "./resourceManagerWindow.js";

export const HELP_TOGGLE_DEV_TOOLS_MENU_ID = "help.toggle-dev-tools";
export const HELP_TOGGLE_NIBI_STDIO_TAP_MENU_ID = "help.toggle-nibi-stdio-tap";
const NIBI_ENDPOINT_PROMPT_WIDTH = 460;
const NIBI_ENDPOINT_PROMPT_HEIGHT = 210;

async function openSafeExternalUrl(url: string): Promise<void> {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return;
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return;
  }
  await shell.openExternal(url);
}
function resolveTargetWindow(senderWindow?: BrowserWindow | null) {
  if (senderWindow && !senderWindow.isDestroyed()) {
    return senderWindow;
  }

  return BrowserWindow.getFocusedWindow() ?? BrowserWindow.getAllWindows()[0] ?? null;
}
export function updateDesktopZoomLevel(
  targetWindow: BrowserWindow | null | undefined,
  action: "reset" | "in" | "out",
) {
  if (!targetWindow || targetWindow.isDestroyed()) {
    return;
  }

  const currentLevel = resolveDesktopZoomLevelFromFactor(targetWindow.webContents.getZoomFactor());
  const nextLevel =
    action === "reset" ? 0 : clampDesktopZoomLevel(currentLevel + (action === "in" ? 1 : -1));

  // 系统缩放快捷键需要可用，但不能无限放大/缩小导致界面失控。
  // Electron zoomLevel 的真实比例是 1.2^level；这里改用 zoomFactor，保证每档统一为 1.1。
  targetWindow.webContents.setZoomFactor(resolveDesktopZoomFactorForLevel(nextLevel));
  syncWindowControlsOverlayForZoomLevel(targetWindow, nextLevel);
  targetWindow.webContents.send(PlatformChannels.DesktopZoomLevelChanged, { zoomLevel: nextLevel });
  return nextLevel;
}

function showMessageBoxWithOptionalParent(
  parentWindow: BrowserWindow | null | undefined,
  options: MessageBoxOptions,
) {
  return parentWindow
    ? dialog.showMessageBox(parentWindow, options)
    : dialog.showMessageBox(options);
}

// 崩溃恢复重启去重：一次事故只允许一次紧急重启、一个恢复弹窗。
let crashRestartRequested = false;
let crashRecoveryDialogOpen = false;

// 弹窗文案是主进程模块内常量：崩溃后 renderer 可能已无法完成 i18n 初始化，
// 原生弹窗只能由 Main 按当前界面语言自行解析。
const CRASH_RECOVERY_MESSAGES: Record<
  Locale,
  { message: string; detail: string; restart: string; later: string }
> = {
  "zh-CN": {
    message: "应用界面已崩溃",
    detail: "可以重启 NIBI 继续使用。所有应用窗口将关闭，未保存的内容可能丢失。",
    restart: "重启应用",
    later: "稍后",
  },
  "en-US": {
    message: "The app interface has crashed",
    detail:
      "You can restart NIBI to continue. All app windows will close, and unsaved content may be lost.",
    restart: "Restart app",
    later: "Later",
  },
  "ja-JP": {
    message: "アプリの画面がクラッシュしました",
    detail:
      "NIBI を再起動して続きを利用できます。すべてのアプリ ウィンドウが閉じられ、保存されていない内容は失われる可能性があります。",
    restart: "アプリを再起動",
    later: "後で",
  },
  "ko-KR": {
    message: "앱 화면이 중단되었습니다",
    detail:
      "NIBI를 다시 시작하여 계속 사용할 수 있습니다. 모든 앱 창이 닫히며 저장하지 않은 내용은 손실될 수 있습니다.",
    restart: "앱 다시 시작",
    later: "나중에",
  },
  "ru-RU": {
    message: "Интерфейс приложения аварийно завершился",
    detail:
      "Можно перезапустить NIBI, чтобы продолжить работу. Все окна приложения будут закрыты, несохранённое содержимое может быть потеряно.",
    restart: "Перезапустить приложение",
    later: "Позже",
  },
  "es-ES": {
    message: "La ventana de la aplicación se ha bloqueado",
    detail:
      "Reinicia NIBI para continuar. Se cerrarán todas las ventanas de la aplicación y es posible que se pierdan los cambios no guardados.",
    restart: "Reiniciar aplicación",
    later: "Más tarde",
  },
  "pt-BR": {
    message: "A janela do aplicativo travou",
    detail:
      "Reinicie o NIBI para continuar. Todas as janelas do aplicativo serão fechadas e alterações não salvas podem ser perdidas.",
    restart: "Reiniciar aplicativo",
    later: "Mais tarde",
  },
  "hi-IN": {
    message: "ऐप विंडो क्रैश हो गई है",
    detail:
      "जारी रखने के लिए NIBI को रीस्टार्ट करें। सभी ऐप विंडो बंद हो जाएँगी और बिना सहेजे बदलाव खो सकते हैं।",
    restart: "ऐप रीस्टार्ट करें",
    later: "बाद में",
  },
  "id-ID": {
    message: "Jendela aplikasi mengalami crash",
    detail:
      "Mulai ulang NIBI untuk melanjutkan. Semua jendela aplikasi akan ditutup dan perubahan yang belum disimpan mungkin hilang.",
    restart: "Mulai ulang aplikasi",
    later: "Nanti",
  },
  "tr-TR": {
    message: "Uygulama penceresi çöktü",
    detail:
      "Devam etmek için NIBI'u yeniden başlatın. Tüm uygulama pencereleri kapanacak ve kaydedilmemiş değişiklikler kaybolabilir.",
    restart: "Uygulamayı yeniden başlat",
    later: "Daha sonra",
  },
};

/**
 * 崩溃后的紧急重启：一次 `app.relaunch()` + `app.exit(0)`。
 * 崩溃后 renderer 或 Host 可能无法完成退出屏障；用户选择紧急重启时直接退出，
 * 不再走普通 quit 的确认和清理等待，否则重启按钮仍可能卡住。
 */
export function restartAppAfterCrash(logger: { info: (...args: unknown[]) => void }) {
  if (crashRestartRequested) return;
  crashRestartRequested = true;
  try {
    logger.info("[crash-recovery] restarting application");
    app.relaunch();
    app.exit(0);
  } catch (error) {
    crashRestartRequested = false;
    throw error;
  }
}

/**
 * renderer 崩溃后的原生恢复弹窗（Main 是重启动作与原生弹窗的唯一 owner）。
 * 四重 guard 防叠加：弹窗已打开 / 已请求重启 / 窗口已销毁 / 应用退出中；
 * 响应到达时还要复查 `webContents.isCrashed()`——弹窗等待期间用户可能已关窗、
 * 刷新或退出，旧响应不能再重启一个已恢复的实例。
 */
export async function showRendererCrashDialog(options: {
  window: BrowserWindow;
  locale: Locale;
  isQuitting: () => boolean;
  logger: { info: (...args: unknown[]) => void; error: (...args: unknown[]) => void };
}): Promise<void> {
  const { window: win, logger } = options;
  if (crashRecoveryDialogOpen || crashRestartRequested || win.isDestroyed() || options.isQuitting())
    return;
  crashRecoveryDialogOpen = true;
  try {
    const messages = CRASH_RECOVERY_MESSAGES[options.locale];
    if (win.isMinimized()) win.restore();
    win.show();
    const result = await dialog.showMessageBox(win, {
      type: "error",
      title: "NIBI",
      message: messages.message,
      detail: messages.detail,
      buttons: [messages.restart, messages.later],
      defaultId: 0,
      cancelId: 1,
      noLink: true,
    });
    if (
      result.response === 0 &&
      !win.isDestroyed() &&
      win.webContents.isCrashed() &&
      !options.isQuitting()
    ) {
      restartAppAfterCrash(logger);
    }
  } catch (error) {
    logger.error("[crash-recovery] recovery dialog failed:", error);
  } finally {
    crashRecoveryDialogOpen = false;
  }
}

/**
 * 主业务窗口的崩溃判定接线（网页 guest / 辅助窗口不注册）。
 * 判定阈值不可变：clean-exit 一律忽略；killed 仅在 exitCode === 0 时忽略。
 * Electron 在部分平台把 forcefullyCrashRenderer 报成 killed + 非零退出码，
 * 不能把所有 killed 当作正常退出，否则真实 renderer 崩溃仍没有重启入口。
 */
export function registerMainWindowCrashRecovery(options: {
  window: BrowserWindow;
  getLocale: () => Locale;
  isQuitting: () => boolean;
  logger: { info: (...args: unknown[]) => void; error: (...args: unknown[]) => void };
}): void {
  options.window.webContents.on("render-process-gone", (_event, details) => {
    if (details.reason === "clean-exit" || (details.reason === "killed" && details.exitCode === 0))
      return;
    void showRendererCrashDialog({
      window: options.window,
      locale: options.getLocale(),
      isQuitting: options.isQuitting,
      logger: options.logger,
    });
  });
}
async function clearAllDataAndRelaunch(options: {
  credentialsDir: string;
  logger: {
    info: (...args: unknown[]) => void;
    error: (...args: unknown[]) => void;
  };
}) {
  // 这里没有 UI locale 上下文，按 OS 语言给双语；上游原本只有英文按钮 + 中文正文。
  const zh = app.getLocale().toLowerCase().startsWith("zh");
  const { response } = await dialog.showMessageBox({
    type: "warning",
    buttons: zh ? ["取消", "清除全部"] : ["Cancel", "Clear All"],
    defaultId: 0,
    cancelId: 0,
    title: zh ? "清除全部数据" : "Clear All Data",
    message: zh ? "确定要清除所有数据吗？" : "Clear all data?",
    detail: zh
      ? "将删除 ~/.nibi/v2（配置、凭据、日志）和浏览器缓存（localStorage）。操作不可恢复，清除后应用将自动重启。"
      : "Deletes ~/.nibi/v2 (config, credentials, logs) and browser cache (localStorage). This cannot be undone; the app restarts afterwards.",
  });
  if (response !== 1) {
    return;
  }

  await getPluginSandboxHost()?.clearBrowserData();
  const { rm } = await import("node:fs/promises");
  try {
    await rm(options.credentialsDir, { recursive: true, force: true });
    options.logger.info("[clear-all-data] deleted ~/.nibi/v2");
  } catch (error) {
    options.logger.error("[clear-all-data] failed to delete ~/.nibi/v2:", error);
  }

  for (const win of BrowserWindow.getAllWindows()) {
    try {
      await win.webContents.executeJavaScript("localStorage.clear()");
    } catch {
      // 窗口可能已经销毁，忽略
    }
  }

  try {
    const session = BrowserWindow.getAllWindows()[0]?.webContents.session;
    if (session) {
      await session.clearStorageData();
      options.logger.info("[clear-all-data] cleared session storage data");
    }
  } catch (error) {
    options.logger.error("[clear-all-data] failed to clear session data:", error);
  }

  // 开发态重启会留下一个没有 dev server 的空白窗口；重载渲染进程即可（凭据已删）。
  if (reloadRendererInDevelopment(options.logger)) {
    return;
  }
  app.relaunch();
  app.exit(0);
}

export async function clearMembershipWebviewStorage(options: {
  logger: {
    info: (...args: unknown[]) => void;
    warn: (...args: unknown[]) => void;
  };
}) {
  try {
    // 会员购买页使用独立持久 partition，默认窗口 session.clearStorageData()
    // 不会覆盖；退出登录/清理数据时必须显式清除，避免旧账号的站点会话 Cookie
    // 被下一次打开购买页时读到。
    await session.fromPartition(NIBI_MEMBERSHIP_WEBVIEW_PARTITION).clearStorageData();
    options.logger.info("[membership-webview] cleared persistent partition storage");
  } catch (error) {
    options.logger.warn(
      "[membership-webview] failed to clear persistent partition storage:",
      error,
    );
  }
}

async function fetchRemoteAppConfig(fetchRemoteConfig?: () => Promise<unknown>): Promise<unknown> {
  if (!fetchRemoteConfig) throw new Error("Help config reader is unavailable");
  return fetchRemoteConfig();
}

export function resolveLocalAppConfigPath(options?: {
  appPath?: string;
  isPackaged?: boolean;
  resourcesPath?: string;
}): string {
  const isPackaged = options?.isPackaged ?? app.isPackaged;
  if (isPackaged) {
    // app.getAppPath() 在正式包中指向 resources/app.asar，向上两级后会误读
    // Contents/config。内置配置由 electron-builder 放在 resources/config，必须从 resourcesPath 解析。
    return join(options?.resourcesPath ?? process.resourcesPath, "config/default.json");
  }
  return join(options?.appPath ?? app.getAppPath(), "../../config/default.json");
}

async function readLocalAppConfig(readLocalConfig?: () => unknown): Promise<unknown> {
  const localConfigPath = resolveLocalAppConfigPath();
  return readLocalConfig?.() ?? JSON.parse(await readFile(localConfigPath, "utf-8"));
}

async function resolveRemoteAppConfigValue(options: {
  fetchRemoteConfig?: () => Promise<unknown>;
  readLocalConfig?: () => unknown;
  resolveFromConfig: (config: unknown) => string | undefined;
  logPrefix: "feedback" | "community";
  logger: {
    warn: (...args: unknown[]) => void;
  };
}): Promise<string | undefined> {
  try {
    const remoteConfig = await fetchRemoteAppConfig(options.fetchRemoteConfig);
    const remoteResolvedValue = options.resolveFromConfig(remoteConfig);
    if (remoteResolvedValue) {
      return remoteResolvedValue;
    }
  } catch (error) {
    options.logger.warn(`[${options.logPrefix}] failed to fetch remote config:`, error);
  }

  try {
    const localConfig = await readLocalAppConfig(options.readLocalConfig);
    const localResolvedValue = options.resolveFromConfig(localConfig);
    if (localResolvedValue) {
      return localResolvedValue;
    }
  } catch (error) {
    options.logger.warn(`[${options.logPrefix}] failed to read local config:`, error);
  }

  return undefined;
}

export async function resolveFeedbackUrl(options: {
  fetchRemoteConfig?: () => Promise<unknown>;
  readLocalConfig?: () => unknown;
  logger: {
    warn: (...args: unknown[]) => void;
  };
}): Promise<string | undefined> {
  return resolveRemoteAppConfigValue({
    ...options,
    logPrefix: "feedback",
    resolveFromConfig: getFeedbackUrlFromConfig,
  });
}

export async function resolveCommunityUrl(options: {
  locale: Locale;
  fetchRemoteConfig?: () => Promise<unknown>;
  readLocalConfig?: () => unknown;
  logger: {
    warn: (...args: unknown[]) => void;
  };
}): Promise<string | undefined> {
  let remoteConfig: unknown;
  try {
    remoteConfig = await fetchRemoteAppConfig(options.fetchRemoteConfig);
  } catch (error) {
    options.logger.warn("[community] failed to fetch remote config:", error);
  }

  let localConfig: unknown;
  try {
    localConfig = await readLocalAppConfig(options.readLocalConfig);
  } catch (error) {
    options.logger.warn("[community] failed to read local config:", error);
  }

  return getCommunityUrlFromConfigs(remoteConfig, localConfig, options.locale);
}

async function openFeedback(
  logger: { warn: (...args: unknown[]) => void; error: (...args: unknown[]) => void },
  targetWindow?: BrowserWindow | null,
  fetchRemoteConfig?: () => Promise<unknown>,
) {
  let remoteConfig: unknown;
  let localConfig: unknown;
  try {
    remoteConfig = await fetchRemoteAppConfig(fetchRemoteConfig);
  } catch (error) {
    logger.warn("[feedback] failed to fetch remote config:", error);
  }
  try {
    localConfig = await readLocalAppConfig();
  } catch (error) {
    logger.warn("[feedback] failed to read local config:", error);
  }
  const config = resolveHelpAppConfig(remoteConfig, localConfig);
  if (!config.feedback_use_external_form) {
    resolveTargetWindow(targetWindow)?.webContents.send(PlatformChannels.OpenFeedbackDialog);
    return;
  }
  if (config.feedback_url) await openSafeExternalUrl(config.feedback_url);
}

async function openCommunity(
  locale: Locale,
  logger: {
    warn: (...args: unknown[]) => void;
    error: (...args: unknown[]) => void;
  },
  fetchRemoteConfig?: () => Promise<unknown>,
) {
  const communityUrl = await resolveCommunityUrl({ locale, logger, fetchRemoteConfig });
  if (!communityUrl) {
    logger.warn("[community] community_urls is missing from both remote and local config");
    return;
  }
  await openSafeExternalUrl(communityUrl);
}

async function promptCustomNibiEndpoint(
  targetWindow: BrowserWindow | null | undefined,
  currentValue: string,
): Promise<string | undefined> {
  return showNibiEndpointPromptWindow({
    currentValue,
    parentWindow: targetWindow && !targetWindow.isDestroyed() ? targetWindow : undefined,
  });
}

function escapeHtmlAttribute(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/"/g, "&quot;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
}

function buildNibiEndpointPromptHtml(currentValue: string): string {
  const value = escapeHtmlAttribute(currentValue);
  return `<!doctype html>
<html>
  <head>
    <meta charset="utf-8" />
    <title>NIBI Endpoint</title>
    <style>
      :root {
        color-scheme: light dark;
        background: #fcf9f2;
        color: #1c2b42;
      }
      @media (prefers-color-scheme: dark) {
        :root {
          background: #181714;
          color: #e6e0d6;
        }
      }
      body { margin: 0; padding: 20px; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; }
      label { display: block; margin-bottom: 8px; font-size: 13px; font-weight: 600; }
      input { box-sizing: border-box; width: 100%; height: 34px; padding: 6px 8px; font: inherit; }
      .hint { margin-top: 8px; opacity: 0.72; font-size: 12px; }
      .actions { display: flex; justify-content: flex-end; gap: 8px; margin-top: 20px; }
      button { min-width: 78px; height: 30px; font: inherit; }
    </style>
  </head>
  <body>
    <form id="form">
      <label for="endpoint">NIBI endpoint origin</label>
      <input id="endpoint" value="${value}" placeholder="https://api.example.com" spellcheck="false" />
      <div class="hint">Use an http or https origin, for example https://api.example.com.</div>
      <div class="actions">
        <button id="cancel" type="button">Cancel</button>
        <button type="submit">Save</button>
      </div>
    </form>
    <script>
      const input = document.getElementById("endpoint");
      const submit = (value) => { document.title = "nibi-endpoint-submit:" + encodeURIComponent(value); };
      document.getElementById("form").addEventListener("submit", (event) => {
        event.preventDefault();
        submit(input.value);
      });
      document.getElementById("cancel").addEventListener("click", () => {
        document.title = "nibi-endpoint-cancel";
      });
      input.focus();
      input.select();
    </script>
  </body>
</html>`;
}

function showNibiEndpointPromptWindow(options: {
  currentValue: string;
  parentWindow?: BrowserWindow;
}): Promise<string | undefined> {
  return new Promise((resolve) => {
    let settled = false;
    const promptWindow = new BrowserWindow({
      width: NIBI_ENDPOINT_PROMPT_WIDTH,
      height: NIBI_ENDPOINT_PROMPT_HEIGHT,
      parent: options.parentWindow,
      modal: Boolean(options.parentWindow),
      resizable: false,
      minimizable: false,
      maximizable: false,
      backgroundColor: resolveSecondaryWindowBackgroundColor(),
      title: "NIBI Endpoint",
      webPreferences: {
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: true,
      },
    });
    attachStrictInlineWindowGuards(promptWindow.webContents, {
      label: "nibi-endpoint-prompt",
      logger: { warn: (...args) => console.warn(...args) },
    });

    const finish = (value: string | undefined) => {
      if (settled) {
        return;
      }
      settled = true;
      resolve(value);
      if (!promptWindow.isDestroyed()) {
        promptWindow.close();
      }
    };

    promptWindow.on("closed", () => finish(undefined));
    promptWindow.on("page-title-updated", (event, title) => {
      if (title === "nibi-endpoint-cancel") {
        event.preventDefault();
        finish(undefined);
        return;
      }
      if (!title.startsWith("nibi-endpoint-submit:")) {
        return;
      }
      event.preventDefault();
      finish(decodeURIComponent(title.slice("nibi-endpoint-submit:".length)));
    });

    // Electron 菜单命令在主进程触发，调用 renderer 的 window.prompt 可能被禁用或没有焦点，表现为点击无反应。
    // 这里改为主进程创建受控 modal 输入窗，确保 Custom... 始终有可见交互入口。
    void promptWindow.loadURL(
      `data:text/html;charset=utf-8,${encodeURIComponent(
        buildNibiEndpointPromptHtml(options.currentValue),
      )}`,
    );
  });
}

async function setNibiEndpointOverride(options: {
  value: string | undefined;
  settingService: { update(patch: { nibiEndpointOrigin?: string | undefined }): Promise<void> };
  onNibiEndpointChanged: () => Promise<void> | void;
  logger: { warn: (...args: unknown[]) => void };
}) {
  if (NIBI_ENV === "production") {
    return;
  }
  const normalized = options.value ? normalizeNibiEndpointOrigin(options.value) : undefined;
  await options.settingService.update({ nibiEndpointOrigin: normalized });
  await options.onNibiEndpointChanged();
}

async function persistDesktopZoomLevel(options: {
  zoomLevel: number;
  logger: { warn: (...args: unknown[]) => void };
  settingService: { update(patch: Pick<AppSettings, "desktopZoomLevel">): Promise<void> };
}) {
  try {
    // 桌面缩放命令原本只改当前 BrowserWindow，重启后没有任何恢复来源。
    // 这里在命令成功后把夹取后的档位写入 setting.json，让快捷键、View 菜单和侧边栏菜单共享同一持久化事实源。
    await options.settingService.update({ desktopZoomLevel: options.zoomLevel });
  } catch (error) {
    options.logger.warn("[desktop-zoom] persist zoom level failed:", error);
  }
}

function toggleNibiStdioTapDevProxy(options: {
  logger: { info: (...args: unknown[]) => void };
  updateNibiStdioTapDevMenuState: () => void;
}) {
  const current = readNibiStdioTapDevState();
  const next = setNibiStdioTapDevEnabled(!current.enabled);
  options.updateNibiStdioTapDevMenuState();
  options.logger.info("[stdio-tap] dev proxy toggled", {
    enabled: next.enabled,
    visible: next.visible,
    logDir: next.logDir,
  });
}

function resolveChangelogUrl(
  locale: Locale,
  endpointOrigin = DEFAULT_NIBI_ENDPOINT_ORIGIN,
): string {
  // 帮助菜单里的外链以前只有固定英文地址，切到中文界面后仍会落到英文 changelog。
  // 这里统一收口到主进程按当前应用语言分流，避免菜单模板里手写分支后续再出现多处不一致。
  const origin = buildNibiEndpointUrls(endpointOrigin).origin;
  return locale === "zh-CN" ? `${origin}/cn/changelog` : `${origin}/en/changelog`;
}

export async function openChangelog(locale: Locale, endpointOrigin = DEFAULT_NIBI_ENDPOINT_ORIGIN) {
  await openSafeExternalUrl(resolveChangelogUrl(locale, endpointOrigin));
}

async function resolveCurrentNibiEndpointOrigin(settingService: {
  get(): Promise<{ nibiEndpointOrigin?: string }>;
  envBaseOrigin?: string | null;
}): Promise<string> {
  const settings = await settingService.get();
  return resolveNibiEndpointOrigin({
    env: NIBI_ENV,
    envBaseOrigin: settingService.envBaseOrigin,
    overrideOrigin: settings.nibiEndpointOrigin,
  });
}

export async function executeDesktopCommand(options: {
  command: DesktopCommandId;
  fetchHelpConfig?: () => Promise<unknown>;
  senderWindow?: BrowserWindow | null;
  logger: {
    info: (...args: unknown[]) => void;
    warn: (...args: unknown[]) => void;
    error: (...args: unknown[]) => void;
  };
  updateNibiStdioTapDevMenuState: () => void;
  onDesktopZoomChanged?: (zoomLevel: number) => Promise<void> | void;
  onNibiEndpointChanged: () => Promise<void> | void;
  onRelaunchApp: () => Promise<void>;
  settingService: {
    get(): Promise<Pick<AppSettings, "nibiEndpointOrigin" | "desktopZoomLevel">>;
    update(
      patch: Partial<Pick<AppSettings, "nibiEndpointOrigin" | "desktopZoomLevel">>,
    ): Promise<void>;
  };
  nibiEndpointEnvBaseOrigin?: string | null;
  credentialsDir: string;
  currentApplicationLocale: Locale;
}) {
  const targetWindow = resolveTargetWindow(options.senderWindow);
  options.logger.info(
    `[desktop-command] execute ${options.command} windowId=${targetWindow?.id ?? "<none>"}`,
  );

  switch (options.command) {
    case DesktopCommandIds.NewTask:
      targetWindow?.webContents.send(PlatformChannels.NewTask);
      return;
    case DesktopCommandIds.OpenWorkspace:
      targetWindow?.webContents.send(PlatformChannels.OpenWorkspace);
      return;
    case DesktopCommandIds.CloseActiveContext:
      targetWindow?.webContents.send(PlatformChannels.CloseActiveContextRequest);
      return;
    case DesktopCommandIds.CloseWindow:
      targetWindow?.close();
      return;
    case DesktopCommandIds.MinimizeWindow:
      targetWindow?.minimize();
      return;
    case DesktopCommandIds.ToggleMaximizeWindow:
      if (targetWindow?.isMaximized()) {
        targetWindow.unmaximize();
      } else {
        targetWindow?.maximize();
      }
      return;
    case DesktopCommandIds.ToggleFullScreen:
      if (targetWindow) {
        targetWindow.setFullScreen(!targetWindow.isFullScreen());
      }
      return;
    case DesktopCommandIds.ResetWindowSize:
      if (targetWindow) {
        if (targetWindow.isFullScreen()) targetWindow.setFullScreen(false);
        if (targetWindow.isMaximized()) targetWindow.unmaximize();
        targetWindow.setSize(DEFAULT_DESKTOP_WINDOW_WIDTH, DEFAULT_DESKTOP_WINDOW_HEIGHT, true);
      }
      return;
    case DesktopCommandIds.ResetZoom:
      {
        const nextZoomLevel = updateDesktopZoomLevel(targetWindow, "reset");
        if (nextZoomLevel !== undefined) {
          await persistDesktopZoomLevel({
            zoomLevel: nextZoomLevel,
            logger: options.logger,
            settingService: options.settingService,
          });
          await options.onDesktopZoomChanged?.(nextZoomLevel);
        }
      }
      return;
    case DesktopCommandIds.ZoomIn:
      {
        const nextZoomLevel = updateDesktopZoomLevel(targetWindow, "in");
        if (nextZoomLevel !== undefined) {
          await persistDesktopZoomLevel({
            zoomLevel: nextZoomLevel,
            logger: options.logger,
            settingService: options.settingService,
          });
          await options.onDesktopZoomChanged?.(nextZoomLevel);
        }
      }
      return;
    case DesktopCommandIds.ZoomOut:
      {
        const nextZoomLevel = updateDesktopZoomLevel(targetWindow, "out");
        if (nextZoomLevel !== undefined) {
          await persistDesktopZoomLevel({
            zoomLevel: nextZoomLevel,
            logger: options.logger,
            settingService: options.settingService,
          });
          await options.onDesktopZoomChanged?.(nextZoomLevel);
        }
      }
      return;
    case DesktopCommandIds.ShowAbout:
      await showAboutDialog(targetWindow ?? undefined, options.currentApplicationLocale);
      return;
    case DesktopCommandIds.OpenChangelog:
      await openChangelog(
        options.currentApplicationLocale,
        await resolveCurrentNibiEndpointOrigin({
          ...options.settingService,
          envBaseOrigin: options.nibiEndpointEnvBaseOrigin,
        }),
      );
      return;
    case DesktopCommandIds.CheckForUpdates:
      // 按产品身份而不是后端环境放行：生产后端的 Preview 同样没有更新器。
      if (NIBI_PRODUCT_FLAVOR === "production") {
        checkForUpdateMenuClick(targetWindow);
      } else {
        options.logger.info("[auto-update] Preview 已禁用手动更新检查");
      }
      return;
    case DesktopCommandIds.RelaunchApp:
      await options.onRelaunchApp();
      return;
    case DesktopCommandIds.RestartAfterCrash:
      restartAppAfterCrash(options.logger);
      return;
    case DesktopCommandIds.OpenFeedback:
      await openFeedback(options.logger, targetWindow, options.fetchHelpConfig);
      return;
    case DesktopCommandIds.OpenCommunity:
      await openCommunity(
        options.currentApplicationLocale,
        options.logger,
        options.fetchHelpConfig,
      );
      return;
    case DesktopCommandIds.ExportLogs:
      await exportLogs();
      return;
    case DesktopCommandIds.ToggleDevTools:
      targetWindow?.webContents.toggleDevTools();
      return;
    case DesktopCommandIds.OpenResourceManager:
      openResourceManager();
      return;
    case DesktopCommandIds.ShowPreinstalledTools:
      // 预装工具管理页是 renderer 内的 Dialog（与内置反馈中心同型）：Main 只把打开意图
      // 发给目标窗口，Dialog 的数据走 GetPreinstalledToolsState / RemovePreinstalledToolEntry。
      resolveTargetWindow(targetWindow)?.webContents.send(
        PlatformChannels.OpenPreinstalledToolsDialog,
      );
      return;
    case DesktopCommandIds.ToggleNibiStdioTapDevProxy:
      toggleNibiStdioTapDevProxy({
        logger: options.logger,
        updateNibiStdioTapDevMenuState: options.updateNibiStdioTapDevMenuState,
      });
      return;
    case DesktopCommandIds.SetNibiEndpointProduction:
      await setNibiEndpointOverride({
        value: DEFAULT_NIBI_ENDPOINT_ORIGIN,
        settingService: options.settingService,
        onNibiEndpointChanged: options.onNibiEndpointChanged,
        logger: options.logger,
      });
      return;
    case DesktopCommandIds.SetNibiEndpointTest:
      await setNibiEndpointOverride({
        value: TEST_NIBI_ENDPOINT_ORIGIN,
        settingService: options.settingService,
        onNibiEndpointChanged: options.onNibiEndpointChanged,
        logger: options.logger,
      });
      return;
    case DesktopCommandIds.SetNibiEndpointCustom: {
      const current =
        (await options.settingService.get()).nibiEndpointOrigin ?? DEFAULT_NIBI_ENDPOINT_ORIGIN;
      const value = await promptCustomNibiEndpoint(targetWindow, current);
      if (!value) {
        return;
      }
      try {
        await setNibiEndpointOverride({
          value,
          settingService: options.settingService,
          onNibiEndpointChanged: options.onNibiEndpointChanged,
          logger: options.logger,
        });
      } catch (error) {
        await showMessageBoxWithOptionalParent(targetWindow, {
          type: "error",
          title: "NIBI Endpoint",
          message: "Endpoint 无效",
          detail: error instanceof Error ? error.message : String(error),
        });
      }
      return;
    }
    case DesktopCommandIds.ResetNibiEndpoint:
      await setNibiEndpointOverride({
        value: undefined,
        settingService: options.settingService,
        onNibiEndpointChanged: options.onNibiEndpointChanged,
        logger: options.logger,
      });
      return;
    case DesktopCommandIds.ClearMembershipWebviewStorage:
      await clearMembershipWebviewStorage({ logger: options.logger });
      return;
    case DesktopCommandIds.ClearAllData:
      await clearMembershipWebviewStorage({ logger: options.logger });
      await clearAllDataAndRelaunch({
        credentialsDir: options.credentialsDir,
        logger: options.logger,
      });
      return;
    case DesktopCommandIds.GetCuaOsSupport:
      return resolveCuaOsSupport();
  }
}
