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
 * 用户口径（2026-11-30 运营者反馈后重做）：
 * - **按能力分包，不按制品罗列**。用户看到的是「文档工具」「数学建模环境」两组；
 *   组内制品（Python / qpdf / Pandoc / Poppler / LibreOffice；数学建模 Python 环境 /
 *   TeX Live）是内部拆分，默认折叠，只在需要时展开。
 * - **一键准备**：每组一个按钮，按顺序装完组内缺的/可更新的条目；进度显示当前条目
 *   与相位。不再让用户逐条判断先装哪个。
 * - **工程细节不进主视图**：入口目录、入口文件、无主文件、手动登记命令都收进
 *   「诊断信息」折叠区；许可与源码指针保留一行。
 * - 数据源 = Main 装配的本地清单 + bin 实扫 + 内置 catalog 比对（清单缺失/损坏时
 *   catalogAvailable=false，已装区只读且不提供移除；分组照常展示，但按钮禁用）。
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

/**
 * 能力分组（用户可见的「包」）。toolId 必须与内置 catalog 一致；不在任何组里的工具
 * 落到「其它工具」组，行为不变（向后兼容新条目）。
 */
export const PREINSTALLED_TOOL_GROUPS = [
  {
    id: "documents",
    titleKey: "bundleDocumentsTitle",
    descriptionKey: "bundleDocumentsDescription",
    toolIds: ["python", "qpdf", "pandoc", "poppler", "libreoffice"],
  },
  {
    id: "math",
    titleKey: "bundleMathTitle",
    descriptionKey: "bundleMathDescription",
    toolIds: ["nibi-math-venv", "nibi-math-tex"],
  },
] as const;

/** 单条工具的展示名/说明（i18n key；缺省回退 catalog 的 displayName）。 */
const TOOL_PRESENTATION: Record<string, { nameKey: string; descriptionKey: string }> = {
  python: {
    nameKey: "toolPythonName",
    descriptionKey: "toolPythonDescription",
  },
  qpdf: { nameKey: "toolQpdfName", descriptionKey: "toolQpdfDescription" },
  pandoc: { nameKey: "toolPandocName", descriptionKey: "toolPandocDescription" },
  poppler: { nameKey: "toolPopplerName", descriptionKey: "toolPopplerDescription" },
  libreoffice: {
    nameKey: "toolLibreOfficeName",
    descriptionKey: "toolLibreOfficeDescription",
  },
  "nibi-math-venv": {
    nameKey: "toolMathVenvName",
    descriptionKey: "toolMathVenvDescription",
  },
  "nibi-math-tex": {
    nameKey: "toolMathTexName",
    descriptionKey: "toolMathTexDescription",
  },
};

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

type GroupTools = {
  groupId: string;
  titleKey: string;
  descriptionKey: string;
  tools: PreinstalledToolInstallableViewState[];
};

/** 把可装区按能力分组；未登记组的工具进「其它」。空组不展示。 */
export function groupInstallableTools(
  installable: PreinstalledToolInstallableViewState[],
): GroupTools[] {
  const groups: GroupTools[] = PREINSTALLED_TOOL_GROUPS.map((group) => ({
    groupId: group.id,
    titleKey: group.titleKey,
    descriptionKey: group.descriptionKey,
    tools: installable.filter((tool) => (group.toolIds as readonly string[]).includes(tool.toolId)),
  }));
  const known = new Set<string>(PREINSTALLED_TOOL_GROUPS.flatMap((g) => [...g.toolIds]));
  const others = installable.filter((tool) => !known.has(tool.toolId));
  if (others.length > 0) {
    groups.push({
      groupId: "other",
      titleKey: "bundleOtherTitle",
      descriptionKey: "bundleOtherDescription",
      tools: others,
    });
  }
  return groups.filter((group) => group.tools.length > 0);
}

/** 组状态：可更新数 > 0 → 更新；全部就绪 → ready；全未装 → 未安装；否则部分。 */
export function groupStatus(tools: PreinstalledToolInstallableViewState[]):
  | { kind: "ready" }
  | { kind: "notInstalled" }
  | { kind: "partial"; installed: number; total: number }
  | { kind: "update"; count: number } {
  const total = tools.length;
  const ready = tools.filter((tool) => tool.status === "upToDate").length;
  const updatable = tools.filter((tool) => tool.status === "update").length;
  if (updatable > 0) return { kind: "update", count: updatable };
  if (ready === total) return { kind: "ready" };
  if (ready === 0) return { kind: "notInstalled" };
  return { kind: "partial", installed: ready, total };
}

/** 单条工具行：名称/版本/状态 + 单条安装按钮（组内批量失败后可单独重试）。 */
function ToolRow({
  tool,
  cdnConfigured,
  onInstalled,
  disabled,
}: {
  tool: PreinstalledToolInstallableViewState;
  cdnConfigured: boolean;
  onInstalled: () => void;
  disabled: boolean;
}) {
  const platform = usePlatform();
  const { intl } = useNibiIntl();
  const text = (key: string, values?: Record<string, string | number>) =>
    intl.formatMessage({ id: `preinstalledTools.${key}` }, values);
  const presentation = TOOL_PRESENTATION[tool.toolId];
  const name = presentation ? text(presentation.nameKey) : tool.displayName;
  const [pending, setPending] = useState(false);
  const [failed, setFailed] = useState(false);
  const handleInstall = async () => {
    setPending(true);
    setFailed(false);
    try {
      if (!platform.installPreinstalledTool) throw new Error("预装工具命令不可用");
      const outcome = await platform.installPreinstalledTool(tool.toolId);
      if (outcome.status === "ok") onInstalled();
      else setFailed(true);
    } catch (error) {
      logger.warn("[PreinstalledTools] 安装失败", error);
      setFailed(true);
    } finally {
      setPending(false);
    }
  };
  return (
    <li
      className="flex flex-wrap items-center justify-between gap-2 border-t border-card-border/60 py-2 first:border-t-0"
      data-testid="preinstalled-tools-tool-row"
      data-tool-id={tool.toolId}
      data-install-status={tool.status}
    >
      <div className="min-w-0">
        <p className="text-ui-sm text-foreground">
          {name}
          <span className="ml-2 text-ui-caption text-foreground-subtle">{tool.version}</span>
        </p>
        {presentation ? (
          <p className="text-ui-caption text-foreground-subtle">
            {text(presentation.descriptionKey)}
          </p>
        ) : null}
        {failed ? (
          <p role="alert" className="text-ui-caption text-destructive">
            {text("installFailed")}
          </p>
        ) : null}
      </div>
      {tool.status === "upToDate" ? (
        <span className="text-ui-caption text-foreground-subtle">{text("upToDate")}</span>
      ) : cdnConfigured ? (
        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={pending || disabled}
          data-testid="preinstalled-tools-tool-install"
          data-action={tool.status}
          onClick={() => void handleInstall()}
        >
          {pending ? text("installing") : text(tool.status === "update" ? "update" : "install")}
        </Button>
      ) : null}
    </li>
  );
}

/** 能力包卡片：状态 + 一键准备 + 折叠的组内条目。 */
function BundleCard({
  group,
  state,
  onChanged,
}: {
  group: GroupTools;
  state: PreinstalledToolsViewState;
  onChanged: () => void;
}) {
  const platform = usePlatform();
  const { intl } = useNibiIntl();
  const text = (key: string, values?: Record<string, string | number>) =>
    intl.formatMessage({ id: `preinstalledTools.${key}` }, values);
  const [expanded, setExpanded] = useState(false);
  const [pending, setPending] = useState(false);
  const [currentToolId, setCurrentToolId] = useState<string | null>(null);
  const [progress, setProgress] = useState<PreinstalledToolInstallProgress | null>(null);
  const [error, setError] = useState<{ toolId: string; phase: string } | null>(null);
  useEffect(() => {
    const subscribe = platform.onPreinstalledToolInstallProgress;
    if (!subscribe) return;
    return subscribe((update) => {
      if (update.toolId === currentToolId) setProgress(update);
    });
  }, [platform, currentToolId]);

  const status = groupStatus(group.tools);
  const pendingTools = group.tools.filter((tool) => tool.status !== "upToDate");
  // 下载量只算还要装的条目（已就绪的不会重下）；占用按整组算（用户关心磁盘）。
  const downloadBytes = pendingTools.reduce((sum, tool) => sum + tool.downloadSizeBytes, 0);
  const installedBytes = group.tools.reduce((sum, tool) => sum + tool.installedSizeBytes, 0);
  const actionLabel =
    status.kind === "update"
      ? text("bundleUpdate", { count: status.count })
      : status.kind === "notInstalled"
        ? text("bundlePrepare")
        : text("bundleComplete", { count: pendingTools.length });

  const currentTool = group.tools.find((tool) => tool.toolId === currentToolId);
  const currentPresentation = currentTool ? TOOL_PRESENTATION[currentTool.toolId] : undefined;
  const currentName = currentTool
    ? currentPresentation
      ? text(currentPresentation.nameKey)
      : currentTool.displayName
    : null;

  const handlePrepare = async () => {
    if (!platform.installPreinstalledTool) return;
    setPending(true);
    setError(null);
    try {
      for (const tool of pendingTools) {
        setCurrentToolId(tool.toolId);
        setProgress({ toolId: tool.toolId, phase: "downloading" });
        const outcome = await platform.installPreinstalledTool(tool.toolId);
        if (outcome.status !== "ok") {
          setError({ toolId: tool.toolId, phase: outcome.failure.phase });
          break;
        }
      }
    } catch (error) {
      logger.warn("[PreinstalledTools] 批量准备失败", error);
      setError({ toolId: currentToolId ?? group.tools[0]?.toolId ?? "", phase: "unknown" });
    } finally {
      setPending(false);
      setCurrentToolId(null);
      onChanged();
    }
  };

  return (
    <section
      className="rounded-xl border border-card-border bg-card p-4"
      data-testid="preinstalled-tools-bundle"
      data-bundle-id={group.groupId}
      data-bundle-status={status.kind}
    >
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0">
          <p className="text-ui-base font-medium text-foreground">{text(group.titleKey)}</p>
          <p className="mt-0.5 text-ui-caption text-foreground-subtle">
            {text(group.descriptionKey)}
          </p>
        </div>
        {status.kind === "ready" ? (
          <Badge variant="secondary" data-testid="preinstalled-tools-bundle-ready">
            {text("bundleReady")}
          </Badge>
        ) : status.kind === "partial" ? (
          <Badge variant="secondary">
            {text("bundlePartial", { installed: status.installed, total: status.total })}
          </Badge>
        ) : status.kind === "update" ? (
          <Badge variant="outline" className="border-warning/40 text-warning">
            {text("bundleUpdateBadge", { count: status.count })}
          </Badge>
        ) : (
          <Badge variant="secondary">{text("bundleNotInstalled")}</Badge>
        )}
      </div>
      <p className="mt-2 text-ui-caption text-foreground-subtle">
        {text("bundleSize", {
          download: formatMegabytes(downloadBytes),
          installed: formatMegabytes(installedBytes),
        })}
      </p>
      {/* 原因：清单只读态顶部已有警告说明禁止改动本地目录；此时不渲染主 CTA「准备」，避免禁用实心主按钮造成可点击错觉。 */}
      {status.kind !== "ready" && state.cdnConfigured && state.catalogAvailable ? (
        <div className="mt-3">
          <Button
            type="button"
            variant="default"
            size="sm"
            disabled={pending}
            data-testid="preinstalled-tools-bundle-install"
            data-action={status.kind}
            onClick={() => void handlePrepare()}
          >
            {pending ? text("bundleInstalling") : actionLabel}
          </Button>
          {pending && currentName ? (
            <p
              className="mt-2 text-ui-caption text-foreground-subtle"
              data-testid="preinstalled-tools-install-progress"
            >
              {progress && progress.phase === "downloading"
                ? (progress.totalBytes ?? 0) > 0
                  ? text("installPhaseDownloading", {
                      received: formatMegabytes(progress.bytes ?? 0),
                      total: formatMegabytes(progress.totalBytes ?? 0),
                    })
                  : text("installPhaseDownloadingUnknown")
                : `${currentName} · ${text(INSTALL_PROGRESS_MESSAGE_KEYS[progress?.phase ?? "downloading"])}`}
            </p>
          ) : null}
          {error ? (
            <p
              role="alert"
              className="mt-2 text-ui-caption text-destructive"
              data-testid="preinstalled-tools-install-error"
            >
              {installFailureMessageKey(error.phase as never) === "downloadFailed"
                ? text("downloadFailed")
                : text("installFailed")}
            </p>
          ) : null}
        </div>
      ) : null}
      <button
        type="button"
        className="mt-3 text-ui-caption text-foreground-subtle underline-offset-2 hover:underline"
        data-testid="preinstalled-tools-bundle-toggle"
        aria-expanded={expanded}
        onClick={() => setExpanded((value) => !value)}
      >
        {expanded
          ? text("bundleHideTools")
          : text("bundleShowTools", { count: group.tools.length })}
      </button>
      {expanded ? (
        <ul className="mt-2" data-testid="preinstalled-tools-bundle-tools">
          {group.tools.map((tool) => (
            <ToolRow
              key={tool.toolId}
              tool={tool}
              cdnConfigured={state.cdnConfigured}
              disabled={pending || !state.catalogAvailable}
              onInstalled={onChanged}
            />
          ))}
        </ul>
      ) : null}
    </section>
  );
}

/** 已装条目行：名称/版本 + 移除；工程细节（入口、安装位置）收进诊断区。 */
function InstalledRow({
  tool,
  readOnly,
  onRemoved,
}: {
  tool: PreinstalledToolViewState;
  readOnly: boolean;
  onRemoved: () => void;
}) {
  const platform = usePlatform();
  const { intl } = useNibiIntl();
  const text = (key: string, values?: Record<string, string | number>) =>
    intl.formatMessage({ id: `preinstalledTools.${key}` }, values);
  const presentation = TOOL_PRESENTATION[tool.toolId];
  const name = presentation ? text(presentation.nameKey) : tool.displayName;
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const [failed, setFailed] = useState(false);
  const handleRemove = async () => {
    setConfirmOpen(false);
    setPending(true);
    setFailed(false);
    try {
      if (!platform.removePreinstalledToolEntry) throw new Error("预装工具命令不可用");
      await platform.removePreinstalledToolEntry(tool.toolId);
      onRemoved();
    } catch (error) {
      logger.warn("[PreinstalledTools] 移除入口失败", error);
      setFailed(true);
    } finally {
      setPending(false);
    }
  };
  return (
    <li
      className="flex flex-wrap items-center justify-between gap-2 border-t border-card-border/60 py-2 first:border-t-0"
      data-testid="preinstalled-tools-card"
      data-tool-id={tool.toolId}
    >
      <div className="min-w-0">
        <p className="text-ui-sm text-foreground">
          {name}
          <span className="ml-2 text-ui-caption text-foreground-subtle">{tool.version}</span>
          {tool.entryOutOfSync ? (
            <Badge
              variant="outline"
              className="ml-2 border-warning/40 text-warning"
              data-testid="preinstalled-tools-entry-out-of-sync"
            >
              {text("entryOutOfSync")}
            </Badge>
          ) : null}
        </p>
        {failed ? (
          <p role="alert" className="text-ui-caption text-destructive">
            {text("commandFailed")}
          </p>
        ) : null}
      </div>
      <Button
        type="button"
        variant="ghost"
        size="sm"
        disabled={pending || readOnly}
        data-testid="preinstalled-tools-remove"
        onClick={() => setConfirmOpen(true)}
      >
        {text("remove")}
      </Button>
      <AlertDialog open={confirmOpen} onOpenChange={setConfirmOpen}>
        <AlertDialogContent data-testid="preinstalled-tools-remove-confirm">
          <AlertDialogHeader>
            <AlertDialogTitle>
              {intl.formatMessage({ id: "preinstalledTools.removeTitle" }, { name })}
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
              {text("remove")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </li>
  );
}

/** 诊断信息：入口目录、无主文件、每个工具的入口文件（默认折叠）。 */
function Diagnostics({ state }: { state: PreinstalledToolsViewState }) {
  const { intl } = useNibiIntl();
  const text = (key: string, values?: Record<string, string | number>) =>
    intl.formatMessage({ id: `preinstalledTools.${key}` }, values);
  const [open, setOpen] = useState(false);
  return (
    <div data-testid="preinstalled-tools-advanced">
      <button
        type="button"
        className="text-ui-caption text-foreground-subtle underline-offset-2 hover:underline"
        aria-expanded={open}
        data-testid="preinstalled-tools-advanced-toggle"
        onClick={() => setOpen((value) => !value)}
      >
        {open ? text("advancedHide") : text("advancedShow")}
      </button>
      {open ? (
        <div className="mt-2 space-y-2 rounded-lg bg-surface p-3 text-ui-caption text-foreground-subtle">
          <p className="break-all font-mono" data-testid="preinstalled-tools-bin-dir">
            {text("advancedBinDir", { dir: state.binDir })}
          </p>
          {state.unmanagedEntryNames.length > 0 ? (
            <p data-testid="preinstalled-tools-unmanaged">
              {text("advancedUnmanaged", { count: state.unmanagedEntryNames.length })}
            </p>
          ) : null}
          {state.tools?.map((tool) => (
            <div key={tool.toolId} data-testid="preinstalled-tools-entries" data-tool-id={tool.toolId}>
              <p className="text-foreground">{tool.displayName}</p>
              <ul className="space-y-0.5">
                {tool.entries.map((entry) => (
                  <li
                    key={entry.name}
                    className="break-all font-mono"
                    data-testid="preinstalled-tools-entry"
                    data-entry-name={entry.name}
                    data-entry-present={entry.present}
                  >
                    {entry.name} → {entry.target}
                    {!entry.present ? ` (${text("entryMissing")})` : ""}
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </div>
      ) : null}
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
  const groups = state ? groupInstallableTools(state.installable) : [];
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
            {groups.length > 0 ? (
              <div className="space-y-3" data-testid="preinstalled-tools-installable-section">
                {groups.map((group) => (
                  <BundleCard key={group.groupId} group={group} state={state} onChanged={refresh} />
                ))}
              </div>
            ) : null}
            {state.catalogAvailable ? (
              <section className="space-y-3">
                <p
                  className="text-ui-sm font-medium text-foreground"
                  data-testid="preinstalled-tools-installed-section"
                >
                  {text("installedSection")}
                </p>
                {state.tools && state.tools.length > 0 ? (
                  <ul className="rounded-xl border border-card-border bg-card px-4 py-1">
                    {state.tools.map((tool) => (
                      <InstalledRow
                        key={tool.toolId}
                        tool={tool}
                        readOnly={!state.catalogAvailable}
                        onRemoved={refresh}
                      />
                    ))}
                  </ul>
                ) : (
                  <p
                    className="text-ui-sm text-foreground-subtle"
                    data-testid="preinstalled-tools-empty"
                  >
                    {text("empty")}
                  </p>
                )}
              </section>
            ) : null}
            <Diagnostics state={state} />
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
