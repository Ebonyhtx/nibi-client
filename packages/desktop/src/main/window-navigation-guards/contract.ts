/**
 * desktop-window-navigation-guards 对外契约。
 *
 * 为桌面端主进程创建的各类 BrowserWindow（主窗 / 资源管理器 / 更新弹窗 / 面板 / 内联模态窗）
 * 统一提供外链弹窗拒绝与导航白名单约束。契约层不依赖 `electron` 运行时，保持可移植。
 */
export interface WindowNavigationGuardLogger {
  warn: (...args: unknown[]) => void;
}

export interface RendererNavigationAllowlistOptions {
  isPackaged: boolean;
  devRendererUrl?: string;
  mainRendererDir: string;
}

export interface RendererNavigationGuardOptions extends RendererNavigationAllowlistOptions {
  label: string;
  logger: WindowNavigationGuardLogger;
}

export interface StrictInlineWindowGuardOptions {
  label: string;
  logger: WindowNavigationGuardLogger;
}

export interface WindowNavigationGuardsContract {
  isAllowedRendererNavigationUrl(
    targetUrl: string,
    options: RendererNavigationAllowlistOptions,
  ): boolean;
  attachRendererWindowNavigationGuards(
    webContents: unknown,
    options: RendererNavigationGuardOptions,
  ): void;
  attachStrictInlineWindowGuards(
    webContents: unknown,
    options: StrictInlineWindowGuardOptions,
  ): void;
}
