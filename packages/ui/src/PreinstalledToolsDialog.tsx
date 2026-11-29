import { useCallback, useEffect, useState } from "react";
import type {
  PreinstalledToolInstallableViewState,
  PreinstalledToolInstallProgress,
  PreinstalledToolViewState,
  PreinstalledToolsViewState,
} from "@nibi/shared";
import { logger } from "@/logger.js";
import { Badge } from "@/components/ui/badge.js";
import { Button } from "@/components/ui/button.js";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog.js";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog.js";
import { usePlatform } from "@/hooks/usePlatform.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { usePreinstalledToolsDialogStore } from "@/preinstalledToolsDialogStore.js";

/**
 * 预装工具管理页（帮助 → 预装工具）。
 *
 * 信息架构照上游 PreinstalledToolsDialog 适配 NIBI 视觉语言；规模按 NIBI 现状收敛：
 * - **可装区**：内置 catalog（随主包分发）里有当前平台资源的条目全部列出。未装显示
 *   「安装」、已装但版本不同显示「更新」、版本一致显示「已是最新」。安装走 Main 的
 *   安装事务（CDN 下载 → 解包 → 占位改写 → 发布 → 运行检查验收 → 入口 → 登记），
 *   进度经 PreinstalledToolInstallProgress 事件展示；失败按阶段分类
 *   （download 复用归档下载失败文案，其余用安装失败文案）。
 * - **已装区**：维持既有移除面。「移除入口」只撤清单归属该工具的入口文件；
 *   Main 拒绝时错误如实呈现。
 * - 「下载/更新」（仅归档）与「安装/更新」（完整安装）是两个动作：前者只在清单已登记
 *   工具声明了 download 元数据时出现（既有按钮）；后者来自内置 catalog 比对。
 * - 数据源 = Main 装配的本地清单 + bin 实扫 + 内置 catalog 比对（清单缺失/损坏时
 *   catalogAvailable=false，tools=null：fail-safe，已装区只读展示且不提供移除操作；
 *   可装区照常展示，点安装会被 Main 以 local-catalog 失败拒绝）。
 * - 回执只结束本次控件请求；显示状态始终来自重新拉取的完整快照（上游同款语义）。
 */

function formatMegabytes(value: number): string {
  const megabytes = value / (1024 * 1024);
  return megabytes >= 100 ? String(Math.round(megabytes)) : megabytes.toFixed(1);
}

/** 安装进度相位 → 文案 key（导出供测试对照）。 */
export const INSTALL_PROGRESS_MESSAGE_KEYS = {
  downloading: "installPhaseDownloading",
  verifying: "installPhaseVerifying",
  unpacking: "installPhaseUnpacking",
  publishing: "installPhasePublishing",
  checking: "installPhaseChecking",
  registering: "installPhaseRegistering",
} as const;

/**
 * 安装失败阶段 → 文案 key：download 阶段复用归档下载失败文案（downloadFailed），
 * 其余阶段用安装失败文案（installFailed）。导出供测试对照。
 */
export function installFailureMessageKey(
  phase: "builtin-catalog" | "local-catalog" | "download" | "unpack" | "rewrite" | "required-files" | "publish" | "runtime-check" | "entries" | "catalog-write",
): "downloadFailed" | "installFailed" {
  return phase === "download" ? "downloadFailed" : "installFailed";
}

function usePreinstalledToolsState(open: boolean) {
  const platform = usePlatform();
  const [state, setState] = useState<PreinstalledToolsViewState | null>(null);
  const [loadFailed, setLoadFailed] = useState(false);
  const refresh = useCallback(async () => {
    if (!platform.getPreinstalledToolsState) {
      setLoadFailed(true);
      return;
    }
    try {
      setState(await platform.getPreinstalledToolsState());
      setLoadFailed(false);
    } catch (error) {
      logger.warn("[PreinstalledTools] 读取状态失败", error);
      setLoadFailed(true);
    }
  }, [platform]);
  useEffect(() => {
    if (!open) return;
    setState(null);
    setLoadFailed(false);
    void refresh();
  }, [open, refresh]);
  return { state, loadFailed, refresh };
}

/** 可装区卡片：安装 / 更新 / 已是最新；安装进度（下载字节/相位）与失败分类展示。 */
function PreinstalledToolInstallableCard({
  tool,
  cdnConfigured,
  onInstalled,
}: {
  tool: PreinstalledToolInstallableViewState;
  cdnConfigured: boolean;
  onInstalled: () => void;
}) {
  const platform = usePlatform();
  const { intl } = useNibiIntl();
  const text = (key: string, values?: Record<string, string | number>) =>
    intl.formatMessage({ id: `preinstalledTools.${key}` }, values);
  const [pending, setPending] = useState(false);
  const [progress, setProgress] = useState<PreinstalledToolInstallProgress | null>(null);
  const [installedVersion, setInstalledVersion] = useState<string | null>(null);
  const [commandError, setCommandError] = useState<"download" | "install" | null>(null);
  useEffect(() => {
    const subscribe = platform.onPreinstalledToolInstallProgress;
    if (!subscribe) return;
    return subscribe((update) => {
      if (update.toolId === tool.toolId) setProgress(update);
    });
  }, [platform, tool.toolId]);
  const handleInstall = async () => {
    setPending(true);
    setCommandError(null);
    setInstalledVersion(null);
    setProgress({ toolId: tool.toolId, phase: "downloading" });
    try {
      if (!platform.installPreinstalledTool) throw new Error("预装工具命令不可用");
      const outcome = await platform.installPreinstalledTool(tool.toolId);
      if (outcome.status === "ok") {
        setInstalledVersion(outcome.result.version);
        // 回执只结束本次控件请求；卡片列表以重新拉取的完整快照为准（上游同款语义）。
        onInstalled();
      } else {
        // download 阶段复用归档下载失败文案；其余阶段用安装失败文案（phase 分类）。
        setCommandError(
          installFailureMessageKey(outcome.failure.phase) === "downloadFailed"
            ? "download"
            : "install",
        );
      }
    } catch (error) {
      logger.warn("[PreinstalledTools] 安装失败", error);
      setCommandError("install");
    } finally {
      setPending(false);
    }
  };
  const actionLabel = tool.status === "install" ? text("install") : text("update");
  return (
    <div
      className="space-y-3 rounded-xl border border-card-border bg-card p-4"
      data-testid="preinstalled-tools-install-card"
      data-tool-id={tool.toolId}
      data-install-status={tool.status}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="text-ui-base font-medium">{tool.displayName}</span>
          <Badge variant="secondary" data-testid="preinstalled-tools-installable-version">
            {tool.version}
          </Badge>
        </div>
        <div className="flex items-center gap-2">
          {/* CDN 未配置时按钮不出现（照既有下载按钮同一门）；已是最新不给动作按钮。 */}
          {tool.status !== "upToDate" && cdnConfigured ? (
            <Button
              type="button"
              variant="outline"
              disabled={pending}
              data-testid="preinstalled-tools-install"
              data-action={tool.status}
              onClick={() => void handleInstall()}
            >
              {pending ? text("installing") : actionLabel}
            </Button>
          ) : null}
          {tool.status === "upToDate" ? (
            <span
              className="text-ui-caption text-foreground-subtle"
              data-testid="preinstalled-tools-up-to-date"
            >
              {text("upToDate")}
            </span>
          ) : null}
        </div>
      </div>
      <p className="text-ui-caption text-foreground-subtle">
        {text("installableSize", {
          download: formatMegabytes(tool.downloadSizeBytes),
          installed: formatMegabytes(tool.installedSizeBytes),
        })}
      </p>
      {pending && progress ? (
        <p
          className="text-ui-sm text-foreground-subtle"
          data-testid="preinstalled-tools-install-progress"
        >
          {progress.phase === "downloading"
            ? text(INSTALL_PROGRESS_MESSAGE_KEYS.downloading, {
                received: formatMegabytes(progress.bytes ?? 0),
                total: formatMegabytes(progress.totalBytes ?? 0),
              })
            : text(INSTALL_PROGRESS_MESSAGE_KEYS[progress.phase])}
        </p>
      ) : null}
      {installedVersion && !commandError ? (
        <p
          className="text-ui-sm text-foreground-subtle"
          data-testid="preinstalled-tools-install-done"
        >
          {text("installDone", { version: installedVersion })}
        </p>
      ) : null}
      {commandError ? (
        <p
          role="alert"
          className="text-ui-sm text-destructive"
          data-testid="preinstalled-tools-install-error"
        >
          {text(commandError === "download" ? "downloadFailed" : "installFailed")}
        </p>
      ) : null}
    </div>
  );
}

function PreinstalledToolCard({
  tool,
  cdnConfigured,
  onRemoved,
}: {
  tool: PreinstalledToolViewState;
  cdnConfigured: boolean;
  onRemoved: () => void;
}) {
  const platform = usePlatform();
  const { intl } = useNibiIntl();
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const [downloading, setDownloading] = useState(false);
  const [downloadedPath, setDownloadedPath] = useState<string | null>(null);
  const [commandError, setCommandError] = useState<"remove" | "download" | null>(null);
  const text = (key: string) => intl.formatMessage({ id: `preinstalledTools.${key}` });
  const handleRemove = async () => {
    setConfirmOpen(false);
    setPending(true);
    setCommandError(null);
    try {
      if (!platform.removePreinstalledToolEntry) throw new Error("预装工具命令不可用");
      await platform.removePreinstalledToolEntry(tool.toolId);
      // 回执只结束本次控件请求；卡片列表以重新拉取的完整快照为准（上游同款语义）。
      onRemoved();
    } catch (error) {
      logger.warn("[PreinstalledTools] 移除入口失败", error);
      setCommandError("remove");
    } finally {
      setPending(false);
    }
  };
  const handleDownload = async () => {
    setDownloading(true);
    setCommandError(null);
    setDownloadedPath(null);
    try {
      if (!platform.downloadPreinstalledTool) throw new Error("预装工具命令不可用");
      const result = await platform.downloadPreinstalledTool(tool.toolId);
      setDownloadedPath(result.archivePath);
      // 回执只结束本次控件请求；卡片列表以重新拉取的完整快照为准（上游同款语义）。
      onRemoved();
    } catch (error) {
      logger.warn("[PreinstalledTools] 下载归档失败", error);
      setCommandError("download");
    } finally {
      setDownloading(false);
    }
  };
  return (
    <div
      className="space-y-3 rounded-xl border border-card-border bg-card p-4"
      data-testid="preinstalled-tools-card"
      data-tool-id={tool.toolId}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="text-ui-base font-medium">{tool.displayName}</span>
          <Badge variant="secondary" data-testid="preinstalled-tools-version">
            {tool.version}
          </Badge>
          {tool.entryOutOfSync ? (
            <Badge
              variant="outline"
              className="border-warning/40 text-warning"
              data-testid="preinstalled-tools-entry-out-of-sync"
            >
              {text("entryOutOfSync")}
            </Badge>
          ) : null}
        </div>
        <div className="flex items-center gap-2">
          {/* CDN 未配置时按钮不出现（默认分发域名在场时可见；仅归档，不写入口与清单）。 */}
          {cdnConfigured && tool.downloadable ? (
            <Button
              type="button"
              variant="outline"
              disabled={downloading || pending}
              data-testid="preinstalled-tools-download"
              onClick={() => void handleDownload()}
            >
              {downloading ? text("downloading") : text("download")}
            </Button>
          ) : null}
          <Button
            type="button"
            variant="outline"
            disabled={pending}
            data-testid="preinstalled-tools-remove"
            onClick={() => setConfirmOpen(true)}
          >
            {text("removeEntry")}
          </Button>
        </div>
      </div>
      <p className="truncate text-ui-caption text-foreground-subtle" title={tool.installDir}>
        {intl.formatMessage({ id: "preinstalledTools.installDir" }, { dir: tool.installDir })}
      </p>
      <ul className="space-y-1" data-testid="preinstalled-tools-entries">
        {tool.entries.map((entry) => (
          <li
            key={entry.name}
            className="flex min-w-0 items-center gap-2 text-ui-caption text-foreground-subtle"
            data-testid="preinstalled-tools-entry"
            data-entry-name={entry.name}
            data-entry-present={entry.present}
          >
            <span className="font-mono">{entry.name}</span>
            <span className="min-w-0 truncate" title={entry.target}>
              → {entry.target}
            </span>
            {!entry.present ? <span className="text-warning">({text("entryMissing")})</span> : null}
          </li>
        ))}
      </ul>
      {downloadedPath && !commandError ? (
        <p
          className="text-ui-sm text-foreground-subtle"
          data-testid="preinstalled-tools-download-done"
        >
          {intl.formatMessage({ id: "preinstalledTools.downloadDone" }, { path: downloadedPath })}
        </p>
      ) : null}
      {commandError ? (
        <p
          role="alert"
          className="text-ui-sm text-destructive"
          data-testid="preinstalled-tools-command-error"
        >
          {text(commandError === "download" ? "downloadFailed" : "commandFailed")}
        </p>
      ) : null}
      <AlertDialog open={confirmOpen} onOpenChange={setConfirmOpen}>
        <AlertDialogContent data-testid="preinstalled-tools-remove-confirm">
          <AlertDialogHeader>
            <AlertDialogTitle>
              {intl.formatMessage(
                { id: "preinstalledTools.removeTitle" },
                { name: tool.displayName },
              )}
            </AlertDialogTitle>
            <AlertDialogDescription>{text("removeDescription")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel data-testid="preinstalled-tools-remove-confirm-cancel">
              {text("removeCancel")}
            </AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              data-testid="preinstalled-tools-remove-confirm-accept"
              onClick={() => void handleRemove()}
            >
              {text("removeEntry")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

/**
 * 纯展示视图（props 驱动，无副作用）：组件测试直接渲染它；默认导出的容器负责
 * store 开关与数据拉取，两者共享同一信息架构。
 */
export function PreinstalledToolsDialogView({
  state,
  loadFailed,
  onClose,
  onRefresh,
}: {
  state: PreinstalledToolsViewState | null;
  loadFailed: boolean;
  onClose: () => void;
  onRefresh: () => void;
}) {
  const { intl } = useNibiIntl();
  const refresh = useCallback(() => {
    onRefresh();
  }, [onRefresh]);
  const text = (key: string) => intl.formatMessage({ id: `preinstalledTools.${key}` });
  return (
    <Dialog open onOpenChange={(next) => (next ? undefined : onClose())}>
      <DialogContent
        className="max-h-[calc(100vh-2rem)] overflow-y-auto overscroll-contain rounded-2xl border border-popover-border bg-popover/96 p-5 shadow-[var(--nibi-shadow-popover)] sm:max-w-lg"
        data-testid="preinstalled-tools-dialog"
      >
        <DialogHeader className="min-w-0 gap-2">
          <DialogTitle className="text-ui-lg font-semibold text-foreground">
            {text("title")}
          </DialogTitle>
          <DialogDescription className="text-ui-sm leading-relaxed text-foreground-subtle">
            {text("description")}
          </DialogDescription>
        </DialogHeader>
        {state ? (
          <>
            {!state.catalogAvailable ? (
              <p
                role="alert"
                className="rounded-lg bg-warning-surface p-3 text-ui-sm text-warning-surface-foreground"
                data-testid="preinstalled-tools-catalog-unavailable"
              >
                {text("catalogUnavailable")}
              </p>
            ) : null}
            {state.installable.length > 0 ? (
              <section className="space-y-3">
                <p
                  className="text-ui-sm font-medium text-foreground"
                  data-testid="preinstalled-tools-installable-section"
                >
                  {text("installableSection")}
                </p>
                {state.installable.map((tool) => (
                  <PreinstalledToolInstallableCard
                    key={tool.toolId}
                    tool={tool}
                    cdnConfigured={state.cdnConfigured}
                    onInstalled={refresh}
                  />
                ))}
              </section>
            ) : null}
            <section className="space-y-3">
              <p
                className="text-ui-sm font-medium text-foreground"
                data-testid="preinstalled-tools-installed-section"
              >
                {text("installedSection")}
              </p>
              {state.catalogAvailable && state.tools ? (
                state.tools.length > 0 ? (
                  <div className="space-y-3">
                    {state.tools.map((tool) => (
                      <PreinstalledToolCard
                        key={tool.toolId}
                        tool={tool}
                        cdnConfigured={state.cdnConfigured}
                        onRemoved={refresh}
                      />
                    ))}
                  </div>
                ) : (
                  <p
                    className="text-ui-sm text-foreground-subtle"
                    data-testid="preinstalled-tools-empty"
                  >
                    {text("empty")}
                  </p>
                )
              ) : null}
            </section>
            {state.unmanagedEntryNames.length > 0 ? (
              <p
                className="rounded-lg bg-surface p-3 text-ui-caption text-foreground-subtle"
                data-testid="preinstalled-tools-unmanaged"
              >
                {intl.formatMessage(
                  { id: "preinstalledTools.unmanagedEntries" },
                  { count: state.unmanagedEntryNames.length },
                )}
              </p>
            ) : null}
            <p
              className="truncate rounded-lg bg-surface p-3 font-mono text-ui-caption text-foreground-subtle"
              title={state.binDir}
              data-testid="preinstalled-tools-bin-dir"
            >
              {text("binDir")} {state.binDir}
            </p>
          </>
        ) : loadFailed ? (
          <p
            role="alert"
            className="text-ui-sm text-destructive"
            data-testid="preinstalled-tools-load-failed"
          >
            {text("loadFailed")}
          </p>
        ) : (
          <p className="text-ui-sm text-foreground-subtle" data-testid="preinstalled-tools-loading">
            {text("loading")}
          </p>
        )}
        {/* 工具优先在本页从分发 CDN 直接安装；本地登记链（env_doctor）仍是替代路径，
            登记成功后入口自动出现在已装区。 */}
        <div className="rounded-xl border border-card-border bg-card p-3 text-ui-sm text-foreground-subtle">
          <p className="font-medium text-foreground">{text("installGuideTitle")}</p>
          <p className="mt-1 whitespace-pre-line">{text("installGuideBody")}</p>
        </div>
        {/* 开源致谢：各工具许可与源码指针见 docs/preinstalled-tools/licenses.md（分销义务清单）。 */}
        <p className="px-1 text-ui-xs text-foreground-subtlest">{text("openSourceAcknowledgement")}</p>
      </DialogContent>
    </Dialog>
  );
}

export function PreinstalledToolsDialog() {
  const open = usePreinstalledToolsDialogStore((store) => store.open);
  const closeDialog = usePreinstalledToolsDialogStore((store) => store.closeDialog);
  const { state, loadFailed, refresh } = usePreinstalledToolsState(open);
  if (!open) {
    // Dialog 由 RootShell 常驻挂载；关闭时不渲染 Radix 内容，保持零成本。
    return null;
  }
  return (
    <PreinstalledToolsDialogView
      state={state}
      loadFailed={loadFailed}
      onClose={closeDialog}
      onRefresh={() => void refresh()}
    />
  );
}
