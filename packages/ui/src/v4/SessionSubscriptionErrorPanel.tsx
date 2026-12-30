import { useCallback } from "react";
import { AlertCircleIcon } from "lucide-react";
import { TID_V4_RETRY_SUBSCRIBE } from "@nibi/shared/test-ids";
import { Button } from "@/components/ui/button.js";
import { toast } from "@/components/ui/toast.js";
import { useFeedbackStore } from "@/feedback/feedbackStore.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { buildErrorFeedbackDescription } from "@/lib/errorFeedbackDraft.js";

export interface SessionSubscriptionErrorPanelProps {
  error: string;
  sessionId: string;
  workspacePath: string;
  onReconnect: () => void;
}

export function SessionSubscriptionErrorPanel({
  error,
  sessionId,
  workspacePath,
  onReconnect,
}: SessionSubscriptionErrorPanelProps) {
  const { intl } = useNibiIntl();
  const openFeedbackSubmit = useFeedbackStore((state) => state.openSubmit);
  const handleOpenFeedback = useCallback(async () => {
    openFeedbackSubmit({
      title: error.slice(0, 80),
      type: "bug",
      module: "Agent任务执行失败",
      severity: "P2-中",
      includeLogs: true,
      description: buildErrorFeedbackDescription({
        message: error,
        contextLines: [
          intl.formatMessage({ id: "feedback.submit.template.section.taskInfo" }),
          intl.formatMessage({ id: "feedback.submit.template.section.taskId" }, { id: sessionId }),
          intl.formatMessage(
            { id: "feedback.submit.template.section.taskWorkspace" },
            { path: workspacePath },
          ),
        ],
        formatMessage: (id: string, values?: Record<string, string>) =>
          intl.formatMessage({ id }, values),
      }),
      screenshots: [],
    });
    toast(intl.formatMessage({ id: "chat.error.feedbackOpened" }));
  }, [error, intl, openFeedbackSubmit, sessionId, workspacePath]);

  const handleCopyError = useCallback(async () => {
    try {
      await navigator.clipboard?.writeText(error);
      toast(intl.formatMessage({ id: "chat.error.copyFull.copied" }));
    } catch {
      // Clipboard API may be unavailable in restricted or test hosts.
    }
  }, [error, intl]);

  return (
    <div className="flex flex-1 items-center justify-center p-4 text-ui-base">
      <div
        role="alert"
        className="flex w-full max-w-md flex-col items-center gap-3 rounded-2xl border border-destructive/20 bg-card/95 p-5 text-center shadow-[var(--nibi-shadow-card)] backdrop-blur-md"
      >
        <div className="flex size-9 items-center justify-center rounded-xl bg-destructive/10 text-destructive">
          <AlertCircleIcon className="size-4" aria-hidden="true" />
        </div>
        <p className="max-w-full break-words font-mono text-ui-sm text-destructive">{error}</p>
        <div className="flex flex-wrap items-center justify-center gap-2 pt-0.5">
          <Button type="button" variant="outline" size="sm" onClick={handleCopyError}>
            {intl.formatMessage({ id: "chat.error.copyFull" })}
          </Button>
          <Button type="button" variant="outline" size="sm" onClick={handleOpenFeedback}>
            {intl.formatMessage({ id: "chat.error.feedback" })}
          </Button>
          <Button
            type="button"
            size="sm"
            data-testid={TID_V4_RETRY_SUBSCRIBE}
            onClick={onReconnect}
          >
            {intl.formatMessage({ id: "workspaceSidebar.reconnect" })}
          </Button>
        </div>
      </div>
    </div>
  );
}
