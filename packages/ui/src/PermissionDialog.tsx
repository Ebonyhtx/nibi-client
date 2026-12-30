// 权限弹窗主体（状态与辅助逻辑已拆至 PermissionDialog/* 子模块）。
import { LoaderIcon } from "lucide-react";
import type { NibiPermissionOption, NibiPermissionRequest, NibiProvider } from "@nibi/shared";
import { InteractionRequestOriginBadge } from "@/InteractionRequestOriginBadge.js";
import { SaveWorkflowPermissionBlock } from "@/SaveWorkflowPermissionBlock.js";
import { WorkflowPermissionBlock } from "@/WorkflowPermissionBlock.js";
import { ToolPresentationCapabilitiesProvider } from "@/ToolCallBlocks/presentationCapabilities.js";
import { EditToolCallBlock } from "@/ToolCallBlocks/renderers/edit.js";
import { ExecuteToolCallBlock } from "@/ToolCallBlocks/renderers/execute.js";
import { FallbackToolCallBlock } from "@/ToolCallBlocks/renderers/fallback.js";
import { SearchToolCallBlock } from "@/ToolCallBlocks/renderers/search.js";
import { SkillToolCallBlock } from "@/ToolCallBlocks/renderers/skill.js";
import { WebFetchToolCallBlock } from "@/ToolCallBlocks/renderers/web-fetch.js";
import { cn } from "@/components/lib/utils.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { resolveToolCallIdentity } from "@/lib/toolIdentity.js";
import {
  McpPermissionBlock,
  PermissionOptionsSection,
  usePermissionDialogController,
} from "@/PermissionDialog/index.js";

export interface PermissionDialogProps {
  request: NibiPermissionRequest;
  responding?: boolean;
  responseError?: string;
  /** 会话当前的权限模式（`config.mode`：build/edit/plan/guarded/yolo…）。 */
  permissionMode?: string;
  /** payload 的模式切换能力；缺省 = 旧快照，不出现切换入口。 */
  modeSwitch?: "choose" | "fullAccessOnly";
  /**
   * `content` 只在工作流确认窗的放行应答上出现：用户在窗里改过的设置（docs/dynamic-workflow/launch.md
   * 「Adjusting the settings in the window」）。没改过即不传。
   */
  onRespond: (
    requestId: string,
    option: NibiPermissionOption,
    feedback?: string,
    content?: Record<string, unknown>,
  ) => void;
  workspacePath: string;
  /** 工作流确认窗的模型清单作用域与会话模型（宿主给）。 */
  workspaceIdentity?: string;
  remoteSessionId?: string;
  workflowSessionModel?: { providerId: string; modelId: string };
  provider?: NibiProvider;
  isWebRemoteControl?: boolean;
}

export function PermissionDialog({
  request,
  onRespond,
  workspacePath,
  workspaceIdentity,
  remoteSessionId,
  workflowSessionModel,
  provider,
  isWebRemoteControl = false,
  responding = false,
  responseError,
  permissionMode,
  modeSwitch,
}: PermissionDialogProps) {
  const { intl } = useNibiIntl();
  const controller = usePermissionDialogController({
    request,
    workspacePath,
    isWebRemoteControl,
    responding,
    permissionMode,
    modeSwitch,
    onRespond,
  });

  const PermissionBlock =
    controller.blockKind === "edit"
      ? EditToolCallBlock
      : controller.blockKind === "mcp"
        ? McpPermissionBlock
        : controller.blockKind === "skill"
          ? SkillToolCallBlock
          : controller.blockKind === "web-fetch"
            ? WebFetchToolCallBlock
            : controller.blockKind === "search"
              ? SearchToolCallBlock
              : controller.blockKind === "execute"
                ? ExecuteToolCallBlock
                : FallbackToolCallBlock;
  // 当前 Nibi Agent 的 ExitPlanMode 权限请求不再传 legacy switch_mode。
  // 这里复用 tool identity，避免审批弹窗和聊天区的计划模式工具分流再次漂移。
  const shouldUseSwitchModePlaceholder =
    resolveToolCallIdentity(controller.toolCall).family === "switch-mode";
  // 工作流确认窗自带本地化标题（「运行此工作流？」）和图主体，走独立块而不是通用预览块。
  const shouldUseWorkflowBlock = controller.isWorkflowAsk;
  // 保存确认窗同理，但问句、内容与选项都不同：没有图、没有 Refine，主体是落点 + 元数据 + 脚本。
  const shouldUseSaveWorkflowBlock = controller.blockKind === "saveWorkflow";
  // 限高布局目前只给保存确认窗（docs/dynamic-workflow/launch.md「`SaveWorkflow`」第 4 步）：窗口上限与
  // 问答窗（ElicitationDialog）相同；选项以上全部内容是**唯一**的纵向滚动区，选项、反馈行与确认
  // 隔一条细线钉在下面。滚动区用负外边距铺满窗宽，滚动条贴窗口边缘、细线横贯整窗。
  // 钉底只在屏幕够高（≥36rem）时成立；两种高度下都只有一个滚动容器。
  const bounded = shouldUseSaveWorkflowBlock;

  return (
    <div ref={controller.rootRef} className="w-full shrink-0 relative z-1">
      <div
        className={cn(
          "w-full rounded-2xl border border-popover-border bg-popover/96 shadow-[var(--nibi-shadow-popover)] supports-[backdrop-filter]:backdrop-blur-md",
          bounded
            ? "max-h-[min(72dvh,42rem)] overflow-y-auto overscroll-contain [@media(min-height:36rem)]:flex [@media(min-height:36rem)]:flex-col [@media(min-height:36rem)]:overflow-hidden"
            : "overflow-hidden",
        )}
        {...(bounded ? { "data-permission-dialog-bounded": "true" } : {})}
      >
        <div
          className={cn(
            "flex flex-col gap-3 p-3",
            bounded && "[@media(min-height:36rem)]:min-h-0 [@media(min-height:36rem)]:flex-1",
          )}
        >
          <div
            className={cn(
              "space-y-4",
              bounded &&
                "-mx-3 -mt-3 border-b border-border p-3 [@media(min-height:36rem)]:min-h-0 [@media(min-height:36rem)]:overflow-y-auto [@media(min-height:36rem)]:overscroll-contain",
            )}
            {...(bounded ? { "data-permission-dialog-scroll": "true" } : {})}
          >
            <div className="flex flex-wrap items-center gap-2">
              <p className="text-ui-base font-medium leading-tight text-foreground-subtle">
                {intl.formatMessage({ id: "chat.permission.title" })}
              </p>
              <InteractionRequestOriginBadge origin={request.origin} />
            </div>
            {!shouldUseSwitchModePlaceholder &&
            !shouldUseWorkflowBlock &&
            !shouldUseSaveWorkflowBlock &&
            controller.displayReason ? (
              <p className="text-ui-base leading-5 text-foreground">{controller.displayReason}</p>
            ) : null}
            {shouldUseSwitchModePlaceholder ? (
              <div className="flex items-center gap-2 text-ui-base text-foreground">
                <LoaderIcon className="size-4 shrink-0 animate-spin text-foreground-subtle" />
                <span className="animated-gradient-text font-medium">
                  {intl.formatMessage({
                    id: "chat.permission.switchMode.placeholder",
                  })}
                </span>
              </div>
            ) : shouldUseWorkflowBlock ? (
              // CLI 侧的 reason 是给协议诊断用的（"createWorkflow.runConfirmation: ..."），
              // 这里刻意不渲染 displayReason：块内的本地化标题才是给用户看的那句问句。
              <WorkflowPermissionBlock
                onSettingsBlockedChange={controller.workflowSettings.onBlockedChange}
                onSettingsChange={controller.workflowSettings.onContentChange}
                request={request}
                settingsDisabled={responding}
                workspacePath={workspacePath}
                {...(workspaceIdentity === undefined ? {} : { workspaceIdentity })}
                {...(remoteSessionId === undefined ? {} : { remoteSessionId })}
                {...(workflowSessionModel === undefined
                  ? {}
                  : { sessionModel: workflowSessionModel })}
              />
            ) : shouldUseSaveWorkflowBlock ? (
              // 同上：保存 gate 的问句（保存 / 覆盖两句）由块自己给出，不复用协议 reason。
              <SaveWorkflowPermissionBlock request={request} />
            ) : (
              // 审批直接使用 renderer，绕过 ToolCallBlock 时也必须提供宿主展示能力。
              <ToolPresentationCapabilitiesProvider value={controller.presentationCapabilities}>
                <PermissionBlock {...controller.blockContext} />
              </ToolPresentationCapabilitiesProvider>
            )}
          </div>

          <PermissionOptionsSection
            orderedOptions={controller.orderedOptions}
            selectedIndex={controller.selectedIndex}
            provider={provider}
            previewScope={controller.previewScope}
            workflowSettingsContent={controller.workflowSettingsContent}
            modeSwitch={modeSwitch}
            canPickMode={controller.canPickMode}
            targetMode={controller.targetMode}
            responding={responding}
            responseError={responseError}
            feedbackOption={controller.feedbackOption}
            refineOption={controller.refineOption}
            feedback={controller.feedback}
            feedbackIndex={controller.feedbackIndex}
            isFeedbackSelected={controller.isFeedbackSelected}
            avoidIosInputFocusZoom={controller.avoidIosInputFocusZoom}
            optionRefs={controller.optionRefs}
            feedbackInputRef={controller.feedbackInputRef}
            feedbackInputFocusedRef={controller.feedbackInputFocusedRef}
            feedbackCompositionActiveRef={controller.feedbackCompositionActiveRef}
            modeLabel={controller.modeLabel}
            switchLabel={controller.switchLabel}
            isOptionBlocked={controller.isOptionBlocked}
            onSelectIndex={controller.setSelectedIndex}
            onPickMode={controller.setPickedMode}
            onRespondWithOption={controller.respondWithOption}
            onOptionKeyDown={controller.handleOptionKeyDown}
            onFeedbackChange={controller.setFeedback}
            onFeedbackKeyDown={controller.handleFeedbackKeyDown}
            onConfirmSelection={controller.confirmSelection}
          />
        </div>
      </div>
      {controller.modeConfirmDialog}
    </div>
  );
}
