import { useCallback, useEffect, useRef, useState } from "react";
import { Checkbox } from "@/components/ui/checkbox.js";
import { XIcon } from "lucide-react";
import { TID_CONFIRM_DIALOG_CONFIRM } from "@nibi/shared/test-ids";
import { Button } from "@/components/ui/button.js";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { useConfirmDialogStore } from "@/store/confirmDialogStore.js";
import { cn } from "@/components/lib/utils.js";
import {
  AUTOMATION_CONFIRM_DIALOG_CONTENT_CLASS,
  AUTOMATION_CONFIRM_DIALOG_DESCRIPTION_CLASS,
} from "@/settings/automationConfirmDialogPresentation.js";
import { SourceServerBoundaryDialogContent } from "@/remote/SourceServerBoundaryDialogContent.js";

export function ConfirmDialogHost() {
  const { intl } = useNibiIntl();
  const pendingRequest = useConfirmDialogStore((state) => state.pendingRequest);
  const settleConfirmation = useConfirmDialogStore((state) => state.settleConfirmation);

  const settleChoice = useConfirmDialogStore((state) => state.settleChoice);

  const displayedRequestRef = useRef(pendingRequest);
  if (pendingRequest) {
    // Promise 结算后 store 会立刻清空 pendingRequest，但 Radix 关闭动画还会保留一帧内容层。
    // 如果这里直接读取 pendingRequest，退场动画期间标题/描述会先变空，只剩“确认 / 取消”按钮闪一下。
    // 因此关闭完成前继续沿用最后一次可见内容，只让 open 状态控制弹窗退场。
    displayedRequestRef.current = pendingRequest;
  }
  const displayedRequest = pendingRequest ?? displayedRequestRef.current;
  const [checkboxSelection, setCheckboxSelection] = useState<{
    request: typeof displayedRequest;
    checked: boolean;
  }>({ request: undefined, checked: false });
  const open = Boolean(pendingRequest);
  const isAutomationConfirmation = displayedRequest?.presentation === "automation-confirmation";
  const isSourceServerBoundary = displayedRequest?.presentation === "source-server-boundary";
  const isUpdateConfirmation = displayedRequest?.presentation === "update-confirmation";
  const confirmLabel =
    displayedRequest?.confirmLabel ?? intl.formatMessage({ id: "common.confirm" });
  const cancelLabel = displayedRequest?.cancelLabel ?? intl.formatMessage({ id: "common.cancel" });
  const compact = displayedRequest?.compact === true;
  const destructive = displayedRequest?.confirmVariant === "destructive";
  const cancelRef = useRef<HTMLButtonElement>(null);
  const confirmRef = useRef<HTMLButtonElement>(null);
  const requiredAcknowledgement = displayedRequest?.requiredAcknowledgement === true;
  // 异步准备（例如永久删除预检）完成前，以及调用方明确禁用的动作，都不能确认。
  const confirmBlocked =
    displayedRequest?.preparePending === true || displayedRequest?.confirmDisabled === true;

  const handleOpenChange = useCallback(
    (nextOpen: boolean) => {
      // Bugfix: Radix 在点击遮罩或按 Esc 时只会回调 onOpenChange(false)。
      // 选择对话框保留 dismiss 与取消的区别；required acknowledgement 必须保持打开，避免未确认却被记为已读。
      if (!nextOpen && !requiredAcknowledgement) {
        settleChoice("dismiss");
      }
    },
    [requiredAcknowledgement, settleChoice],
  );

  const handleConfirm = useCallback(() => {
    if (confirmBlocked) return;
    settleConfirmation(true);
  }, [confirmBlocked, settleConfirmation]);

  useEffect(() => {
    if (!open || destructive || confirmBlocked) {
      return;
    }

    function handleKeyDown(event: KeyboardEvent) {
      if (event.key !== "Enter") {
        return;
      }

      // 带复选框的选择对话框保留焦点按钮的键盘语义，避免“不了”按 Enter 变成切换。
      if (
        displayedRequest?.checkbox &&
        event.target instanceof HTMLElement &&
        event.target.closest("button,input")
      )
        return;
      // 二次确认场景下如果不接 Enter，键盘用户会只能切到按钮再触发，
      // 体验和桌面端的确认弹窗不一致。这里在弹窗打开时统一兜住 Enter，保持可预期的确认手势。
      event.preventDefault();
      event.stopPropagation();
      settleConfirmation(true);
    }

    window.addEventListener("keydown", handleKeyDown, true);
    return () => {
      window.removeEventListener("keydown", handleKeyDown, true);
    };
  }, [open, destructive, confirmBlocked, settleConfirmation, displayedRequest]);

  if (isSourceServerBoundary) {
    return (
      <Dialog open={open} onOpenChange={handleOpenChange}>
        <DialogContent
          data-confirm-intent={displayedRequest?.intent}
          data-testid="source-server-boundary-dialog"
          showCloseButton={false}
          // Bug 原因：continuity dialog 曾用 bg-popover/98 组件级拼接 alpha，主题表面 token 因而无法统一维护。
          // 直接使用完整的 popover surface，保留对话框层级和专用 continuity panel。
          className="gap-0 overflow-hidden rounded-2xl border border-popover-border bg-popover/96 p-0 shadow-[var(--nibi-shadow-popover)] overscroll-contain sm:max-w-xl"
        >
          <SourceServerBoundaryDialogContent
            title={displayedRequest?.title}
            description={displayedRequest?.description}
            confirmLabel={confirmLabel}
            onConfirm={handleConfirm}
          />
        </DialogContent>
      </Dialog>
    );
  }

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent
        data-confirm-intent={displayedRequest?.intent}
        data-testid={displayedRequest?.testId}
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          if (destructive) {
            cancelRef.current?.focus();
          } else {
            confirmRef.current?.focus();
          }
        }}
        showCloseButton={false}
        overlayClassName={
          compact ? "bg-black/20 supports-backdrop-filter:backdrop-blur-[2px]" : undefined
        }
        className={cn(
          "gap-5 rounded-2xl border border-popover-border bg-popover/96 p-5 shadow-[var(--nibi-shadow-popover)] overscroll-contain",
          // 仅依赖共享弹框的响应式 max-width 时，不同入口所在 viewport 会让
          // 同一删除确认框看起来尺寸不一致。定时任务删除按设计固定同一 presentation。
          isAutomationConfirmation ? AUTOMATION_CONFIRM_DIALOG_CONTENT_CLASS : "sm:max-w-md",
          // 更新窗口只有 512px；固定窄宽并收紧间距，内容不再被外层 viewport 撑开。
          isUpdateConfirmation && "w-[calc(100%-2rem)] max-w-md gap-4 bg-popover",
          displayedRequest?.compact && "top-[44%] min-h-[161px] gap-4 sm:max-w-[400px]",
        )}
      >
        <DialogHeader className="min-w-0 gap-2">
          <DialogTitle
            className={cn(
              "text-ui-lg font-semibold text-foreground",
              isUpdateConfirmation && "text-ui-base font-medium",
            )}
          >
            {displayedRequest?.title}
          </DialogTitle>
          {displayedRequest?.description ? (
            <DialogDescription
              className={cn(
                "whitespace-pre-line pt-0.5 text-ui-base leading-6 text-foreground-subtle",
                isAutomationConfirmation && AUTOMATION_CONFIRM_DIALOG_DESCRIPTION_CLASS,
                isUpdateConfirmation && "pt-0 text-ui-sm leading-relaxed",
                // 停止 / 重启远端服务的任务清单可能很长；限高滚动保证按钮仍在视口内。
                displayedRequest?.scrollableDescription && "max-h-64 overflow-y-auto pr-1",
              )}
            >
              {displayedRequest.description}
            </DialogDescription>
          ) : null}
        </DialogHeader>
        <DialogFooter
          className={cn(
            "gap-2 sm:justify-end",
            // 更新窗口只有 512px，viewport 的 sm 断点会误用全宽纵排；只覆盖更新确认的布局。
            isUpdateConfirmation && "flex-row flex-wrap justify-end",
            displayedRequest?.checkbox && "flex-row flex-wrap items-center",
            // Automation 弹窗的最小高度会拉伸 Grid footer 行，按钮停在行顶导致视觉底距超过 20px。
            isAutomationConfirmation && "mt-auto",
          )}
        >
          {displayedRequest?.checkbox ? (
            <label className="mr-auto flex min-w-0 items-center gap-2 text-ui-base text-foreground-subtle">
              <Checkbox
                checked={
                  checkboxSelection.request === displayedRequest && checkboxSelection.checked
                }
                onCheckedChange={(value) => {
                  setCheckboxSelection({ request: displayedRequest, checked: value === true });
                  displayedRequest.checkbox?.onCheckedChange(value === true);
                }}
              />
              {displayedRequest.checkbox.label}
            </label>
          ) : null}
          <div
            className={displayedRequest?.checkbox ? "ml-auto flex items-center gap-2" : "contents"}
          >
            {requiredAcknowledgement ? null : (
              <Button
                type="button"
                ref={cancelRef}
                variant={compact ? "outline" : "secondary"}
                size={"lg"}
                onClick={() => settleConfirmation(false)}
                className={cn(
                  // 更新确认在 512px 窗口里按钮文案短，紧凑内边距避免 footer 溢出换行错乱。
                  isUpdateConfirmation ? "gap-1 px-2.5" : "h-11 gap-3 px-4 sm:h-9",
                  displayedRequest?.showKeyboardHints !== false && "justify-between sm:min-w-28",
                )}
              >
                <span>{cancelLabel}</span>
                {displayedRequest?.showKeyboardHints !== false ? (
                  <span className="font-mono text-ui-base text-foreground-subtle">esc</span>
                ) : null}
              </Button>
            )}
            <Button
              ref={confirmRef}
              type="button"
              // 普通确认沿用主按钮；仅显式声明 destructive 的不可恢复动作使用危险色。
              variant={displayedRequest?.confirmVariant ?? "default"}
              size={"lg"}
              data-testid={TID_CONFIRM_DIALOG_CONFIRM}
              onClick={handleConfirm}
              disabled={confirmBlocked}
              className={cn(
                isUpdateConfirmation ? "gap-1 px-2.5" : "h-11 gap-3 px-4 sm:h-9",
                // 破坏性确认不显示 Enter 提示（回车被守卫拦下），按钮也不能继续保留
                // justify-between 的右侧空槽，否则看起来像有一个看不清的快捷键符号。
                destructive
                  ? "justify-center sm:min-w-28"
                  : displayedRequest?.showKeyboardHints !== false && "justify-between sm:min-w-32",
              )}
            >
              <span>{confirmLabel}</span>
              {/* 破坏性确认的 Enter 被全局守卫拦下（回车不能确认），不能再显示 ⏎ 提示误导键盘用户。 */}
              {displayedRequest?.showKeyboardHints !== false && !destructive ? (
                <span className="text-ui-base text-primary-foreground/60">⏎</span>
              ) : null}
            </Button>
          </div>
        </DialogFooter>
        {displayedRequest?.showCloseButton && !requiredAcknowledgement ? (
          <DialogClose asChild>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={intl.formatMessage({ id: "common.close" })}
              className="absolute right-5 top-5 z-20 text-foreground-subtle hover:bg-surface-hover hover:text-foreground [app-region:no-drag]"
            >
              <XIcon className="size-4" strokeWidth={4 / 3} />
            </Button>
          </DialogClose>
        ) : null}
      </DialogContent>
    </Dialog>
  );
}
