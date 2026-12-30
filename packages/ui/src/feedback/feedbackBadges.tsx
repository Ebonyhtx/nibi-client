import { useEffect, useState, type ReactNode } from "react";
import { AlertCircle, DownloadIcon, ExternalLinkIcon, Loader2 } from "lucide-react";
import type { FeedbackTicketStatus } from "@nibi/shared";
import type { IFeedbackService } from "@nibi/services";
import { Button } from "@/components/ui/button.js";
import { toast } from "@/components/ui/toast.js";
import { usePlatform } from "@/hooks/usePlatform.js";
import { formatFeedbackStatusLabel, STATUS_META } from "@/feedback/feedbackMeta.js";
import { cn } from "@/components/lib/utils.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";

export const NIBI_GITHUB_ISSUES_URL = "https://github.com/Ebonyhtx/nibi-client/issues";

export function RequiredMarker() {
  return (
    <span aria-hidden="true" className="mr-1 text-destructive">
      *
    </span>
  );
}

export function StatusIndicator({
  status,
  withDot = true,
  children,
  className,
}: {
  status: FeedbackTicketStatus;
  withDot?: boolean;
  children?: ReactNode;
  className?: string;
}) {
  const meta = STATUS_META[status];
  const { intl } = useNibiIntl();
  return (
    <span
      className={cn(
        "inline-flex items-center gap-1 text-ui-base font-medium",
        meta.className,
        className,
      )}
    >
      {withDot ? <span className={cn("size-1.5 rounded-full", meta.dot)} /> : null}
      {children ?? formatFeedbackStatusLabel(status, intl.formatMessage)}
    </span>
  );
}

export function FeedbackErrorTip({ message }: { message: string }) {
  return (
    <div
      className="flex items-start gap-2 rounded-xl border border-red-500/25 bg-red-500/10 px-3 py-2 text-ui-base text-red-300"
      role="alert"
    >
      <AlertCircle className="mt-0.5 size-3.5 shrink-0 text-red-400" />
      <span className="break-words leading-relaxed">{message}</span>
    </div>
  );
}

type FeedbackModeState = "checking" | "connected" | "local";

/**
 * Decentralized feedback gate: when a self-hosted feedback service is connected, renders children;
 * otherwise provides redacted diagnostic log export + direct GitHub Issues reporting (zero Zitadel login).
 */
export function FeedbackLoginGate({
  feedbackService,
  children,
}: {
  feedbackService: IFeedbackService;
  children: ReactNode;
}) {
  const { locale } = useNibiIntl();
  const platform = usePlatform();
  const [state, setState] = useState<FeedbackModeState>("checking");
  const [exporting, setExporting] = useState(false);
  const [exportedPath, setExportedPath] = useState<string | null>(null);
  const isZh = locale.toLowerCase().startsWith("zh");

  useEffect(() => {
    let alive = true;
    const check = async () => {
      try {
        const loggedIn = await feedbackService.isLoggedIn();
        if (alive) setState(loggedIn ? "connected" : "local");
      } catch {
        if (alive) setState("local");
      }
    };
    void check();
    return () => {
      alive = false;
    };
  }, [feedbackService]);

  if (state === "connected") return <>{children}</>;

  if (state === "checking") {
    return (
      <div className="flex min-h-0 flex-1 items-center justify-center gap-2 p-8 text-ui-base text-foreground-subtle">
        <Loader2 className="size-4 animate-spin text-primary" />
        {isZh ? "正在检查反馈服务..." : "Checking feedback service..."}
      </div>
    );
  }

  const handleExportLogs = async () => {
    setExporting(true);
    try {
      const result = await platform.exportLogs();
      if (result.success) {
        setExportedPath(result.path ?? null);
        toast(
          isZh
            ? `已导出脱敏诊断日志${result.path ? `：${result.path}` : ""}`
            : `Redacted diagnostic bundle exported${result.path ? `: ${result.path}` : ""}`,
        );
      } else {
        toast(result.error ?? (isZh ? "导出诊断日志失败" : "Failed to export diagnostic logs"));
      }
    } catch (error) {
      toast(error instanceof Error ? error.message : String(error));
    } finally {
      setExporting(false);
    }
  };

  return (
    <div
      data-testid="feedback-local-export-panel"
      className="flex min-h-0 flex-1 flex-col items-center justify-center gap-4 p-8 text-center"
    >
      <div className="max-w-sm space-y-1.5">
        <p className="text-ui-base font-semibold text-foreground">
          {isZh ? "导出脱敏诊断包并在 GitHub 提交反馈" : "Export Diagnostic Bundle & Report on GitHub"}
        </p>
        <p className="text-ui-sm leading-relaxed text-foreground-subtle">
          {isZh
            ? "NIBI 以完全去中心化方式运行。您可以先导出自动脱敏的诊断日志包，再前往 GitHub Issues 提交问题。"
            : "NIBI runs fully decentralized without requiring a hosted account. Export a redacted diagnostic bundle and open an issue on GitHub."}
        </p>
      </div>
      <div className="flex flex-wrap items-center justify-center gap-2.5">
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={exporting}
          data-testid="feedback-export-logs"
          onClick={() => void handleExportLogs()}
        >
          {exporting ? (
            <Loader2 className="size-3.5 animate-spin" aria-hidden="true" />
          ) : (
            <DownloadIcon className="size-3.5" aria-hidden="true" />
          )}
          {isZh ? "导出脱敏诊断包" : "Export Diagnostic Logs"}
        </Button>
        <Button
          type="button"
          size="sm"
          data-testid="feedback-open-github-issues"
          onClick={() => platform.openExternal(NIBI_GITHUB_ISSUES_URL)}
        >
          <ExternalLinkIcon className="size-3.5" aria-hidden="true" />
          {isZh ? "前往 GitHub Issues" : "Open GitHub Issues"}
        </Button>
      </div>
      {exportedPath ? (
        <p className="max-w-sm break-all font-mono text-ui-xs text-foreground-subtle">
          {exportedPath}
        </p>
      ) : null}
    </div>
  );
}
