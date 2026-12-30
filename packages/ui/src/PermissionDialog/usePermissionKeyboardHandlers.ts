import {
  useCallback,
  type KeyboardEvent as ReactKeyboardEvent,
  type MutableRefObject,
} from "react";
import type { NibiPermissionOption } from "@nibi/shared";
import { isImeComposingKeyEvent } from "@/lib/imeComposition.js";
import { focusLastWorkflowSettingsControl } from "@/permissionWorkflowSettings.js";
import { focusLastSaveWorkflowControl } from "./permissionDialogHelpers.js";

interface UsePermissionKeyboardHandlersParams {
  rootRef: MutableRefObject<HTMLDivElement | null>;
  optionRefs: MutableRefObject<Array<HTMLButtonElement | null>>;
  feedbackInputRef: MutableRefObject<HTMLTextAreaElement | null>;
  feedbackCompositionActiveRef: MutableRefObject<boolean>;
  orderedOptions: NibiPermissionOption[];
  hasFeedbackInput: boolean;
  feedbackIndex: number;
  isWorkflowAsk: boolean;
  blockKind: string;
  moveSelection: (direction: 1 | -1) => void;
  setSelectedIndex: (index: number) => void;
  respondWithOption: (option: NibiPermissionOption) => void;
  submitFeedback: () => void;
  confirmSelection: () => void;
}

export function usePermissionKeyboardHandlers({
  rootRef,
  optionRefs,
  feedbackInputRef,
  feedbackCompositionActiveRef,
  orderedOptions,
  hasFeedbackInput,
  feedbackIndex,
  isWorkflowAsk,
  blockKind,
  moveSelection,
  setSelectedIndex,
  respondWithOption,
  submitFeedback,
  confirmSelection,
}: UsePermissionKeyboardHandlersParams) {
  const handleFeedbackKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLTextAreaElement>) => {
      event.stopPropagation();
      if (
        isImeComposingKeyEvent({
          compositionActive: feedbackCompositionActiveRef.current,
          nativeEvent: event.nativeEvent,
        })
      ) {
        return;
      }
      if (event.key === "ArrowUp" || event.key === "ArrowDown" || event.key === "Tab") {
        event.preventDefault();
        moveSelection(event.key === "ArrowUp" || (event.key === "Tab" && event.shiftKey) ? -1 : 1);
        return;
      }
      if (event.key === "Enter") {
        event.preventDefault();
        submitFeedback();
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        feedbackInputRef.current?.blur();
      }
    },
    [feedbackCompositionActiveRef, feedbackInputRef, moveSelection, submitFeedback],
  );

  const handleOptionKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLButtonElement>) => {
      if (hasFeedbackInput && event.key === String(feedbackIndex + 1)) {
        event.preventDefault();
        setSelectedIndex(feedbackIndex);
        return;
      }
      if (event.key === "1" || event.key === "2" || event.key === "3") {
        const shortcutIndex = Number(event.key) - 1;
        const shortcutOption = orderedOptions[shortcutIndex];
        if (!shortcutOption) return;
        event.preventDefault();
        setSelectedIndex(shortcutIndex);
        respondWithOption(shortcutOption);
        return;
      }
      switch (event.key) {
        case "ArrowUp":
        case "ArrowLeft":
          event.preventDefault();
          moveSelection(-1);
          return;
        case "ArrowDown":
        case "ArrowRight":
          event.preventDefault();
          moveSelection(1);
          return;
        case "Tab": {
          // 长命令新增了阅读按钮，旧的选项循环会困住焦点；第一项反向 Tab 交还浏览器，
          // 按 DOM 顺序进入上方命令按钮，其正向 Tab 自然回到当前第一项，不触发授权。
          if (
            event.shiftKey &&
            optionRefs.current.indexOf(event.currentTarget) === 0 &&
            rootRef.current?.querySelector("[data-command-preview-toggle]")
          ) {
            return;
          }
          // 工作流确认窗：第一个选项上的 Shift+Tab 离开列表、回到上方的设置控件（阅读次序即焦点次序）。
          if (
            event.shiftKey &&
            optionRefs.current.indexOf(event.currentTarget) === 0 &&
            isWorkflowAsk &&
            focusLastWorkflowSettingsControl(rootRef.current)
          ) {
            event.preventDefault();
            return;
          }
          // 保存确认窗同理：第一个选项上的 Shift+Tab 回到上方滚动区的最后一个控件，正向 Tab 再按 DOM 次序走回当前选项。
          if (
            event.shiftKey &&
            optionRefs.current.indexOf(event.currentTarget) === 0 &&
            blockKind === "saveWorkflow" &&
            focusLastSaveWorkflowControl(rootRef.current)
          ) {
            event.preventDefault();
            return;
          }
          // 模式切换行：提交按钮与目标选择器是两个控件，正向 Tab 先到选择器，再回选项循环。
          if (!event.shiftKey && event.currentTarget.dataset.testid === "permission-allow-switch") {
            const picker = event.currentTarget.parentElement?.querySelector<HTMLButtonElement>(
              '[data-testid="permission-target-picker"]',
            );
            if (picker) {
              event.preventDefault();
              picker.focus();
              return;
            }
          }
          event.preventDefault();
          moveSelection(event.shiftKey ? -1 : 1);
          return;
        }
        case "Enter":
          event.preventDefault();
          confirmSelection();
          return;
        default:
          return;
      }
    },
    [
      blockKind,
      confirmSelection,
      feedbackIndex,
      hasFeedbackInput,
      isWorkflowAsk,
      moveSelection,
      optionRefs,
      orderedOptions,
      respondWithOption,
      rootRef,
      setSelectedIndex,
    ],
  );

  return {
    handleFeedbackKeyDown,
    handleOptionKeyDown,
  };
}
