/* eslint-disable max-lines -- 强制升级提示窗口包含内联 HTML/CSS 和状态脚本，启动前不能依赖 renderer 包 */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { app } from "electron";
import { type Locale } from "@nibi/shared";
import type { ForceUpdateDialogText, ForceUpdateGuardLogger } from "./forceUpdateGuard.js";
import type { ForceAutoUpdateState } from "./autoUpdater.js";
import { attachStrictInlineWindowGuards } from "./window-navigation-guards/index.js";

const FORCE_UPDATE_PROMPT_WIDTH = 480;
const FORCE_UPDATE_PROMPT_HEIGHT = 256;
const FORCE_UPDATE_PROMPT_COMPACT_HEIGHT = 232;

type ForceUpdatePromptAction = "auto" | "manual" | "quit";
type ForceUpdatePromptState =
  | ForceAutoUpdateState
  | { kind: "idle" }
  | { kind: "confirm-close" }
  | { kind: "confirm-install"; runningTaskCount: number };
type StartForceAutoUpdate = (
  onStateChange: (state: ForceAutoUpdateState) => void,
) => (() => void) | void;

interface ShowForceUpdatePromptOptions {
  startAutoUpdate?: StartForceAutoUpdate;
  /**
   * 用户点击“立即重启安装”后才调用；不得在 ready 状态下自动触发。
   */
  installUpdate?: () => void | Promise<void>;
  /** 安装前查询运行中的任务数，用于提示“完成任务后再安装”。 */
  getRunningTaskCount?: () => number | Promise<number>;
}

function escapeHtml(value: string): string {
  return value
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

function resolveForceUpdatePromptIconPath(): string {
  // 打包态从 resources 读（electron-builder extraResources 会放 icon.png）；
  // 开发态从 packages/desktop/build 读。不能用 process.cwd()：从 Finder/开始菜单
  // 启动时 cwd 不是应用目录，图标会静默落回字母占位。
  return app.isPackaged
    ? join(process.resourcesPath, "icon.png")
    : join(import.meta.dirname, "../../build/icon.png");
}

function readForceUpdatePromptIcon(): string | null {
  try {
    const icon = readFileSync(resolveForceUpdatePromptIconPath()).toString("base64");
    return `data:image/png;base64,${icon}`;
  } catch {
    return null;
  }
}

function buildForceUpdatePromptMessages(locale: Locale) {
  if (locale === "zh-CN") {
    return {
      checkingTitle: "正在检查更新",
      checkingMessage: "请保持此窗口打开，NIBI 正在查找可用更新。",
      downloadingTitle: "正在下载更新",
      downloadingVersionTitle: "正在下载更新 v{version}",
      downloadingMessage: "下载完成后会提示你确认安装，请勿关闭应用。",
      readyTitle: "更新已下载",
      readyMessage: "更新需要你点击“立即重启安装”后才会执行。",
      readyRunningTaskMessage:
        "检测到 {count} 个正在运行的任务。请完成任务后再安装，或点击“立即重启安装”确认中断任务。",
      installConfirmTitle: "仍有任务正在运行",
      installConfirmMessage: "立即安装将中断 {count} 个正在运行的任务。建议完成任务后再安装。",
      installingTitle: "正在安装更新",
      installingMessage: "NIBI 即将重启完成安装。",
      errorTitle: "更新失败",
      errorMessage: "你可以重试更新，或改用手动升级。",
      installFailedMessage: "无法启动安装，请重试或使用手动升级。",
      devSkippedTitle: "调试环境无法自动升级",
      devSkippedMessage: "自动升级仅在打包后的应用中可用，请使用手动升级或打包应用验证。",
      confirmCloseTitle: "更新流程正在进行",
      confirmCloseMessage:
        "关闭窗口会中断当前更新流程，旧版本仍然无法进入主界面。你可以继续等待，或确认关闭并退出。",
      confirmCloseButton: "确认关闭",
      continueUpdateButton: "继续更新",
      retryButton: "重试更新",
      installButton: "立即重启安装",
      installAnywayButton: "仍要立即安装",
      deferInstallButton: "稍后安装",
      checkingButton: "检查中...",
      downloadingButton: "下载中...",
      installingButton: "安装中...",
    };
  }

  return {
    checkingTitle: "Checking for updates",
    checkingMessage: "Keep this window open while NIBI checks for updates.",
    downloadingTitle: "Downloading update",
    downloadingVersionTitle: "Downloading update v{version}",
    downloadingMessage:
      "You will be asked to confirm the install after the download finishes. Keep this window open.",
    readyTitle: "Update downloaded",
    readyMessage: "The update will only be installed after you click “Restart and install now”.",
    readyRunningTaskMessage:
      "{count} task(s) are still running. Finish them before installing, or click “Restart and install now” to interrupt them.",
    installConfirmTitle: "Tasks are still running",
    installConfirmMessage:
      "Installing now will interrupt {count} running task(s). Finish them before installing.",
    installingTitle: "Installing update",
    installingMessage: "NIBI will restart to finish installing the update.",
    errorTitle: "Update failed",
    errorMessage: "You can retry the update or use manual update.",
    installFailedMessage: "Could not start the install. Retry or use manual update.",
    devSkippedTitle: "Auto update unavailable in development",
    devSkippedMessage:
      "Auto update is only available in packaged apps. Use manual update or test a packaged build.",
    confirmCloseTitle: "Update in progress",
    confirmCloseMessage:
      "Closing this window will stop the current update flow, and this old version still cannot open the main app. You can keep waiting or close and quit.",
    confirmCloseButton: "Close anyway",
    continueUpdateButton: "Continue update",
    retryButton: "Retry update",
    installButton: "Restart and install now",
    installAnywayButton: "Install anyway",
    deferInstallButton: "Install later",
    checkingButton: "Checking...",
    downloadingButton: "Downloading...",
    installingButton: "Installing...",
  };
}

function renderForceUpdatePromptHtml(text: ForceUpdateDialogText, locale: Locale): string {
  const icon = readForceUpdatePromptIcon();
  const messages = buildForceUpdatePromptMessages(locale);
  const detailLines = text.detail
    .split("\n")
    .map((line) => `<div class="version-row">${escapeHtml(line)}</div>`)
    .join("");
  const stateMessages = JSON.stringify(messages);
  const initialState = JSON.stringify({
    title: text.title,
    message: text.message,
    detailHtml: detailLines,
    autoButton: text.autoUpdateButton,
    manualButton: text.manualUpdateButton,
    quitButton: text.quitButton,
  });

  return `<!doctype html>
<html lang="${escapeHtml(locale)}">
<head>
  <meta charset="utf-8" />
  <meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'; script-src 'unsafe-inline'" />
  <title>${escapeHtml(text.title)}</title>
    <style>
    :root { color-scheme: light dark; }
    * { box-sizing: border-box; }
    html, body { width: 100%; height: 100%; overflow: hidden; }
    body {
      margin: 0;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
      background: #fcf9f2;
      color: #1c2b42;
      user-select: none;
    }
    .window {
      width: 100vw;
      height: 100vh;
      padding: 0;
      background: #fcf9f2;
      display: flex;
    }
    /* Bugfix: 强更截图范围就是完整 BrowserWindow；外层留白加内层圆角会把宿主底色显示成黑框。 */
    .panel {
      width: 100%;
      height: 100%;
      min-height: 0;
      background: #fffdf9;
      border: 0;
      border-radius: 0;
      box-shadow: none;
      overflow: hidden;
      display: flex;
      flex-direction: column;
    }
    .titlebar {
      height: 36px;
      padding: 0 48px 0 14px;
      display: flex;
      align-items: center;
      justify-content: flex-start;
      position: relative;
      -webkit-app-region: drag;
      border-bottom: 1px solid rgba(20, 45, 82, 0.12);
      background: #f3ead8;
    }
    .brand { display: flex; align-items: center; gap: 8px; min-width: 0; }
    .brand-icon {
      width: 22px;
      height: 22px;
      border-radius: 8px;
      background: rgba(174, 84, 19, 0.12);
      border: 1px solid rgba(13, 13, 13, 0.1);
      display: flex;
      align-items: center;
      justify-content: center;
      flex: 0 0 auto;
      color: #a85014;
      font-size: 12px;
      font-weight: 600;
    }
    .brand-icon img { width: 100%; height: 100%; border-radius: 6px; }
    .brand-title { font-size: 13px; font-weight: 500; color: #1c2b42; }
    .close {
      position: absolute;
      right: 0;
      top: 0;
      width: 46px;
      height: 36px;
      padding: 0;
      border: 0;
      border-radius: 0;
      background: transparent;
      color: rgba(20, 45, 82, 0.62);
      display: flex;
      align-items: center;
      justify-content: center;
      font-size: 0;
      line-height: 0;
      cursor: pointer;
      -webkit-app-region: no-drag;
    }
    /* Bugfix: 字体字符 × 的字形基线会让视觉中心偏移，改用两条线保证和主窗口关闭按钮一致居中。 */
    .close::before,
    .close::after {
      content: "";
      position: absolute;
      width: 15px;
      height: 2px;
      border-radius: 999px;
      background: currentColor;
    }
    .close::before { transform: rotate(45deg); }
    .close::after { transform: rotate(-45deg); }
    .close:hover { background: #f3ead8; color: #1c2b42; }
    .content {
      padding: 18px 20px 20px;
      display: flex;
      flex: 1;
      flex-direction: column;
      gap: 14px;
    }
    .hero { display: flex; gap: 12px; align-items: flex-start; }
    .status-icon {
      width: 36px;
      height: 36px;
      border-radius: 10px;
      background: rgba(174, 84, 19, 0.12);
      border: 1px solid rgba(20, 45, 82, 0.12);
      color: #a85014;
      display: flex;
      align-items: center;
      justify-content: center;
      flex: 0 0 auto;
    }
    .status-icon svg { width: 20px; height: 20px; }
    h1 { margin: 0; font-size: 15px; line-height: 1.45; font-weight: 600; color: #1c2b42; }
    .message { margin: 6px 0 0; color: rgba(20, 45, 82, 0.62); font-size: 13px; line-height: 1.6; }
    .version-card {
      border: 1px solid rgba(20, 45, 82, 0.12);
      background: #f3ead8;
      border-radius: 14px;
      padding: 12px 14px;
      color: #1c2b42;
      font-size: 13px;
      line-height: 1.7;
    }
    .version-card.hidden { display: none; }
    .version-row { white-space: pre-wrap; }
    .progress { display: none; gap: 8px; flex-direction: column; }
    .progress.visible { display: flex; }
    .progress-track { height: 6px; border-radius: 999px; background: rgba(20, 45, 82, 0.1); overflow: hidden; }
    .progress-bar { width: 0%; height: 100%; border-radius: inherit; background: #a85014; transition: width 160ms ease; }
    .progress-text { color: rgba(20, 45, 82, 0.62); font-size: 12px; }
    .actions {
      margin-top: auto;
      display: flex;
      justify-content: flex-end;
      gap: 8px;
      -webkit-app-region: no-drag;
    }
    button {
      min-width: 88px;
      height: 28px;
      border: 1px solid rgba(20, 45, 82, 0.12);
      background: #fffdf9;
      color: #1c2b42;
      border-radius: 10px;
      padding: 0 12px;
      font-size: 13px;
      font-weight: 500;
      cursor: pointer;
    }
    button:hover { background: #f3ead8; border-color: rgba(20, 45, 82, 0.22); }
    button:disabled { cursor: default; opacity: 0.58; }
    button.primary { border-color: transparent; background: #a85014; color: #fff9ef; }
    button.primary:hover { background: #8f420f; }
    button.secondary { background: #ece1cf; }
    button.secondary:hover { background: #f3ead8; }
    @media (prefers-color-scheme: dark) {
      body { background: #181714; color: #e6e0d6; }
      .window { background: #181714; }
      .panel { background: #201e1b; border-color: transparent; }
      .titlebar { background: #141210; border-bottom-color: rgba(243, 234, 216, 0.12); }
      .brand-title, h1 { color: #f3ede2; }
      .brand-icon { background: rgba(232, 196, 145, 0.14); border-color: rgba(243, 234, 216, 0.12); color: #e6c28e; }
      .close { color: rgba(224, 218, 208, 0.64); }
      .close:hover { background: #2b2824; border-color: rgba(243, 234, 216, 0.24); color: #f3ede2; }
      .message { color: rgba(224, 218, 208, 0.72); }
      .status-icon { background: color-mix(in oklab, #e6c28e 14%, transparent); border-color: rgba(243, 234, 216, 0.12); color: #e6c28e; }
      .version-card { border-color: rgba(243, 234, 216, 0.12); background: #1b1917; color: #e6e0d6; }
      .progress-track { background: rgba(243, 234, 216, 0.12); }
      .progress-bar { background: #e6c28e; }
      .progress-text { color: rgba(224, 218, 208, 0.68); }
      button { border-color: rgba(243, 234, 216, 0.14); background: #201e1b; color: #e6e0d6; }
      button:hover { background: #2b2824; border-color: rgba(243, 234, 216, 0.24); }
      button.primary { border-color: transparent; background: #e6c28e; color: #181714; }
      button.primary:hover { background: #f0d2a4; }
      button.secondary { background: #2b2824; }
      button.secondary:hover { background: #34302b; }
    }
    @media (max-width: 560px) {
      .window { padding: 0; }
      .content { padding: 16px; }
      .actions { flex-wrap: wrap; }
      button { min-width: 0; flex: 1 1 0; }
    }
  </style>
</head>
<body>
  <div class="window">
    <main class="panel" role="dialog" aria-modal="true" aria-labelledby="title">
      <header class="titlebar">
        <div class="brand">
          <div class="brand-icon">${icon ? `<img src="${icon}" alt="" />` : "N"}</div>
          <div class="brand-title">NIBI</div>
        </div>
        <button class="close" type="button" data-action="quit" aria-label="${escapeHtml(text.quitButton)}">×</button>
      </header>
      <section class="content">
        <div class="hero">
          <div class="status-icon" aria-hidden="true">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <path d="M12 9v4" />
              <path d="M12 17h.01" />
              <path d="M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0Z" />
            </svg>
          </div>
          <div>
            <h1 id="title" data-role="status-title">${escapeHtml(text.title)}</h1>
            <p class="message" data-role="status-message">${escapeHtml(text.message)}</p>
          </div>
        </div>
        <section class="version-card" data-role="detail">${detailLines}</section>
        <section class="progress" data-role="progress" aria-live="polite">
          <div class="progress-track"><div class="progress-bar" data-role="progress-bar"></div></div>
          <div class="progress-text" data-role="progress-text"></div>
        </section>
        <div class="actions">
          <button type="button" data-action="quit" data-role="quit-button">${escapeHtml(text.quitButton)}</button>
          <button type="button" class="secondary" data-action="manual" data-role="manual-button">${escapeHtml(text.manualUpdateButton)}</button>
          <button type="button" class="primary" data-action="auto" data-role="auto-button">${escapeHtml(text.autoUpdateButton)}</button>
        </div>
      </section>
    </main>
  </div>
  <script>
    const messages = ${stateMessages};
    const initialState = ${initialState};
    let currentState = { kind: 'idle' };
    let previousAutoState = null;
    let lastReadyState = null;
    const elements = {
      title: document.querySelector('[data-role="status-title"]'),
      message: document.querySelector('[data-role="status-message"]'),
      detail: document.querySelector('[data-role="detail"]'),
      progress: document.querySelector('[data-role="progress"]'),
      progressBar: document.querySelector('[data-role="progress-bar"]'),
      progressText: document.querySelector('[data-role="progress-text"]'),
      autoButton: document.querySelector('[data-role="auto-button"]'),
      manualButton: document.querySelector('[data-role="manual-button"]'),
      quitButton: document.querySelector('[data-role="quit-button"]'),
    };
    function resizePromptHeight(height) {
      if (window.__setForceUpdatePromptHeight) {
        window.__setForceUpdatePromptHeight(height);
      }
    }
    function setDetailVisible(visible) {
      elements.detail.classList.toggle('hidden', !visible);
      if (visible) {
        elements.detail.innerHTML = initialState.detailHtml;
      }
    }
    function formatMessage(template, values) {
      return String(template).replace(/{(\\w+)}/g, (_, key) => values && values[key] ? values[key] : '');
    }
    function setProgress(percent, text) {
      const visible = typeof percent === 'number' || Boolean(text);
      elements.progress.classList.toggle('visible', visible);
      elements.progressBar.style.width = typeof percent === 'number' ? Math.max(0, Math.min(100, percent)) + '%' : '0%';
      elements.progressText.textContent = text || '';
    }
    function setButtons(autoText, autoDisabled, autoAction) {
      elements.autoButton.textContent = autoText;
      elements.autoButton.disabled = Boolean(autoDisabled);
      elements.autoButton.dataset.action = autoAction || 'auto';
      elements.manualButton.dataset.action = 'manual';
      elements.manualButton.disabled = false;
      elements.quitButton.dataset.action = 'quit';
      elements.quitButton.disabled = false;
    }
    function isActiveAutoState(kind) {
      return kind === 'checking' || kind === 'downloading' || kind === 'ready' || kind === 'installing' || kind === 'confirm-install';
    }
    function showCloseConfirmation() {
      // Bugfix: 自动升级会禁用主按钮，但关闭窗口仍应给用户二次确认，避免误关中断下载。
      resizePromptHeight(${FORCE_UPDATE_PROMPT_HEIGHT});
      previousAutoState = isActiveAutoState(currentState.kind) ? currentState : previousAutoState;
      currentState = { kind: 'confirm-close' };
      elements.title.textContent = messages.confirmCloseTitle;
      elements.message.textContent = messages.confirmCloseMessage;
      setDetailVisible(true);
      setProgress(undefined, '');
      elements.quitButton.textContent = messages.continueUpdateButton;
      elements.manualButton.textContent = initialState.manualButton;
      elements.autoButton.textContent = messages.confirmCloseButton;
      elements.quitButton.dataset.action = 'quit';
      elements.manualButton.dataset.action = 'manual';
      elements.autoButton.dataset.action = 'auto';
      elements.quitButton.disabled = false;
      elements.manualButton.disabled = false;
      elements.autoButton.disabled = false;
    }
    function showInstallConfirmation(runningTaskCount) {
      // 有运行中任务时不替用户决定：先明确提示，第二次点击“仍要立即安装”才进入退出屏障。
      resizePromptHeight(${FORCE_UPDATE_PROMPT_HEIGHT});
      currentState = { kind: 'confirm-install', runningTaskCount };
      elements.title.textContent = messages.installConfirmTitle;
      elements.message.textContent = formatMessage(messages.installConfirmMessage, {
        count: String(runningTaskCount),
      });
      setDetailVisible(true);
      setProgress(100, '100%');
      elements.quitButton.textContent = initialState.quitButton;
      elements.manualButton.textContent = messages.deferInstallButton;
      elements.autoButton.textContent = messages.installAnywayButton;
      elements.quitButton.dataset.action = 'quit';
      elements.manualButton.dataset.action = 'defer-install';
      elements.autoButton.dataset.action = 'install';
      elements.quitButton.disabled = false;
      elements.manualButton.disabled = false;
      elements.autoButton.disabled = false;
    }
    window.__setForceUpdateState = function (state) {
      const kind = state && state.kind;
      if (kind !== 'confirm-close' && kind !== 'confirm-install') {
        currentState = state || { kind: 'idle' };
      }
      if (kind === 'confirm-install') {
        showInstallConfirmation(Number(state.runningTaskCount) || 0);
        return;
      }
      if (kind === 'checking') {
        resizePromptHeight(${FORCE_UPDATE_PROMPT_HEIGHT});
        elements.title.textContent = messages.checkingTitle;
        elements.message.textContent = messages.checkingMessage;
        setDetailVisible(true);
        setProgress(undefined, '');
        setButtons(messages.checkingButton, true);
        return;
      }
      if (kind === 'downloading') {
        const progress = Number.parseFloat(state.progress || '');
        const hasProgress = Number.isFinite(progress);
        const version = state.version || '';
        resizePromptHeight(${FORCE_UPDATE_PROMPT_COMPACT_HEIGHT});
        elements.title.textContent = version ? formatMessage(messages.downloadingVersionTitle, { version }) : messages.downloadingTitle;
        elements.message.textContent = messages.downloadingMessage;
        setDetailVisible(false);
        setProgress(hasProgress ? progress : undefined, hasProgress ? progress.toFixed(0) + '%' : '');
        setButtons(hasProgress ? messages.downloadingButton + ' ' + progress.toFixed(0) + '%' : messages.downloadingButton, true);
        return;
      }
      if (kind === 'ready') {
        const parsedCount = Number(state.runningTaskCount);
        const runningTaskCount = Number.isFinite(parsedCount) && parsedCount > 0 ? parsedCount : 0;
        lastReadyState = {
          kind: 'ready',
          version: state.version,
          runningTaskCount,
        };
        currentState = lastReadyState;
        resizePromptHeight(runningTaskCount > 0 ? ${FORCE_UPDATE_PROMPT_HEIGHT} : ${FORCE_UPDATE_PROMPT_COMPACT_HEIGHT});
        elements.title.textContent = messages.readyTitle;
        elements.message.textContent = runningTaskCount > 0
          ? formatMessage(messages.readyRunningTaskMessage, { count: String(runningTaskCount) })
          : messages.readyMessage;
        setDetailVisible(runningTaskCount > 0);
        setProgress(100, '100%');
        setButtons(messages.installButton, false, 'install');
        return;
      }
      if (kind === 'installing') {
        resizePromptHeight(${FORCE_UPDATE_PROMPT_COMPACT_HEIGHT});
        elements.title.textContent = messages.installingTitle;
        elements.message.textContent = messages.installingMessage;
        setDetailVisible(false);
        setProgress(100, '100%');
        setButtons(messages.installingButton, true);
        return;
      }
      if (kind === 'error' || kind === 'dev-skipped') {
        resizePromptHeight(${FORCE_UPDATE_PROMPT_HEIGHT});
        elements.title.textContent = kind === 'dev-skipped' ? messages.devSkippedTitle : messages.errorTitle;
        elements.message.textContent = state.message || (kind === 'dev-skipped' ? messages.devSkippedMessage : messages.errorMessage);
        setDetailVisible(true);
        setProgress(undefined, '');
        setButtons(messages.retryButton, false);
        return;
      }
      resizePromptHeight(${FORCE_UPDATE_PROMPT_HEIGHT});
      elements.title.textContent = initialState.title;
      elements.message.textContent = initialState.message;
      setDetailVisible(true);
      setProgress(undefined, '');
      setButtons(initialState.autoButton, false);
      elements.manualButton.textContent = initialState.manualButton;
      elements.quitButton.textContent = initialState.quitButton;
    };
    window.__confirmForceUpdateClose = function () {
      showCloseConfirmation();
    };
    document.querySelectorAll('button[data-action]').forEach((button) => {
      button.addEventListener('click', () => {
        if (button.disabled) return;
        let action = button.dataset.action;
        if (action === 'defer-install') {
          // “稍后安装”回到 ready，不自动重启；用户完成工作后仍可再次点击安装。
          if (lastReadyState) {
            window.__setForceUpdateState(lastReadyState);
          }
          return;
        }
        if (action === 'install') {
          if (currentState.kind === 'ready' && Number(currentState.runningTaskCount) > 0) {
            showInstallConfirmation(Number(currentState.runningTaskCount));
            return;
          }
          document.title = 'force-update:install';
          setTimeout(() => {
            if (document.title === 'force-update:install') {
              document.title = initialState.title;
            }
          }, 0);
          return;
        }
        if ((action === 'quit' || action === 'manual') && isActiveAutoState(currentState.kind)) {
          showCloseConfirmation();
          return;
        }
        if (currentState.kind === 'confirm-close') {
          if (action === 'quit') {
            window.__setForceUpdateState(previousAutoState || { kind: 'checking' });
            return;
          }
          if (action === 'auto') {
            action = 'quit';
          }
        }
        document.title = 'force-update:' + action;
        setTimeout(() => {
          if (document.title === 'force-update:' + action) {
            document.title = initialState.title;
          }
        }, 0);
      });
    });
  </script>
</body>
</html>`;
}

export async function showForceUpdatePrompt(
  text: ForceUpdateDialogText,
  locale: Locale,
  logger: ForceUpdateGuardLogger,
  options: ShowForceUpdatePromptOptions = {},
): Promise<ForceUpdatePromptAction> {
  const { BrowserWindow, nativeTheme } = await import("electron");
  const parentWindow =
    BrowserWindow.getFocusedWindow() ?? BrowserWindow.getAllWindows()[0] ?? undefined;
  return new Promise<ForceUpdatePromptAction>((resolvePrompt) => {
    let resolved = false;
    let shown = false;
    let installing = false;
    let autoUpdateDispose: (() => void) | undefined;
    let fallbackTimer: ReturnType<typeof setTimeout> | undefined;
    const win = new BrowserWindow({
      width: FORCE_UPDATE_PROMPT_WIDTH,
      height: FORCE_UPDATE_PROMPT_HEIGHT,
      minWidth: FORCE_UPDATE_PROMPT_WIDTH,
      minHeight: FORCE_UPDATE_PROMPT_HEIGHT,
      parent: parentWindow,
      modal: Boolean(parentWindow),
      frame: false,
      transparent: false,
      hasShadow: true,
      roundedCorners: false,
      resizable: false,
      minimizable: false,
      maximizable: false,
      fullscreenable: false,
      show: false,
      alwaysOnTop: !parentWindow,
      center: true,
      focusable: true,
      skipTaskbar: false,
      paintWhenInitiallyHidden: true,
      title: text.title,
      backgroundColor: nativeTheme.shouldUseDarkColors ? "#181714" : "#fcf9f2",
      webPreferences: {
        nodeIntegration: false,
        contextIsolation: true,
        sandbox: true,
      },
    });
    attachStrictInlineWindowGuards(win.webContents, {
      label: "force-update-prompt",
      logger,
    });

    const updatePromptState = (state: ForceUpdatePromptState) => {
      if (win.isDestroyed()) {
        return;
      }
      const script = `window.__setForceUpdateState?.(${JSON.stringify(state)})`;
      void win.webContents.executeJavaScript(script).catch((error) => {
        logger.warn("[force-update] 更新强制升级提示状态失败", { error });
      });
    };

    const updatePromptHeight = (height: number) => {
      if (win.isDestroyed()) {
        return;
      }
      // 下载态隐藏版本说明后需要收回窗口高度，避免出现大片空白；确认关闭/错误态再恢复默认高度。
      win.setSize(FORCE_UPDATE_PROMPT_WIDTH, height);
      win.center();
    };

    const resolveOnce = (action: ForceUpdatePromptAction, closeWindow: boolean) => {
      if (resolved && !closeWindow) {
        return;
      }
      if (!resolved) {
        resolved = true;
        resolvePrompt(action);
      }
      if (fallbackTimer) {
        clearTimeout(fallbackTimer);
      }
      if (closeWindow && !win.isDestroyed()) {
        win.close();
      }
    };

    const promptMessages = buildForceUpdatePromptMessages(locale);

    const emitForceState = (state: ForceAutoUpdateState) => {
      if (state.kind !== "ready" || !options.getRunningTaskCount) {
        updatePromptState(state);
        return;
      }

      // ready 状态必须带运行中任务数，提示窗口才能明确显示“完成任务后再安装”，
      // 并在用户点击安装时先做二次确认。
      void Promise.resolve()
        .then(() => options.getRunningTaskCount?.() ?? 0)
        .then((count) => {
          const normalizedCount = Number.isFinite(count) && count > 0 ? Math.floor(count) : 0;
          updatePromptState({ ...state, runningTaskCount: normalizedCount });
        })
        .catch((error) => {
          logger.warn("[force-update] 读取运行中任务数失败", { error });
          updatePromptState({ ...state, runningTaskCount: 0 });
        });
    };

    const startAutoUpdate = () => {
      if (autoUpdateDispose) {
        autoUpdateDispose();
      }
      logger.info("[force-update] 用户选择更新");
      updatePromptState({ kind: "checking" });
      autoUpdateDispose = options.startAutoUpdate?.((state) => emitForceState(state)) ?? undefined;
    };

    const startInstall = () => {
      if (installing) {
        return;
      }
      if (!options.installUpdate) {
        updatePromptState({ kind: "error", message: promptMessages.installFailedMessage });
        return;
      }

      // 只有用户在提示窗口里点击“立即重启安装”才会走到这里；
      // 真正的退出屏障和任务回收仍由 quitAndInstallUpdate/onBeforeQuitAndInstall 负责。
      installing = true;
      logger.info("[force-update] 用户确认重启安装");
      updatePromptState({ kind: "installing" });
      void Promise.resolve()
        .then(() => options.installUpdate?.())
        .then(() => {
          installing = false;
        })
        .catch((error) => {
          installing = false;
          logger.warn("[force-update] 启动安装失败", { error });
          updatePromptState({ kind: "error", message: promptMessages.installFailedMessage });
        });
    };

    const showPromptWindow = (source: string) => {
      if (win.isDestroyed()) {
        return;
      }
      if (!shown) {
        shown = true;
        logger.info(`[force-update] 显示强制升级提示窗口 source=${source}`);
      }
      win.show();
      win.focus();
      // 启动前没有主窗口时，原生消息框在部分开发环境不可见；显式置顶保证用户能看到强制升级提示。
      if (!parentWindow) {
        win.setAlwaysOnTop(true, "modal-panel");
      }
    };

    win.on("closed", () => {
      autoUpdateDispose?.();
      if (!resolved) {
        // 自动升级是异步流程，用户关闭保留中的强更窗口时仍要把最终退出动作交还给 guard。
        resolveOnce("quit", false);
      }
    });
    win.webContents.on("page-title-updated", (event, title) => {
      if (title.startsWith("force-update-height:")) {
        event.preventDefault();
        const height = Number.parseInt(title.slice("force-update-height:".length), 10);
        if (Number.isFinite(height)) {
          updatePromptHeight(height);
        }
        return;
      }
      if (!title.startsWith("force-update:")) {
        return;
      }
      event.preventDefault();
      const action = title.slice("force-update:".length);
      if (action === "auto") {
        startAutoUpdate();
        return;
      }
      if (action === "install") {
        startInstall();
        return;
      }
      autoUpdateDispose?.();
      resolveOnce(action === "manual" ? "manual" : "quit", true);
    });
    win.once("ready-to-show", () => showPromptWindow("ready-to-show"));
    win.webContents.once("did-finish-load", () => {
      void win.webContents
        .executeJavaScript(
          `window.__setForceUpdatePromptHeight = (height) => { document.title = 'force-update-height:' + height; };`,
        )
        .catch((error) => {
          logger.warn("[force-update] 初始化强制升级窗口高度桥失败", { error });
        });
      showPromptWindow("did-finish-load");
    });
    win.webContents.once("did-fail-load", (_event, errorCode, errorDescription) => {
      logger.warn("[force-update] 强制升级提示窗口加载失败", { errorCode, errorDescription });
      showPromptWindow("did-fail-load");
    });
    fallbackTimer = setTimeout(() => showPromptWindow("timeout"), 1000);
    win.loadURL(
      `data:text/html;charset=utf-8,${encodeURIComponent(renderForceUpdatePromptHtml(text, locale))}`,
    );
  });
}
