import type { KeyboardEvent as ReactKeyboardEvent, MutableRefObject } from "react";
import type { NibiPermissionOption } from "@nibi/shared";
import { MAX_PERMISSION_FEEDBACK_CHARS } from "@nibi/shared/nibi-protocol-v4";
import { cn } from "@/components/lib/utils.js";
import { Textarea } from "@/components/ui/textarea.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { resolveMobileInputTextSizeClassName } from "@/lib/mobileTextInput.js";

interface PermissionFeedbackRowProps {
  feedbackOption: NibiPermissionOption;
  refineOption?: NibiPermissionOption;
  feedback: string;
  feedbackIndex: number;
  isFeedbackSelected: boolean;
  avoidIosInputFocusZoom: boolean;
  feedbackInputRef: MutableRefObject<HTMLTextAreaElement | null>;
  feedbackInputFocusedRef: MutableRefObject<boolean>;
  feedbackCompositionActiveRef: MutableRefObject<boolean>;
  onSelectIndex: (index: number) => void;
  onFeedbackChange: (value: string) => void;
  onFeedbackKeyDown: (event: ReactKeyboardEvent<HTMLTextAreaElement>) => void;
}

export function PermissionFeedbackRow({
  feedbackOption,
  refineOption,
  feedback,
  feedbackIndex,
  isFeedbackSelected,
  avoidIosInputFocusZoom,
  feedbackInputRef,
  feedbackInputFocusedRef,
  feedbackCompositionActiveRef,
  onSelectIndex,
  onFeedbackChange,
  onFeedbackKeyDown,
}: PermissionFeedbackRowProps) {
  const { intl } = useNibiIntl();

  return (
    <label
      className={cn(
        "flex w-full cursor-text items-center gap-3 rounded-xl px-3 py-2 transition-colors",
        isFeedbackSelected
          ? "bg-selected shadow-[var(--nibi-shadow-active-row)] ring-1 ring-primary/35"
          : "hover:bg-hover/80",
      )}
    >
      <span
        className={cn(
          // 匹配 textarea 的首行行高和 1px 边框；手机输入行高不同，但序号字号不变。
          "mt-px w-5 shrink-0 self-start text-ui-base font-medium md:leading-relaxed",
          avoidIosInputFocusZoom ? "leading-6" : "leading-5",
          isFeedbackSelected ? "font-semibold text-primary" : "text-foreground-subtlest",
        )}
      >
        {feedbackIndex + 1}.
      </span>
      <Textarea
        ref={feedbackInputRef}
        rows={1}
        wrap="soft"
        value={feedback}
        maxLength={MAX_PERMISSION_FEEDBACK_CHARS}
        // Refine 行的文案按稳定 optionId 本地化：协议里的 name 是服务端英文兜底。
        aria-label={intl.formatMessage({
          id: refineOption
            ? "chat.permission.workflow.refine"
            : "chat.permission.feedback.ariaLabel",
        })}
        placeholder={intl.formatMessage({
          id: refineOption
            ? "chat.permission.workflow.refine.placeholder"
            : "chat.permission.feedback.placeholder",
        })}
        data-permission-feedback-option={feedbackOption.optionId}
        onFocus={() => {
          feedbackInputFocusedRef.current = true;
          onSelectIndex(feedbackIndex);
        }}
        onBlur={() => {
          feedbackInputFocusedRef.current = false;
        }}
        onChange={(event) => {
          onFeedbackChange(event.target.value);
        }}
        onCompositionStart={() => {
          feedbackCompositionActiveRef.current = true;
        }}
        onCompositionEnd={() => {
          feedbackCompositionActiveRef.current = false;
        }}
        onKeyDown={onFeedbackKeyDown}
        className={cn(
          // Bugfix: 拒绝反馈自动换行，但限制为 5 行并在输入框内滚动，避免窄屏遮住权限选项和确认按钮。
          "h-auto !min-h-5 max-h-[5lh] min-w-0 max-w-full overflow-y-auto rounded-none border-transparent bg-transparent !px-0 !py-0 font-medium shadow-none focus-visible:shadow-none hover:border-transparent focus-visible:border-transparent focus-visible:bg-transparent focus-visible:ring-0",
          resolveMobileInputTextSizeClassName({ avoidIosInputFocusZoom }),
        )}
      />
    </label>
  );
}
