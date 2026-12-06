import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { NibiPermissionOption, NibiPermissionRequest } from "@nibi/shared";
import { PERMISSION_GUARDED_OPTION_ID, permissionGrantMode } from "@nibi/shared/nibi-protocol-v4";
import { useToolPresentationHostCapabilities } from "@/hooks/useToolPresentationHostCapabilities.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { DEFAULT_CODE_PREVIEW_SETTINGS } from "@/lib/codePreviewSettings.js";
import {
  shouldAvoidIosInputFocusZoom,
  useIsMobileTextInputViewport,
} from "@/lib/mobileTextInput.js";
import {
  getPermissionOptionDisplayKind,
  getPermissionRequestPreview,
  sortPermissionOptions,
} from "@/lib/permissionRequest.js";
import { useNibiStoreWithDefault } from "@/store/StoreProvider.js";
import { readRawToolCallFileSummaries } from "@/ToolCallBlocks/shared.js";
import {
  isWorkflowSettingsCarrier,
  usePermissionWorkflowSettings,
} from "@/permissionWorkflowSettings.js";
import { useFullAccessModeConfirmation } from "@/v4/FullAccessModeConfirmDialog.js";
import {
  buildPermissionBlockContext,
  buildPermissionToolCall,
  getPermissionDisplayReason,
  isWorkflowRefineOption,
  resolvePermissionBlockKind,
} from "./permissionDialogHelpers.js";
import { usePermissionKeyboardHandlers } from "./usePermissionKeyboardHandlers.js";

interface UsePermissionDialogControllerParams {
  request: NibiPermissionRequest;
  workspacePath: string;
  isWebRemoteControl: boolean;
  responding: boolean;
  permissionMode?: string;
  modeSwitch?: "choose" | "fullAccessOnly";
  onRespond: (
    requestId: string,
    option: NibiPermissionOption,
    feedback?: string,
    content?: Record<string, unknown>,
  ) => void;
}

export function usePermissionDialogController({
  request,
  workspacePath,
  isWebRemoteControl,
  responding,
  permissionMode,
  modeSwitch,
  onRespond,
}: UsePermissionDialogControllerParams) {
  const { intl } = useNibiIntl();
  const presentationCapabilities = useToolPresentationHostCapabilities(workspacePath);
  const isMobileTextInputViewport = useIsMobileTextInputViewport();
  // Bug 根因：反馈输入也会渲染在手机 Web 远控的 PermissionDialog 中，14px 输入框聚焦时会触发 iOS 页面放大。
  // 与 composer 复用同一套视口判断和 16px 兼容 token，桌面和非远控 Web 保持原有字号。
  const avoidIosInputFocusZoom = shouldAvoidIosInputFocusZoom({
    isMobileTextInputViewport,
    isWebRemoteControl,
  });
  // M5②.5 store 耦合剥离：主题/代码预览设置在宿主处取 store，向下走 props/render context。
  const theme = useNibiStoreWithDefault((state) => state.theme, "system");
  const codePreviewSettings = useNibiStoreWithDefault(
    (state) => state.codePreviewSettings,
    DEFAULT_CODE_PREVIEW_SETTINGS,
  );
  // 工作流确认窗的 Refine 选项不进按钮列表：它就是这个窗的反馈行（见 feedbackOption）。
  const refineOption = useMemo(
    () => request.options.find(isWorkflowRefineOption),
    [request.options],
  );
  const orderedOptions = useMemo(
    () =>
      sortPermissionOptions(request.options).filter((option) => !isWorkflowRefineOption(option)),
    [request.options],
  );
  const preview = useMemo(() => getPermissionRequestPreview(request), [request]);
  const toolCall = useMemo(() => buildPermissionToolCall(request, preview), [preview, request]);
  const rawFileSummaries = useMemo(
    () =>
      // 权限弹窗之前只认 preview.fileChanges，Write 请求如果只带 file_path/content，
      // 这里就会丢失文件摘要；改成复用聊天区同一套 edit 解析，避免两个入口展示结果不一致。
      readRawToolCallFileSummaries(toolCall.raw, {
        kind: toolCall.kind,
        title: toolCall.title,
        input: toolCall.input,
        output: toolCall.output,
        raw: toolCall.raw,
      }),
    [toolCall],
  );
  const blockKind = useMemo(
    () => resolvePermissionBlockKind(preview, toolCall, rawFileSummaries),
    [preview, rawFileSummaries, toolCall],
  );
  const blockContext = useMemo(
    () =>
      buildPermissionBlockContext(
        toolCall,
        rawFileSummaries,
        workspacePath,
        blockKind,
        intl.formatMessage({ id: "chat.permission.awaitingApproval" }),
        theme,
        codePreviewSettings,
      ),
    [blockKind, codePreviewSettings, intl, rawFileSummaries, theme, toolCall, workspacePath],
  );
  const displayReason = useMemo(() => getPermissionDisplayReason(request), [request]);
  // 工作流确认窗的两项 run 设置（WorkflowPermissionBlock 画，这里只存改过的值与「模型不可用」）。
  const isWorkflowAsk = blockKind === "workflow";
  const workflowSettings = usePermissionWorkflowSettings(request.requestId);
  const workflowSettingsContent = isWorkflowAsk ? workflowSettings.content : undefined;
  const isOptionBlocked = useCallback(
    (option: NibiPermissionOption) =>
      isWorkflowAsk && workflowSettings.blocked && isWorkflowSettingsCarrier(option),
    [isWorkflowAsk, workflowSettings.blocked],
  );
  const rootRef = useRef<HTMLDivElement | null>(null);
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [feedback, setFeedback] = useState("");
  const optionRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const feedbackInputRef = useRef<HTMLTextAreaElement | null>(null);
  const feedbackCompositionActiveRef = useRef(false);
  const feedbackInputFocusedRef = useRef(false);
  const denyOption = useMemo(
    () =>
      orderedOptions.find((option) =>
        getPermissionOptionDisplayKind(option.kind).startsWith("reject"),
      ),
    [orderedOptions],
  );
  // 反馈行的应答目标：工作流确认窗是 Refine（拒绝 + 修改意见升级为真实 user message），
  // 其他确认窗是 Deny（拒绝 + 反馈）。两种确认窗共用同一行输入，只换应答目标与文案，
  // 不再各画一套输入框——同一停靠区里两种反馈输入长得不一样是设计债。
  // 原因：复用 Deny 索引会让拒绝按钮和输入框同时高亮；输入行独立导航，提交才用目标选项。
  const feedbackOption = refineOption ?? (request.freeText === true ? denyOption : undefined);
  const hasFeedbackInput = Boolean(feedbackOption);
  const feedbackIndex = orderedOptions.length;
  const selectableCount = orderedOptions.length + (hasFeedbackInput ? 1 : 0);
  const isFeedbackSelected = hasFeedbackInput && selectedIndex === feedbackIndex;
  const [pickedMode, setPickedMode] = useState<"guarded" | "yolo">("guarded");
  // 当前模式已是 guarded/yolo 时没有“切换到哪”的选择：与上游 fullAccessOnly 的单按钮语义一致。
  const canPickMode =
    modeSwitch === "choose" && permissionMode !== "guarded" && permissionMode !== "yolo";
  const targetMode: "guarded" | "yolo" = canPickMode ? pickedMode : "yolo";
  const modeLabel = (mode: "guarded" | "yolo") =>
    intl.formatMessage({
      id: mode === "guarded" ? "mode.label.nibiAgent.guarded" : "mode.label.nibiAgent.yolo",
    });
  const switchLabel = (mode: string) =>
    intl.formatMessage({ id: "chat.permission.allowAndSwitch" }, { mode });
  // 切换到高权限模式前要过一次确认；确认是异步的，先记住这次要提交的选项与反馈。
  const pendingSwitchRef = useRef<{
    option: NibiPermissionOption;
    feedback?: string;
    content?: Record<string, unknown>;
  } | null>(null);
  const submitOption = useCallback(
    (option: NibiPermissionOption, feedbackText?: string, content?: Record<string, unknown>) => {
      if (content === undefined) {
        onRespond(request.requestId, option, feedbackText);
      } else {
        onRespond(request.requestId, option, feedbackText, content);
      }
    },
    [onRespond, request.requestId],
  );
  const applyModeSwitch = useCallback(
    (mode: string) => {
      const pending = pendingSwitchRef.current;
      pendingSwitchRef.current = null;
      if (!pending) return;
      // “允许并切换到自主模式”有独立的 optionId，内核据此先 SetMode(Guarded) 再放行。
      const option =
        mode === "guarded"
          ? { ...pending.option, optionId: PERMISSION_GUARDED_OPTION_ID }
          : pending.option;
      submitOption(option, pending.feedback, pending.content);
    },
    [submitOption],
  );
  const { requestModeSwitch, confirmDialog: modeConfirmDialog } = useFullAccessModeConfirmation({
    // fullAccessOnly 本身就是“只能切到完全访问”：即使快照模式看起来相同也要确认一次。
    currentMode: modeSwitch === "fullAccessOnly" ? "guarded" : permissionMode,
    onApplyModeSwitch: applyModeSwitch,
  });

  useEffect(() => {
    setSelectedIndex(0);
    // 草稿按 requestId 归零，避免一个请求的反馈（或工作流修改意见）泄漏进下一个确认窗。
    setFeedback("");
  }, [request.requestId]);

  useEffect(() => {
    if (orderedOptions.length === 0) return;
    if (feedbackInputFocusedRef.current) return;

    // 反馈输入框新增后，旧的 RAF 可能在用户获得输入焦点后才回调，重新抢回选项焦点。
    // 回调执行时再次确认焦点状态，避免打断用户输入。
    const frameId = requestAnimationFrame(() => {
      if (!feedbackInputFocusedRef.current) {
        if (isFeedbackSelected) feedbackInputRef.current?.focus();
        else optionRefs.current[selectedIndex]?.focus();
      }
    });

    return () => {
      cancelAnimationFrame(frameId);
    };
  }, [isFeedbackSelected, orderedOptions.length, request.requestId, selectedIndex]);

  const moveSelection = useCallback(
    (direction: 1 | -1) => {
      if (selectableCount === 0) return;
      feedbackInputFocusedRef.current = false;
      setSelectedIndex(
        (currentIndex) => (currentIndex + direction + selectableCount) % selectableCount,
      );
    },
    [selectableCount],
  );

  const respondWithOption = useCallback(
    (option: NibiPermissionOption) => {
      // 所选子代理模型已不可用：放行要等用户换一个，与「配置」弹层的 Apply 同一条规则。
      if (responding || isOptionBlocked(option)) return;
      const selectedKind = getPermissionOptionDisplayKind(option.kind);
      // 通用确认窗里 Deny 顺带把反馈行草稿作为拒绝理由发出；工作流确认窗的草稿属于 Refine，
      // 点 Deny 就是普通拒绝——否则一段修改意见会以普通拒绝理由的身份发出，
      // 模型收不到 workflow_refine_feedback 的升级递送。
      const trimmedFeedback =
        !refineOption && selectedKind.startsWith("reject") ? feedback.trim() : "";
      const content =
        workflowSettingsContent !== undefined && isWorkflowSettingsCarrier(option)
          ? { ...workflowSettingsContent }
          : undefined;
      // 只有 V4 明确声明了 modeSwitch 的完全访问选项才是“允许并切换模式”。
      // 旧快照没有这个字段，保持原来的单次授权语义（也避免旧 UX 突然多一次确认）。
      const switchMode =
        modeSwitch !== undefined && permissionGrantMode(option.optionId) === "yolo";
      if (!switchMode) {
        submitOption(option, trimmedFeedback || undefined, content);
        return;
      }
      pendingSwitchRef.current = {
        option,
        feedback: trimmedFeedback || undefined,
        content,
      };
      requestModeSwitch(targetMode);
    },
    [
      feedback,
      isOptionBlocked,
      modeSwitch,
      refineOption,
      requestModeSwitch,
      responding,
      submitOption,
      targetMode,
      workflowSettingsContent,
    ],
  );

  const submitFeedback = useCallback(() => {
    // 提交前 trim：CLI broker 对空白 freeText 落普通 deny，不能把纯空白当反馈。
    const trimmedFeedback = feedback.trim();
    if (responding || !feedbackOption || !trimmedFeedback) return;
    onRespond(request.requestId, feedbackOption, trimmedFeedback);
  }, [feedback, feedbackOption, onRespond, request.requestId, responding]);

  const confirmSelection = useCallback(() => {
    if (isFeedbackSelected) {
      submitFeedback();
      return;
    }
    const selectedOption = orderedOptions[selectedIndex];
    if (selectedOption) respondWithOption(selectedOption);
  }, [isFeedbackSelected, orderedOptions, respondWithOption, selectedIndex, submitFeedback]);

  const { handleFeedbackKeyDown, handleOptionKeyDown } = usePermissionKeyboardHandlers({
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
  });

  return {
    avoidIosInputFocusZoom,
    blockContext,
    blockKind,
    canPickMode,
    confirmSelection,
    displayReason,
    feedback,
    feedbackCompositionActiveRef,
    feedbackIndex,
    feedbackInputFocusedRef,
    feedbackInputRef,
    feedbackOption,
    handleFeedbackKeyDown,
    handleOptionKeyDown,
    isFeedbackSelected,
    isOptionBlocked,
    isWorkflowAsk,
    modeConfirmDialog,
    modeLabel,
    optionRefs,
    orderedOptions,
    presentationCapabilities,
    previewScope: preview.scope,
    refineOption,
    respondWithOption,
    rootRef,
    selectedIndex,
    setFeedback,
    setPickedMode,
    setSelectedIndex,
    switchLabel,
    targetMode,
    toolCall,
    workflowSettings,
    workflowSettingsContent,
  };
}
