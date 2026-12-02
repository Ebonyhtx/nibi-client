import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  TID_V4_TURN_NAVIGATOR,
  TID_V4_TURN_NAVIGATOR_ITEM,
  TID_V4_TURN_NAVIGATOR_TOOLTIP,
  testId,
} from "@nibi/shared/test-ids";
import { cn } from "@/components/lib/utils.js";
import { useMotionDisabled } from "@/lib/motionPreference.js";
import {
  HoverCard,
  HoverCardContent,
  HoverCardTrigger,
} from "@/components/ui/hover-card.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import {
  buildConversationTurnNavigatorItems,
  resolveConversationTurnNavigatorActiveUnitIndex,
  resolveConversationTurnNavigatorBarVisualState,
  resolveConversationTurnNavigatorVisualFocusItemIndex,
  type ConversationTurnNavigatorBarColorTone,
  type ConversationTurnNavigatorBarTone,
  type ConversationTurnNavigatorItem,
  type ConversationTurnNavigatorVirtualItem,
} from "@/v4/conversationTurnNavigatorHelpers.js";
import type { ConversationTurnRenderUnit } from "@/v4/conversationTurnRenderUnits.js";

export interface ConversationTurnNavigatorProps {
  renderUnits: readonly ConversationTurnRenderUnit[];
  scrollOffsetPx: number;
  viewportHeightPx: number;
  virtualItems: readonly ConversationTurnNavigatorVirtualItem[];
  activeQueryRowId?: number;
  isHydratingDirectory?: boolean;
  onJumpToQuery: (
    target: { unitIndex: number; rowId: number },
    behavior: ScrollBehavior,
  ) => void;
}

interface ConversationTurnNavigatorRailItemProps {
  item: ConversationTurnNavigatorItem;
  itemIndex: number;
  active: boolean;
  showScrollActiveColor: boolean;
  colorTone: ConversationTurnNavigatorBarColorTone;
  tone: ConversationTurnNavigatorBarTone;
  opacity: number;
  scaleX: number;
  translateYPx: number;
  prefersReducedMotion: boolean;
  onHoverChange: (itemIndex: number | undefined) => void;
  onJumpToQuery: ConversationTurnNavigatorProps["onJumpToQuery"];
}

/**
 * 单个导航条。hover/focus 只改变视觉状态实际变化的条目（自身与上下两个峰），
 * 其余条目的 props 全部相同，memo 直接跳过，不会重建全部 HoverCard。
 */
const ConversationTurnNavigatorRailItem = memo(function ConversationTurnNavigatorRailItem({
  item,
  itemIndex,
  active,
  showScrollActiveColor,
  colorTone,
  tone,
  opacity,
  scaleX,
  translateYPx,
  prefersReducedMotion,
  onHoverChange,
  onJumpToQuery,
}: ConversationTurnNavigatorRailItemProps) {
  const { intl } = useNibiIntl();
  return (
    <div
      className="absolute left-0 top-0 h-2.5 w-9"
      style={{ transform: `translateY(${translateYPx}px)` }}
    >
      <HoverCard closeDelay={80} openDelay={120}>
        <HoverCardTrigger asChild>
          <button
            type="button"
            aria-current={active ? "location" : undefined}
            aria-label={intl.formatMessage(
              { id: "chat.turnNavigator.jumpToQuery" },
              { index: String(itemIndex + 1) },
            )}
            data-testid={testId(TID_V4_TURN_NAVIGATOR_ITEM, item.key)}
            data-item-index={itemIndex}
            data-unit-index={item.unitIndex}
            data-turn-id={item.turnId}
            data-query-row-id={item.rowId}
            data-active={active ? "true" : "false"}
            data-running={item.isRunning ? "true" : "false"}
            data-visual-color-tone={colorTone}
            data-visual-scale={String(scaleX)}
            data-visual-tone={tone}
            onBlur={() => onHoverChange(undefined)}
            onClick={() =>
              onJumpToQuery(
                { unitIndex: item.unitIndex, rowId: item.rowId },
                prefersReducedMotion ? "auto" : "smooth",
              )
            }
            onFocus={() => onHoverChange(itemIndex)}
            onPointerEnter={() => onHoverChange(itemIndex)}
            onPointerLeave={() => onHoverChange(undefined)}
            className="flex h-2.5 w-9 items-center justify-start rounded-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-input-border-focused focus-visible:ring-offset-2 focus-visible:ring-offset-background"
          >
            <span
              className={cn(
                "block w-3 origin-left rounded-full transition-[height,opacity,transform,background-color] duration-150 ease-out motion-reduce:transition-none",
                colorTone === "focus" || showScrollActiveColor ? "h-0.5" : "h-[1.5px]",
                colorTone === "focus"
                  ? "bg-primary"
                  : colorTone === "muted" &&
                      (showScrollActiveColor ? "bg-primary" : "bg-foreground-subtlest"),
                item.isRunning && "animate-pulse motion-reduce:animate-none",
              )}
              style={{
                opacity: showScrollActiveColor
                  ? 0.96
                  : item.isRunning
                    ? Math.max(opacity, 0.78)
                    : colorTone === "focus"
                      ? opacity
                      : Math.min(opacity * 0.85, 0.65),
                transform: `scaleX(${scaleX})`,
              }}
            />
          </button>
        </HoverCardTrigger>
        <HoverCardContent
          align="start"
          side="right"
          sideOffset={8}
          data-testid={testId(TID_V4_TURN_NAVIGATOR_TOOLTIP, item.key)}
          className="w-80 max-w-[calc(100vw-2rem)] rounded-xl border border-popover-border/85 bg-popover/96 p-3.5 text-popover-foreground shadow-[var(--nibi-shadow-popover)] backdrop-blur-md"
        >
          <div className="space-y-2.5">
            <div className="flex items-start gap-2">
              <span className="mt-0.5 inline-flex h-5 shrink-0 items-center rounded-md border border-border/70 bg-surface px-1.5 font-mono text-ui-xs font-medium text-foreground-subtle">
                #{itemIndex + 1}
              </span>
              <p className="min-w-0 flex-1 line-clamp-2 whitespace-pre-line text-ui-base font-medium leading-5">
                {item.userPreview}
              </p>
            </div>
            <p
              className={cn(
                "line-clamp-3 whitespace-pre-line border-t border-border/60 pt-2 text-ui-base leading-5",
                item.assistantPreviewKind === "text"
                  ? "text-popover-foreground/80"
                  : "text-foreground-subtle",
              )}
            >
              {item.assistantPreview}
            </p>
          </div>
        </HoverCardContent>
      </HoverCard>
    </div>
  );
});

function ConversationTurnNavigatorImpl({
  renderUnits,
  scrollOffsetPx,
  viewportHeightPx,
  virtualItems,
  activeQueryRowId,
  isHydratingDirectory = false,
  onJumpToQuery,
}: ConversationTurnNavigatorProps) {
  const { intl } = useNibiIntl();
  const prefersReducedMotion = useMotionDisabled();
  const [interactionItemIndex, setInteractionItemIndex] = useState<number | undefined>(
    undefined,
  );
  const items = useMemo(
    () =>
      buildConversationTurnNavigatorItems(renderUnits, {
        assistantEmptyPreview: intl.formatMessage({
          id: "chat.turnNavigator.emptyAssistant",
        }),
        assistantRunningPreview: intl.formatMessage({
          id: "chat.turnNavigator.runningAssistant",
        }),
        userFallbackPreview: intl.formatMessage({
          id: "chat.turnNavigator.userFallback",
        }),
      }),
    [intl, renderUnits],
  );

  const activeUnitIndex = useMemo(
    () =>
      resolveConversationTurnNavigatorActiveUnitIndex({
        items,
        scrollOffsetPx,
        viewportHeightPx,
        virtualItems,
      }),
    [items, scrollOffsetPx, viewportHeightPx, virtualItems],
  );
  const itemIndexes = useMemo(() => {
    const byRowId = new Map<number, number>();
    const firstByUnitIndex = new Map<number, number>();
    items.forEach((item, index) => {
      byRowId.set(item.rowId, index);
      if (!firstByUnitIndex.has(item.unitIndex)) {
        firstByUnitIndex.set(item.unitIndex, index);
      }
    });
    return { byRowId, firstByUnitIndex };
  }, [items]);
  const activeItemIndex =
    (activeQueryRowId === undefined
      ? undefined
      : itemIndexes.byRowId.get(activeQueryRowId)) ??
    (activeUnitIndex === undefined
      ? undefined
      : itemIndexes.firstByUnitIndex.get(activeUnitIndex)) ??
    -1;
  const visualFocusItemIndex = resolveConversationTurnNavigatorVisualFocusItemIndex({
    activeItemIndex,
    interactionItemIndex,
  });
  const railScrollRef = useRef<HTMLDivElement>(null);
  const getRailScrollElement = useCallback(() => railScrollRef.current, []);
  const getRailItemKey = useCallback(
    (index: number) => items[index]?.key ?? index,
    [items],
  );
  const railVirtualizer = useVirtualizer({
    count: items.length,
    estimateSize: () => 10,
    getItemKey: getRailItemKey,
    getScrollElement: getRailScrollElement,
    overscan: 6,
  });
  const virtualRows = railVirtualizer.getVirtualItems();

  useEffect(() => {
    if (activeItemIndex < 0 || items.length < 2) return;
    railVirtualizer.scrollToIndex(activeItemIndex, { align: "auto" });
    const element = railScrollRef.current;
    if (!element) return;
    window.queueMicrotask(() => {
      if (railScrollRef.current !== element) return;
      // 目录从 tail 一次扩展到上千项时，scrollToIndex 与 virtualizer 的
      // measurement 更新处于同一个 commit，Chromium 可能合并 scroll 通知。补发通知
      // 只同步 rail observer，确保活动项对应的可视窗口立即挂载。
      element.dispatchEvent(new Event("scroll"));
    });
  }, [activeItemIndex, items.length, railVirtualizer]);

  if (items.length < 2) {
    return null;
  }

  return (
    <nav
      aria-label={intl.formatMessage({ id: "chat.turnNavigator.label" })}
      aria-busy={isHydratingDirectory}
      data-testid={TID_V4_TURN_NAVIGATOR}
      data-item-count={items.length}
      data-rendered-item-count={virtualRows.length}
      className="pointer-events-none invisible absolute inset-y-0 left-0 z-10 w-12 -translate-x-2 opacity-0 transition-[opacity,transform,visibility] duration-150 ease-out motion-reduce:transition-none @min-[864px]/conversation:visible @min-[864px]/conversation:translate-x-0 @min-[864px]/conversation:opacity-100"
    >
      <div
        ref={railScrollRef}
        // 只声明 overflow-y-auto 时，浏览器会把 overflow-x 计算为 auto；
        // hover 山峰横向放大后便可能触发横向滚动条，因此 rail 必须只开放纵向滚动。
        className="!scrollbar-hide pointer-events-auto absolute left-3 top-1/2 max-h-[calc(100%-6rem)] w-9 -translate-y-1/2 overflow-x-hidden overflow-y-auto py-1"
        onPointerLeave={() => setInteractionItemIndex(undefined)}
        onScroll={() => setInteractionItemIndex(undefined)}
      >
        <div
          className="relative w-9"
          style={{ height: `${railVirtualizer.getTotalSize()}px` }}
        >
          {virtualRows.map((virtualRow) => {
            const itemIndex = virtualRow.index;
            const item = items[itemIndex];
            if (!item) return null;
            const active = itemIndex === activeItemIndex;
            const visualState = resolveConversationTurnNavigatorBarVisualState({
              itemIndex,
              visualFocusItemIndex,
            });
            return (
              <ConversationTurnNavigatorRailItem
                key={item.key}
                item={item}
                itemIndex={itemIndex}
                active={active}
                showScrollActiveColor={visualFocusItemIndex === undefined && active}
                colorTone={visualState.colorTone}
                tone={visualState.tone}
                opacity={visualState.opacity}
                scaleX={visualState.scaleX}
                translateYPx={virtualRow.start}
                prefersReducedMotion={prefersReducedMotion}
                onHoverChange={setInteractionItemIndex}
                onJumpToQuery={onJumpToQuery}
              />
            );
          })}
        </div>
      </div>
    </nav>
  );
}

export const ConversationTurnNavigator = memo(ConversationTurnNavigatorImpl);
