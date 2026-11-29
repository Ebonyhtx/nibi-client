import { useCallback, useEffect, useState } from "react";
import type { PreinstalledToolsViewState, PreinstalledToolViewState } from "@nibi/shared";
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
 * - 当前阶段没有 CDN 下载与清单签名（待运营者拍板，接口留位），所以没有下载/更新按钮，
 *   也没有自动预装开关；安装引导指向 env_doctor / 手动安装，不做假下载按钮。
 * - 数据源 = Main 装配的本地清单 + bin 实扫（清单缺失/损坏时 catalogAvailable=false，
 *   tools=null：fail-safe，UI 只读展示且不提供任何移除操作）。
 * - 「移除入口」只撤清单归属该工具的入口文件；Main 拒绝时错误如实呈现。
 * - 回执只结束本次控件请求；显示状态始终来自重新拉取的完整快照（上游同款语义）。
 */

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

function PreinstalledToolCard({
  tool,
  onRemoved,
}: {
  tool: PreinstalledToolViewState;
  onRemoved: () => void;
}) {
  const platform = usePlatform();
  const { intl } = useNibiIntl();
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const [commandError, setCommandError] = useState(false);
  const text = (key: string) => intl.formatMessage({ id: `preinstalledTools.${key}` });
  const handleRemove = async () => {
    setConfirmOpen(false);
    setPending(true);
    setCommandError(false);
    try {
      if (!platform.removePreinstalledToolEntry) throw new Error("预装工具命令不可用");
      await platform.removePreinstalledToolEntry(tool.toolId);
      // 回执只结束本次控件请求；卡片列表以重新拉取的完整快照为准（上游同款语义）。
      onRemoved();
    } catch (error) {
      logger.warn("[PreinstalledTools] 移除入口失败", error);
      setCommandError(true);
    } finally {
      setPending(false);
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
      {commandError ? (
        <p
          role="alert"
          className="text-ui-sm text-destructive"
          data-testid="preinstalled-tools-command-error"
        >
          {text("commandFailed")}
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
  const handleRemoved = useCallback(() => {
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
            {state.catalogAvailable && state.tools ? (
              state.tools.length > 0 ? (
                <div className="space-y-3">
                  {state.tools.map((tool) => (
                    <PreinstalledToolCard key={tool.toolId} tool={tool} onRemoved={handleRemoved} />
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
        {/* 当前阶段没有内置下载源（CDN 与清单签名待运营者拍板）：安装引导指向 env_doctor
            / 手动安装并登记，不做假下载按钮；登记成功后入口自动出现在本页。 */}
        <div className="rounded-xl border border-card-border bg-card p-3 text-ui-sm text-foreground-subtle">
          <p className="font-medium text-foreground">{text("installGuideTitle")}</p>
          <p className="mt-1 whitespace-pre-line">{text("installGuideBody")}</p>
        </div>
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
