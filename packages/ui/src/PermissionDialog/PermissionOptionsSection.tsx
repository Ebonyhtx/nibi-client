import type { KeyboardEvent as ReactKeyboardEvent, MutableRefObject } from "react";
import { ChevronDownIcon, Info } from "lucide-react";
import type { NibiPermissionOption, NibiProvider } from "@nibi/shared";
import { PERMISSION_FULL_ACCESS_OPTION_ID } from "@nibi/shared/nibi-protocol-v4";
import { resolveModeOptionIcon } from "@/chat-input-toolbar/display.js";
import { cn } from "@/components/lib/utils.js";
import { Button } from "@/components/ui/button.js";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import {
  getPermissionOptionDisplayKind,
  shouldPreferPermissionOptionName,
  type PermissionRequestScope,
} from "@/lib/permissionRequest.js";
import { workflowAdjustedOptionDescriptionId } from "@/permissionWorkflowSettings.js";
import type { WorkflowAskSettingsContent } from "@/components/workflow-timeline/workflowAskSettings.js";
import { InlinePermissionPrefixScopes } from "./PermissionBlockParts.js";
import { PermissionFeedbackRow } from "./PermissionFeedbackRow.js";
import {
  getOptionDescriptionMessageId,
  getOptionLabelMessageId,
  getProviderOptionNameMessageIds,
  isOfficialCuaProjectPermission,
  readPermissionRuleScopes,
} from "./permissionDialogHelpers.js";

export interface PermissionOptionsSectionProps {
  orderedOptions: NibiPermissionOption[];
  selectedIndex: number;
  provider?: NibiProvider;
  previewScope: PermissionRequestScope;
  workflowSettingsContent?: WorkflowAskSettingsContent;
  modeSwitch?: "choose" | "fullAccessOnly";
  canPickMode: boolean;
  targetMode: "guarded" | "yolo";
  responding: boolean;
  responseError?: string;
  feedbackOption?: NibiPermissionOption;
  refineOption?: NibiPermissionOption;
  feedback: string;
  feedbackIndex: number;
  isFeedbackSelected: boolean;
  avoidIosInputFocusZoom: boolean;
  optionRefs: MutableRefObject<Array<HTMLButtonElement | null>>;
  feedbackInputRef: MutableRefObject<HTMLTextAreaElement | null>;
  feedbackInputFocusedRef: MutableRefObject<boolean>;
  feedbackCompositionActiveRef: MutableRefObject<boolean>;
  modeLabel: (mode: "guarded" | "yolo") => string;
  switchLabel: (mode: string) => string;
  isOptionBlocked: (option: NibiPermissionOption) => boolean;
  onSelectIndex: (index: number) => void;
  onPickMode: (mode: "guarded" | "yolo") => void;
  onRespondWithOption: (option: NibiPermissionOption) => void;
  onOptionKeyDown: (event: ReactKeyboardEvent<HTMLButtonElement>) => void;
  onFeedbackChange: (value: string) => void;
  onFeedbackKeyDown: (event: ReactKeyboardEvent<HTMLTextAreaElement>) => void;
  onConfirmSelection: () => void;
}

export function PermissionOptionsSection({
  orderedOptions,
  selectedIndex,
  provider,
  previewScope,
  workflowSettingsContent,
  modeSwitch,
  canPickMode,
  targetMode,
  responding,
  responseError,
  feedbackOption,
  refineOption,
  feedback,
  feedbackIndex,
  isFeedbackSelected,
  avoidIosInputFocusZoom,
  optionRefs,
  feedbackInputRef,
  feedbackInputFocusedRef,
  feedbackCompositionActiveRef,
  modeLabel,
  switchLabel,
  isOptionBlocked,
  onSelectIndex,
  onPickMode,
  onRespondWithOption,
  onOptionKeyDown,
  onFeedbackChange,
  onFeedbackKeyDown,
  onConfirmSelection,
}: PermissionOptionsSectionProps) {
  const { intl } = useNibiIntl();

  return (
    <>
      {/* 反馈行曾被外层 gap-3 隔开；用同一 4px 视觉分组，保留 listbox 的权限选项边界。 */}
      <div className="shrink-0 space-y-1">
        <div
          role="listbox"
          aria-label={intl.formatMessage({ id: "chat.permission.title" })}
          className="space-y-1"
        >
          {orderedOptions.map((option, index) => {
            const isSelected = index === selectedIndex;
            const officialCuaProjectPermission = isOfficialCuaProjectPermission(option);
            const labelMessageId = officialCuaProjectPermission
              ? "chat.permission.cua.allowForProject"
              : option.name.trim().toLowerCase() === "always allow in this project" &&
                  previewScope === "command"
                ? "chat.permission.allowCommand"
                : getOptionLabelMessageId(option.kind);
            const nameMessageIds = getProviderOptionNameMessageIds(provider, option.name);
            const baseDescriptionMessageId = officialCuaProjectPermission
              ? "chat.permission.cua.allowForProject.description"
              : labelMessageId === "chat.permission.allowCommand"
                ? "chat.permission.allowCommand.description"
                : (nameMessageIds?.description ??
                  getOptionDescriptionMessageId(option.kind, previewScope));
            // 工作流确认窗改过设置：放行的两项改口说「按调整后的设置」（docs/dynamic-workflow/launch.md 「The options」）。
            const descriptionMessageId =
              workflowSettingsContent === undefined
                ? baseDescriptionMessageId
                : workflowAdjustedOptionDescriptionId(baseDescriptionMessageId);
            const blocked = isOptionBlocked(option);
            const fallbackLabel = labelMessageId
              ? intl.formatMessage({ id: labelMessageId })
              : null;
            const knownNameLabel = nameMessageIds
              ? intl.formatMessage({ id: nameMessageIds.label })
              : null;
            // Nibi Agent 协议里 option.name 才是给用户看的真实选项文案，kind 只表示按钮语义。
            const preferOptionName = shouldPreferPermissionOptionName(option);
            const label =
              (labelMessageId === "chat.permission.allowCommand"
                ? fallbackLabel
                : knownNameLabel) ??
              (preferOptionName ? option.name : (fallbackLabel ?? option.name));
            const description =
              (preferOptionName && !knownNameLabel) || !descriptionMessageId
                ? null
                : intl.formatMessage({ id: descriptionMessageId });
            const ruleScopes =
              getPermissionOptionDisplayKind(option.kind) === "allowAlways"
                ? readPermissionRuleScopes(option)
                : [];
            const switchRow =
              modeSwitch !== undefined && option.optionId === PERMISSION_FULL_ACCESS_OPTION_ID;
            if (switchRow) {
              const TargetIcon = resolveModeOptionIcon(targetMode);
              return (
                <div
                  key={option.optionId}
                  className={cn(
                    "relative flex w-full items-center gap-3 rounded-xl px-3 py-2 transition-colors",
                    isSelected
                      ? "bg-selected shadow-[var(--nibi-shadow-active-row)] ring-1 ring-primary/35"
                      : "hover:bg-hover/80",
                    blocked && "opacity-50",
                  )}
                >
                  <span
                    className={cn(
                      "w-5 shrink-0 self-center text-ui-base font-medium",
                      isSelected ? "font-semibold text-primary" : "text-foreground-subtlest",
                    )}
                  >
                    {index + 1}.
                  </span>
                  <span className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2 gap-y-1">
                    <button
                      type="button"
                      role="option"
                      data-testid="permission-allow-switch"
                      data-permission-option-kind={getPermissionOptionDisplayKind(option.kind)}
                      ref={(node) => {
                        optionRefs.current[index] = node;
                      }}
                      aria-label={switchLabel(modeLabel(targetMode))}
                      aria-selected={isSelected}
                      {...(blocked ? { "aria-disabled": true } : {})}
                      tabIndex={isSelected ? 0 : -1}
                      onClick={() => {
                        onRespondWithOption(option);
                      }}
                      onFocus={() => onSelectIndex(index)}
                      onKeyDown={onOptionKeyDown}
                      className="inline-flex items-center gap-1 text-left text-ui-base font-medium text-foreground outline-none after:absolute after:inset-0 after:rounded-xl"
                    >
                      {canPickMode ? (
                        intl.formatMessage({ id: "chat.permission.switchAction" })
                      ) : (
                        <>
                          <TargetIcon className="size-4 shrink-0" />
                          {switchLabel(modeLabel(targetMode))}
                        </>
                      )}
                    </button>
                    {canPickMode ? (
                      <DropdownMenu>
                        <DropdownMenuTrigger asChild>
                          <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            disabled={responding}
                            data-testid="permission-target-picker"
                            data-mode={targetMode}
                            aria-label={intl.formatMessage({ id: "chat.toolbar.mode.label" })}
                            onKeyDown={(event) => {
                              if (event.key === "Tab") {
                                event.preventDefault();
                                optionRefs.current[event.shiftKey ? index : index + 1]?.focus();
                              }
                            }}
                            className="relative z-1 h-7 gap-1 rounded-lg px-2 text-ui-base text-foreground-subtle"
                          >
                            <TargetIcon className="size-4" />
                            {modeLabel(targetMode)}
                            <ChevronDownIcon className="size-3.5" />
                          </Button>
                        </DropdownMenuTrigger>
                        <DropdownMenuContent side="top" align="start">
                          <DropdownMenuRadioGroup
                            value={targetMode}
                            onValueChange={(value) => {
                              if (value === "guarded" || value === "yolo") {
                                onPickMode(value);
                                // 菜单只选目标；底部确认键应提交本行，而不是先前高亮的允许一次。
                                onSelectIndex(index);
                              }
                            }}
                          >
                            {(["guarded", "yolo"] as const).map((mode) => {
                              const Icon = resolveModeOptionIcon(mode);
                              return (
                                <DropdownMenuRadioItem
                                  key={mode}
                                  value={mode}
                                  data-testid={`permission-target-${mode}`}
                                >
                                  <span className="inline-flex items-center gap-1">
                                    <Icon className="size-4" />
                                    {modeLabel(mode)}
                                  </span>
                                </DropdownMenuRadioItem>
                              );
                            })}
                          </DropdownMenuRadioGroup>
                        </DropdownMenuContent>
                      </DropdownMenu>
                    ) : null}
                  </span>
                </div>
              );
            }

            return (
              <button
                key={option.optionId}
                // exact rule 按产品语义不展示后，E2E 不能再靠可见规则文本猜 option；
                // 暴露规范化语义供无障碍自动化稳定选择，不泄露原始命令内容。
                data-permission-option-kind={getPermissionOptionDisplayKind(option.kind)}
                ref={(node) => {
                  optionRefs.current[index] = node;
                }}
                type="button"
                role="option"
                aria-label={label}
                aria-selected={isSelected}
                {...(blocked ? { "aria-disabled": true } : {})}
                tabIndex={isSelected ? 0 : -1}
                onClick={() => {
                  if (isSelected) {
                    onRespondWithOption(option);
                  } else {
                    onSelectIndex(index);
                  }
                }}
                onFocus={() => onSelectIndex(index)}
                onKeyDown={onOptionKeyDown}
                className={cn(
                  "flex w-full items-center gap-3 rounded-xl px-3 py-2 text-left outline-none transition-colors focus-visible:bg-selected",
                  isSelected
                    ? "bg-selected shadow-[var(--nibi-shadow-active-row)] ring-1 ring-primary/35"
                    : "hover:bg-hover/80",
                  blocked && "cursor-not-allowed opacity-50",
                )}
              >
                <span
                  className={cn(
                    "w-5 shrink-0 text-ui-base font-medium self-center",
                    isSelected ? "font-semibold text-primary" : "text-foreground-subtlest",
                  )}
                >
                  {index + 1}.
                </span>
                <span className="min-w-0 flex flex-1 flex-col">
                  <span className="flex min-w-0 flex-wrap items-baseline gap-x-3 gap-y-1">
                    <span className="text-ui-base font-medium text-foreground">{label}</span>
                    {ruleScopes.length > 0 ? (
                      <InlinePermissionPrefixScopes scopes={ruleScopes} />
                    ) : description ? (
                      <span className="text-ui-base leading-4 text-foreground-subtle">
                        {description}
                      </span>
                    ) : null}
                  </span>
                </span>
              </button>
            );
          })}
        </div>

        {feedbackOption ? (
          <PermissionFeedbackRow
            feedbackOption={feedbackOption}
            refineOption={refineOption}
            feedback={feedback}
            feedbackIndex={feedbackIndex}
            isFeedbackSelected={isFeedbackSelected}
            avoidIosInputFocusZoom={avoidIosInputFocusZoom}
            feedbackInputRef={feedbackInputRef}
            feedbackInputFocusedRef={feedbackInputFocusedRef}
            feedbackCompositionActiveRef={feedbackCompositionActiveRef}
            onSelectIndex={onSelectIndex}
            onFeedbackChange={onFeedbackChange}
            onFeedbackKeyDown={onFeedbackKeyDown}
          />
        ) : null}
      </div>

      {responseError ? (
        <p role="alert" className="shrink-0 text-ui-base text-destructive">
          {responseError}
        </p>
      ) : null}
      <div className="flex shrink-0 items-center justify-between gap-2 px-1">
        <p className="flex gap-2 text-ui-base items-center text-foreground-subtle">
          <Info className="text-foreground size-4 shrink-0" />
          {intl.formatMessage({ id: "chat.permission.keyboardHint" })}
        </p>
        <Button
          type="button"
          aria-label={intl.formatMessage({ id: "common.confirm" })}
          size="lg"
          onClick={onConfirmSelection}
          disabled={
            responding ||
            (isFeedbackSelected
              ? !feedback.trim()
              : orderedOptions[selectedIndex] === undefined ||
                isOptionBlocked(orderedOptions[selectedIndex]))
          }
          className="bg-primary text-primary-foreground hover:bg-primary/90"
        >
          {intl.formatMessage({ id: "common.confirm" })}
        </Button>
      </div>
    </>
  );
}
