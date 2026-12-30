/* oxlint-disable eslint(max-lines) -- 四类状态胶囊复用各类详情与既有操作，摘要和详情必须吃同一份数据源，同文件能保证两种形态共享同一内容优先级。 */
import {
  WorkflowAgentFace,
  SubagentCollectionIcon,
} from "@/components/workflow-timeline/WorkflowAgentFace.js";
import { SUBAGENT_WORKFLOW_COLOR } from "@/lib/subagentColors.js";
import { useToolPresentationCapabilities } from "@/ToolCallBlocks/presentationCapabilities.js";
import { useIsOfficeMode } from "@/hooks/useInterfaceMode.js";
import { useSecondClock } from "@/hooks/useRunningBackgroundTaskElapsedClock.js";
import {
  createContext,
  lazy,
  memo,
  Suspense,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type Dispatch,
  type MouseEvent,
  type ReactNode,
  type SetStateAction,
} from "react";
import { createLucideIcon } from "lucide-react";
import {
  ArrowRightIcon,
  CheckCircle2Icon,
  ChevronRightIcon,
  ChevronUpIcon,
  CircleCheckBigIcon,
  CircleIcon,
  FileDiffIcon,
  GoalIcon,
  HourglassIcon,
  PauseIcon,
  PencilIcon,
  PlayIcon,
  SquareIcon,
  SquareTerminalIcon,
  Workflow,
} from "lucide-react";
import {
  TID_V4_BACKGROUND_WORK_CANCEL,
  TID_V4_BACKGROUND_WORK_ITEM,
  testId,
} from "@nibi/shared/test-ids";
import type {
  GitChangeSourceId,
  GitRepositorySummary,
  NibiSessionRunningSubagent,
  NibiTaskChangeSummary,
} from "@nibi/shared";
import type {
  ActivitySummaryDismissed,
  BackgroundWorkSummary,
  GoalState,
  PlanState,
  WorkflowRunState,
} from "@nibi/shared/nibi-protocol-v4";
import type { ConversationSnapshot } from "@nibi/shared/nibi-protocol-v4";
import { ConversationFileSummaryPanel } from "@/v4/ConversationFileSummaryPanel.js";
import type { ConversationRowRenderContext } from "@/v4/conversationRowContext.js";
import { cn } from "@/components/lib/utils.js";
import { Button } from "@/components/ui/button.js";
import { RUN_STATUS_DOT } from "@/components/workflow-graph/run-status-presentation.js";
import { WorkflowRunRail } from "@/components/workflow-run-line/WorkflowRunRail.js";
import { foldWorkflowRunRail } from "@/lib/workflowRunLine.js";
import { useNowTicker } from "@/components/workflow-graph/use-now-ticker.js";
import { ControlHintTooltip } from "@/ControlHintTooltip.js";
import { formatBackgroundTaskElapsedLabel } from "@/BackgroundTaskElapsedLabel.js";
import { GitBranchSwitcher } from "@/GitBranchSwitcher.js";

const LazyGitActionMenu = lazy(() =>
  import("@/GitActionMenu.js").then((module) => ({ default: module.GitActionMenu })),
);
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import type {
  OpenSubagentDirectorySideTabRequest,
  OpenSubagentSideTabRequest,
  OpenWorkflowRunDirectorySideTabRequest,
} from "@/lib/workspaceSidePane.js";
import {
  buildConversationStatusPanelModel,
  buildActivityCapsuleSummary,
  collectWorkflowChildSessionIds,
  type ConversationStatusPanelRunningSubagent,
  type ConversationStatusPanelModel,
  type ConversationStatusPanelWorkflowRun,
} from "@/v4/conversationStatusPanelModel.js";
import type { ConversationStatusPanelWorkflowRunTarget } from "@/v4/conversationStatusPanelModel.js";
import {
  workflowRunOpenTarget,
  workflowRunWords,
  type ConversationStatusPanelWorkflowRunWords,
} from "@/v4/conversationStatusPanelModel.js";
import {
  buildConversationGoalIterationSummaries,
  getConversationGoalElapsedSeconds,
} from "@/v4/conversationGoalSummaryModel.js";

export interface ConversationStatusPanelProps {
  workspacePath: string;
  workspaceIdentity?: string;
  latestFileChanges?: ConversationSnapshot["latestFileChanges"];
  fileChangesContext?: ConversationRowRenderContext;
  gitSummary?: GitRepositorySummary | null;
  gitDirtyFileCount?: number;
  gitWorktreeReviewSourceId?: GitChangeSourceId | null;
  gitWorktreeChangeSummary?: { added: number; removed: number } | null;
  activeTaskChangeSummary?: NibiTaskChangeSummary | null;
  goal?: GoalState | null;
  plan?: PlanState | null;
  backgroundWorks?: readonly BackgroundWorkSummary[];
  /**
   * 跨轮成功数（CLI 权威投影 `completedActivityCount`）：成功独立 Subagent + completed
   * Workflow，排除 Workflow actor；不含 Bash。三态：null=完整历史读取失败（不显示数字），
   * undefined=旧 CLI 兼容（回退预览计数），数值=权威总数。
   */
  completedActivityCount?: number | null;
  /** 已收起的上一轮结束明细身份；权威记录与目录不删除，UI 只按这三类身份过滤明细。 */
  activitySummaryDismissed?: ActivitySummaryDismissed;
  runningSubagents?: readonly NibiSessionRunningSubagent[];
  /** 本会话 `snapshot.workflowRuns.runs`；与 backgroundWorks 在模型层按 workId ≡ runId 联接。 */
  workflowRuns?: readonly WorkflowRunState[];
  /**
   * 已结束的 workflow run 条数（journal 口径，`countEndedWorkflowRuns`）。
   * 面板不自己算：它手上的投影是 memory-only 的活状态，重启后为空，而这条计数恰恰要在重启后
   * 仍然正确。
   */
  endedWorkflowRunCount?: number;
  endedSubagentCount?: number;
  rootSessionId?: string;
  parentSessionId?: string;
  onRefreshGit?: () => void;
  onOpenGitReview?: (sourceId?: GitChangeSourceId) => void;
  onPauseGoal?: () => void;
  onResumeGoal?: () => void;
  /** 在主输入框编辑长目标；宿主切入 composer-edit-mode 并在提交时走 `sendGoalCommand`，与编辑队列消息一致。 */
  onEditGoal?: () => void;
  onOpenBackgroundBash?: (work: BackgroundWorkSummary) => void;
  onCancelBackgroundWork?: (workId: string) => void;
  onOpenSubagentSession?: (request: OpenSubagentSideTabRequest) => void;
  onOpenSubagentDirectory?: (request: OpenSubagentDirectorySideTabRequest) => void;
  onOpenWorkflowRun?: (target: ConversationStatusPanelWorkflowRunTarget) => void;
  onOpenWorkflowRunDirectory?: (request: OpenWorkflowRunDirectorySideTabRequest) => void;
}

// memo 组件默认 props 不内联创建数组，避免每次渲染生成新引用触发稳定引用边界测试。
const EMPTY_BACKGROUND_WORKS: readonly BackgroundWorkSummary[] = [];
const EMPTY_RUNNING_SUBAGENTS: readonly NibiSessionRunningSubagent[] = [];
const EMPTY_WORKFLOW_RUNS: readonly WorkflowRunState[] = [];

// 当前图标库没有 MonitorActivity；用单个 SVG 描边，避免叠加图标的背景遮住显示器轮廓。
const MonitorActivityIcon = createLucideIcon("MonitorActivity", [
  ["rect", { x: "2", y: "3", width: "20", height: "14", rx: "2", key: "screen" }],
  ["path", { d: "M8 21h8M12 17v4M5 10h3l2-4 3 8 2-4h4", key: "activity" }],
]);

// 胶囊只共享展开身份，不复制会话状态；同一输入框一次只打开一个详情。
const StatusCapsuleContext = createContext<{
  hiddenLabels: readonly string[];
  open: string | null;
  setOpen: Dispatch<SetStateAction<string | null>>;
} | null>(null);

export function ComposerStatusRow({
  children,
  className,
  compactBottom = false,
}: {
  children: ReactNode;
  className?: string;
  compactBottom?: boolean;
}) {
  const [open, setOpen] = useState<string | null>(null);
  const row = useRef<HTMLDivElement>(null);
  const [hiddenLabels, setHiddenLabels] = useState<string[]>([]);
  useLayoutEffect(() => {
    const element = row.current;
    if (!element) return;
    // 修复原因：1) getComputedStyle.maxWidth 为 "none" 时 parseFloat 返回 NaN，导致 Math.min 返回 NaN
    // 并跳过窄屏折叠；改以 Number.isFinite 回退 Infinity。
    // 2) 用 WeakSet 记录已监听按钮，避免每次 measure 重复调用 resize.observe。
    const observed = new WeakSet<HTMLElement>();
    const measure = () => {
      const buttons = [...element.querySelectorAll<HTMLElement>("[data-status-capsule]")];
      const sizes = buttons.map((button) => {
        const css = getComputedStyle(button);
        const title = button.querySelector("[data-capsule-label]");
        const range = document.createRange();
        if (title) range.selectNodeContents(title.firstElementChild ?? title);
        const textWidth = title ? range.getBoundingClientRect().width : 0;
        const icon = button.firstElementChild?.getBoundingClientRect().width ?? 0;
        const secondary = button.querySelector("[data-status-capsule-secondary]");
        const parsedGap = parseFloat(css.columnGap);
        const columnGap = Number.isFinite(parsedGap) ? parsedGap : 0;
        const gapCount = secondary ? 2 : 1;
        const fixed =
          icon +
          (secondary?.getBoundingClientRect().width ?? 0) +
          (parseFloat(css.paddingLeft) || 0) +
          (parseFloat(css.paddingRight) || 0) +
          (parseFloat(css.borderLeftWidth) || 0) +
          (parseFloat(css.borderRightWidth) || 0) +
          columnGap * gapCount;
        const parsedMax = parseFloat(css.maxWidth);
        return {
          id: button.dataset.statusCapsule!,
          full: fixed + textWidth,
          max: Number.isFinite(parsedMax) ? parsedMax : Number.POSITIVE_INFINITY,
        };
      });
      const rowCss = getComputedStyle(element);
      const parentCss = element.parentElement ? getComputedStyle(element.parentElement) : null;
      const availableWidth = element.parentElement
        ? Math.max(
            0,
            element.parentElement.clientWidth -
              (parseFloat(parentCss?.paddingLeft ?? "0") || 0) -
              (parseFloat(parentCss?.paddingRight ?? "0") || 0) -
              (parseFloat(rowCss.paddingLeft) || 0) -
              (parseFloat(rowCss.paddingRight) || 0) -
              (parseFloat(rowCss.borderLeftWidth) || 0) -
              (parseFloat(rowCss.borderRightWidth) || 0),
          )
        : element.clientWidth;
      const parsedRowGap = parseFloat(rowCss.columnGap);
      const rowGap = Number.isFinite(parsedRowGap) ? parsedRowGap : 0;
      const total =
        sizes.reduce((sum, item) => sum + Math.min(item.full, item.max), 0) +
        Math.max(0, sizes.length - 1) * rowGap;
      const next = sizes
        .filter(
          (item) =>
            ["todo", "git", "activity"].includes(item.id) &&
            (total > availableWidth + 0.5 || item.full > item.max + 0.5),
        )
        .map((item) => item.id);
      setHiddenLabels((previous) => (previous.join() === next.join() ? previous : next));
      buttons.forEach((button) => {
        if (!observed.has(button)) {
          observed.add(button);
          resize.observe(button);
        }
      });
    };
    const resize = new ResizeObserver(measure);
    resize.observe(element);
    if (element.parentElement) resize.observe(element.parentElement);
    const mutation = new MutationObserver(measure);
    mutation.observe(element, { childList: true, characterData: true, subtree: true });
    measure();
    return () => {
      resize.disconnect();
      mutation.disconnect();
    };
  }, []);
  const value = useMemo(() => ({ open, setOpen, hiddenLabels }), [open, hiddenLabels]);
  return (
    <StatusCapsuleContext.Provider value={value}>
      <div className="@container flex w-full min-w-0 max-w-full justify-center px-3">
        <div
          ref={row}
          data-testid="composer-status-row"
          // 修复原因：采用共轨灵动胶囊舱收束 1～4 项可变可见状态；empty:hidden 保证无内容时不占高度；
          // 只读态外层 dock 已有 pb-4，通过 compactBottom 消除双倍底边距。
          className={cn(
            "nibi-capsule-rail inline-flex min-w-0 max-w-full flex-wrap items-center justify-center gap-x-0.5 gap-y-1 rounded-full border-[0.5px] p-0.5 backdrop-blur-md empty:hidden @max-[420px]:gap-1 @max-[420px]:rounded-2xl",
            compactBottom ? "mb-0" : "mb-3",
            className,
          )}
        >
          {children}
        </div>
      </div>
    </StatusCapsuleContext.Provider>
  );
}

function StatusCapsuleTitle({ title }: { title: string }) {
  // 修复原因：超长 Goal 标题改为原生省略号并保留右侧间距，避免渐变裁切残字贴近累计耗时槽。
  return <span className="block min-w-0 truncate pr-0.5">{title}</span>;
}

function StatusPopoverHeader({
  right,
  title,
}: {
  right?: ReactNode;
  title: ReactNode;
}) {
  return (
    <div className="nibi-capsule-popover-header sticky -top-2 z-10 -mx-2 -mt-2 mb-1.5 flex min-h-8 items-center justify-between gap-2 bg-popover/96 px-4 pb-1.5 pt-2 backdrop-blur-md">
      <span className="truncate font-display text-ui-xs font-medium text-foreground-subtle">
        {title}
      </span>
      {right ? (
        <span className="flex shrink-0 items-center gap-1.5 text-ui-xs tabular-nums text-foreground-subtle">
          {right}
        </span>
      ) : null}
    </div>
  );
}

function TodoProgressRingIcon({
  active = false,
  completed,
  total,
}: {
  active?: boolean;
  completed: number;
  total: number;
}) {
  const ratio = total > 0 ? Math.max(0, Math.min(1, completed / total)) : 0;
  const radius = 5.5;
  const circumference = 2 * Math.PI * radius;
  const dashOffset = circumference * (1 - ratio);
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 16 16"
      className={cn("size-4 shrink-0", active ? "text-primary" : "text-foreground-subtle")}
      fill="none"
    >
      <circle cx="8" cy="8" r={radius} className="stroke-border" strokeWidth="1.6" />
      {ratio > 0 ? (
        <circle
          cx="8"
          cy="8"
          r={radius}
          className="stroke-current transition-[stroke-dashoffset] duration-200"
          strokeWidth="1.75"
          strokeLinecap="round"
          strokeDasharray={circumference}
          strokeDashoffset={dashOffset}
          transform="rotate(-90 8 8)"
        />
      ) : active ? (
        <circle cx="8" cy="8" r="2.1" className="fill-current" />
      ) : null}
    </svg>
  );
}

export function StatusCapsule({
  id,
  label,
  secondary,
  icon,
  children,
  tone,
  attention = false,
  accessibleDetail,
  tooltip,
  dataAttributes,
}: {
  id: string;
  label: ReactNode;
  secondary?: ReactNode;
  icon: ReactNode;
  children: ReactNode;
  tone?: "active" | "verified" | "idle" | "warning" | "destructive";
  attention?: boolean;
  accessibleDetail?: string;
  tooltip?: string;
  dataAttributes?: Record<`data-${string}`, string | number | undefined>;
}) {
  const shared = useContext(StatusCapsuleContext);
  const hideLabel = shared?.hiddenLabels.includes(id) ?? false;
  const [localOpen, setLocalOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const setSharedOpen = shared?.setOpen;
  useEffect(
    () => () => {
      // 状态消失时清除展开身份，避免同类状态再次出现时自动展开。
      setSharedOpen?.((current) => (current === id ? null : current));
    },
    [id, setSharedOpen],
  );
  const open = shared ? shared.open === id : localOpen;
  useEffect(() => {
    if (attention) trigger.current?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [attention]);
  const collapsedAriaLabel =
    hideLabel && typeof label === "string"
      ? accessibleDetail
        ? `${label} · ${accessibleDetail}`
        : label
      : undefined;
  const resolvedTooltip =
    tooltip ??
    (typeof label === "string"
      ? accessibleDetail
        ? `${label} · ${accessibleDetail}`
        : label
      : accessibleDetail);
  return (
    <Popover
      open={open}
      onOpenChange={(next) => (shared ? shared.setOpen(next ? id : null) : setLocalOpen(next))}
    >
      <PopoverTrigger asChild>
        <Button
          ref={trigger}
          type="button"
          variant="ghost"
          size="sm"
          data-status-capsule={id}
          data-capsule-tone={tone}
          {...dataAttributes}
          title={resolvedTooltip}
          aria-label={collapsedAriaLabel}
          className={cn(
            "nibi-status-capsule relative grid h-7 min-w-min max-w-64 shrink gap-1.5 rounded-full border-0 bg-transparent px-2.5 text-ui-base shadow-none @max-[640px]:gap-1 @max-[640px]:px-2",
            // flex 的 min-w-0 会把外框缩得比固定图标与数字更窄；Grid 最小列宽保护这些槽位。
            hideLabel
              ? "grid-cols-[auto_auto] shrink-0"
              : secondary != null
                ? "grid-cols-[auto_minmax(0,1fr)_auto]"
                : "grid-cols-[auto_minmax(0,1fr)]",
            tone === "warning" && "text-warning",
            tone === "destructive" && "text-destructive",
          )}
        >
          <span
            className={cn(
              "flex h-4 shrink-0 items-center justify-center",
              id === "activity" ? "min-w-4" : "w-4",
              tone === "active" ? "text-primary" : "text-foreground-subtle",
            )}
          >
            {icon}
          </span>
          <span
            data-capsule-label
            aria-hidden={hideLabel || undefined}
            className={cn(
              "min-w-0 text-ui-base",
              hideLabel
                ? "pointer-events-none invisible absolute w-max whitespace-nowrap"
                : "overflow-hidden",
            )}
          >
            {typeof label === "string" ? <StatusCapsuleTitle title={label} /> : label}
          </span>
          {secondary != null ? (
            <span
              data-status-capsule-secondary
              className="flex shrink-0 items-center gap-1 text-ui-sm text-foreground-subtle tabular-nums"
            >
              {secondary}
            </span>
          ) : null}
        </Button>
      </PopoverTrigger>
      {/* 交由 Radix Presence 控制挂卸载，使关闭动效完整；切兄弟段时不提前 dismiss 导致闪烁。 */}
      <PopoverContent
        side="top"
        align="center"
        collisionPadding={12}
        data-status-capsule-content={id}
        onPointerDownOutside={(event) => {
          const target = event.target;
          if (target instanceof Element && target.closest("[data-status-capsule]")) {
            event.preventDefault();
          }
        }}
        className={cn(
          "composer-status-popover w-80 max-w-[calc(100vw-1.5rem)] max-h-[min(76dvh,var(--radix-popover-content-available-height))] gap-0 overflow-y-auto rounded-xl p-2",
          // 详情浮层用面板级柔和投影，与共轨胶囊的轻投影分开；不用共享浮层的 popover 阴影。
          "shadow-(--shadow-status-panel)",
        )}
      >
        {children}
      </PopoverContent>
    </Popover>
  );
}

function formatDurationUnits(
  totalSeconds: number,
  formatMessage: ReturnType<typeof useNibiIntl>["intl"]["formatMessage"],
) {
  const seconds = Math.max(0, Math.floor(totalSeconds));
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  const restSeconds = seconds % 60;
  const hourUnit = formatMessage({ id: "chat.summaryPanel.duration.hours" });
  const minuteUnit = formatMessage({ id: "chat.summaryPanel.duration.minutes" });
  const secondUnit = formatMessage({ id: "chat.summaryPanel.duration.seconds" });
  const parts: string[] = [];

  if (hours > 0) {
    parts.push(`${hours}${hourUnit}`);
  }
  if (minutes > 0) {
    parts.push(`${minutes}${minuteUnit}`);
  }
  if (restSeconds > 0 || parts.length === 0) {
    parts.push(`${restSeconds}${secondUnit}`);
  }
  return parts.join(" ");
}

function getBackgroundWorkElapsedMs(work: BackgroundWorkSummary, now: number) {
  return Math.max(0, now - work.startedAt);
}

/** run 行的时长：不带「已运行」前缀，且超过一小时去掉秒——逐秒跳动的数字只是噪音。 */
function formatWorkflowRunElapsed(
  elapsedMs: number,
  formatMessage: ReturnType<typeof useNibiIntl>["intl"]["formatMessage"],
) {
  const seconds = Math.max(0, Math.floor(elapsedMs / 1000));
  return formatDurationUnits(seconds >= 3600 ? seconds - (seconds % 60) : seconds, formatMessage);
}

/** run 「此刻在做什么」的词，按 i18n 拼成一句（规则在模型层的 `workflowRunWords`）。 */
function formatWorkflowRunWords(
  words: ConversationStatusPanelWorkflowRunWords,
  formatMessage: ReturnType<typeof useNibiIntl>["intl"]["formatMessage"],
) {
  switch (words.kind) {
    case "status":
      return formatMessage({ id: `chat.toolCall.workflow.run.status.${words.status}` });
    case "steps":
      return formatMessage(
        { id: "chat.toolCall.workflow.card.steps" },
        { done: String(words.done), total: String(words.total) },
      );
    case "phases":
      return words.text;
  }
}

/** 未命名的判定：`title ≡ runId`（见 `ConversationStatusPanelWorkflowRun.title`）。 */
function workflowRunDisplayName(run: ConversationStatusPanelWorkflowRun): string | null {
  return run.title && run.title !== run.runId ? run.title : null;
}

/** 单盏状态灯（pending 空心、running 脉冲），与卡片、侧栏同一套 `STATUS_DOT`。 */
function WorkflowRunLamp({ status }: { status: "pending" | "running" }) {
  return (
    <span
      aria-hidden="true"
      data-workflow-run-lamp={status}
      className={cn("size-1.5 shrink-0 rounded-full", RUN_STATUS_DOT[status])}
    />
  );
}

function RunningWorkCancelButton({
  workId,
  onCancel,
}: {
  workId: string;
  onCancel?: (workId: string) => void;
}) {
  const { intl } = useNibiIntl();
  const handleClick = useCallback(
    (event: MouseEvent<HTMLButtonElement>) => {
      event.stopPropagation();
      onCancel?.(workId);
    },
    [onCancel, workId],
  );

  if (!onCancel) return null;

  return (
    <Button
      type="button"
      variant="ghost"
      size="sm"
      data-testid={testId(TID_V4_BACKGROUND_WORK_CANCEL, workId)}
      aria-label={intl.formatMessage({
        id: "chat.summaryPanel.stopRunningBackgroundTask",
      })}
      onClick={handleClick}
      className="pointer-events-auto relative z-[2] ml-auto h-7 shrink-0 px-2 text-ui-sm text-foreground [@media(hover:none)]:h-9"
    >
      <SquareIcon aria-hidden className="size-3 fill-current" />
      {intl.formatMessage({ id: "chat.statusPanel.runningStop" })}
    </Button>
  );
}

export function buildRunningSubagentOpenRequest({
  parentSessionId,
  rootSessionId,
  subagent,
}: {
  parentSessionId?: string;
  rootSessionId?: string;
  subagent: NibiSessionRunningSubagent;
}): OpenSubagentSideTabRequest | null {
  if (!parentSessionId) return null;
  return {
    rootSessionId: rootSessionId ?? parentSessionId,
    parentSessionId,
    childSessionId: subagent.childSessionId,
    subagentType: subagent.subagentType,
    title: subagent.title,
  };
}

/** 终端行：首行标题、末行时长 + 停滞指示 + 停止；整行透明按钮承接「打开输出」。 */
function RunningStatusItem({
  now,
  onOpenBackgroundBash,
  onCancelBackgroundWork,
  work,
}: {
  now: number;
  onOpenBackgroundBash?: (work: BackgroundWorkSummary) => void;
  onCancelBackgroundWork?: (workId: string) => void;
  work: BackgroundWorkSummary;
}) {
  const { intl } = useNibiIntl();

  return (
    <li
      data-testid={testId(TID_V4_BACKGROUND_WORK_ITEM, work.workId)}
      data-background-task-kind={work.kind}
      data-work-id={work.workId}
      data-work-status={work.status}
      data-work-stalled={work.stalled === true ? "true" : undefined}
      className="group relative flex min-w-0 items-start gap-2 rounded-lg px-2 py-2 hover:bg-[var(--color-hover)]"
    >
      {onOpenBackgroundBash ? (
        <button
          type="button"
          className="absolute inset-0 rounded-lg focus-visible:outline-ring"
          aria-label={intl.formatMessage({ id: "bashOutput.open" }, { title: work.title })}
          data-testid="background-bash-open"
          onClick={() => onOpenBackgroundBash(work)}
        />
      ) : null}
      <SquareTerminalIcon className="pointer-events-none relative z-[1] mt-0.5 size-4 shrink-0 text-foreground-subtle" />
      <div className="pointer-events-none relative z-[1] flex min-w-0 flex-1 flex-col gap-1.5">
        <p className="line-clamp-2 break-words [overflow-wrap:anywhere] text-ui-base leading-5 text-foreground">
          {work.title}
        </p>
        <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-ui-base">
          <span className="shrink-0 tabular-nums text-foreground-subtle">
            {formatBackgroundTaskElapsedLabel(
              getBackgroundWorkElapsedMs(work, now),
              intl.formatMessage,
            )}
          </span>
          {/* 停滞指示（内核无进展提醒已送达、此后没有新进展）：与既有通知行同一枚沙漏视觉语言，
              只描述事实不引导停止；要停用既有取消入口，不另加第二套停止语义。 */}
          {work.stalled === true ? (
            <span
              data-testid="background-work-stalled"
              className="flex min-w-0 items-center gap-1 text-foreground-subtle"
            >
              <HourglassIcon className="size-3.5 shrink-0" aria-hidden />
              {intl.formatMessage({ id: "chat.statusPanel.backgroundWork.stalled" })}
            </span>
          ) : null}
          {work.cancellable !== false ? (
            <RunningWorkCancelButton workId={work.workId} onCancel={onCancelBackgroundWork} />
          ) : null}
        </div>
      </div>
    </li>
  );
}

/**
 * run 行的 Stop（docs/dynamic-workflow/presentation.md「Other places a run appears」）：沿用
 * 幽灵按钮（方块 + 「停止」），悬停或键盘焦点落进这一行时出现、时长淡出；触屏上常驻。
 * 隐藏时同时关掉指针事件：一个看不见却点得中的 Stop 会在用户点时长时停掉 run。
 */
function WorkflowRunStopButton({
  workId,
  onCancel,
}: {
  workId: string;
  onCancel: (workId: string) => void;
}) {
  const { intl } = useNibiIntl();
  return (
    <Button
      type="button"
      variant="ghost"
      size="sm"
      data-testid={testId(TID_V4_BACKGROUND_WORK_CANCEL, workId)}
      aria-label={intl.formatMessage({ id: "chat.toolCall.workflow.run.cancel" })}
      onClick={(event) => {
        event.stopPropagation();
        onCancel(workId);
      }}
      className={cn(
        "pointer-events-none absolute right-1.5 top-1.5 z-[2] h-7 gap-1 bg-menu-hover px-2 text-ui-sm text-foreground opacity-0 transition-opacity",
        "hover:bg-[image:linear-gradient(var(--color-hover),var(--color-hover))]",
        "group-hover/wf-run:pointer-events-auto group-hover/wf-run:opacity-100 group-focus-within/wf-run:pointer-events-auto group-focus-within/wf-run:opacity-100",
        "[@media(hover:none)]:pointer-events-auto [@media(hover:none)]:static [@media(hover:none)]:size-9 [@media(hover:none)]:bg-transparent [@media(hover:none)]:p-0 [@media(hover:none)]:text-foreground-subtle [@media(hover:none)]:opacity-100",
      )}
    >
      <SquareIcon aria-hidden className="size-2.5 fill-current [@media(hover:none)]:size-3" />
      <span className="[@media(hover:none)]:sr-only">
        {intl.formatMessage({ id: "chat.statusPanel.runningStop" })}
      </span>
    </Button>
  );
}

/**
 * 一条 run 两行定高（56px）：第一行 名字 + 时长，第二行 侧栏同款轨道 + 「在做什么」的词。
 * 字段三簇逐簇独立缺席（见 `ConversationStatusPanelWorkflowRun`）：
 * - 无 `status`：偏斜降级行（旧 CLI），只剩第一行——不知道状态就不画灯、不说词；
 * - 无 `startedAt`：没有配对的后台任务，没有时长；pending 也不报时长；
 * - 无 `workId` / 不可取消：没有 Stop，时长常驻。
 */
function WorkflowRunRow({
  now,
  onCancelBackgroundWork,
  onOpenWorkflowRun,
  run,
}: {
  now: number;
  onCancelBackgroundWork?: (workId: string) => void;
  onOpenWorkflowRun?: (target: ConversationStatusPanelWorkflowRunTarget) => void;
  run: ConversationStatusPanelWorkflowRun;
}) {
  const { intl } = useNibiIntl();
  // 行 → 打开意图的换算与详情浮层共用（模型层 workflowRunOpenTarget）。
  const openTarget = onOpenWorkflowRun ? workflowRunOpenTarget(run) : null;
  const name = workflowRunDisplayName(run);
  const displayName = name ?? intl.formatMessage({ id: "chat.toolCall.workflow.fallbackName" });
  const words = workflowRunWords(run);
  const wordsText = words ? formatWorkflowRunWords(words, intl.formatMessage) : null;
  const elapsed =
    run.startedAt === undefined || run.status === "pending"
      ? null
      : formatWorkflowRunElapsed(now - run.startedAt, intl.formatMessage);
  const canStop = Boolean(run.workId && run.cancellable !== false && onCancelBackgroundWork);
  const statusWord = run.status
    ? intl.formatMessage({ id: `chat.toolCall.workflow.run.status.${run.status}` })
    : null;
  const openLabel = [
    intl.formatMessage({ id: "chat.toolCall.workflow.openRunDetails" }),
    displayName,
    statusWord,
    wordsText === statusWord ? null : wordsText,
  ]
    .filter(Boolean)
    .join(" · ");
  const phases = run.phases ?? [];

  return (
    <li
      data-testid={run.workId ? testId(TID_V4_BACKGROUND_WORK_ITEM, run.workId) : undefined}
      data-background-task-kind="workflow"
      data-workflow-run-id={run.runId}
      data-work-id={run.workId}
      data-work-status={run.status}
      className={cn(
        "group/wf-run relative grid min-w-0 grid-cols-[1rem_minmax(0,1fr)] items-center gap-x-2 rounded-lg p-2 hover:bg-[var(--color-hover)]",
        canStop && "[@media(hover:none)]:grid-cols-[1rem_minmax(0,1fr)_2rem]",
        openTarget && "cursor-pointer",
      )}
    >
      {openTarget ? (
        // 行里还有 Stop 这个嵌套交互，整行 button 会套出嵌套按钮：透明同级按钮承接「打开详情页」，
        // Stop 保持独立交互层并阻止冒泡（与 Agent 行同款）。
        <button
          type="button"
          data-workflow-run-details-trigger="true"
          data-workflow-run-id={run.runId}
          aria-label={openLabel}
          title={displayName}
          onClick={() => onOpenWorkflowRun?.(openTarget)}
          className="absolute inset-0 z-0 rounded-lg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[var(--color-input-border-focused)]"
        />
      ) : null}
      <Workflow className="pointer-events-none relative z-[1] mt-0.5 size-4 shrink-0 self-start text-foreground-subtle" />
      <div className="pointer-events-none relative z-[1] flex min-w-0 flex-col gap-0.5">
        <div
          data-workflow-island-line="name"
          className="flex h-5 min-w-0 items-baseline gap-2 leading-5"
        >
          <span
            className={cn(
              "min-w-0 flex-1 truncate text-ui-base",
              name ? "text-foreground" : "text-foreground-subtle",
            )}
          >
            {displayName}
          </span>
          {elapsed ? (
            <span
              data-workflow-run-elapsed="true"
              className={cn(
                "shrink-0 text-ui-sm tabular-nums text-foreground-subtle transition-opacity",
                canStop &&
                  "group-hover/wf-run:opacity-0 [@media(hover:hover)]:group-focus-within/wf-run:opacity-0",
                // 触屏：Stop 占了第三列，时长挪到第二行末尾（没有第二行时留在这里）。
                canStop && wordsText && "[@media(hover:none)]:hidden",
              )}
            >
              {elapsed}
            </span>
          ) : null}
        </div>
        {words && wordsText ? (
          <div
            data-workflow-island-line="phase"
            className="flex h-4.5 min-w-0 items-center gap-1.5 text-ui-sm text-foreground-subtle"
          >
            {words.kind === "phases" ? (
              <WorkflowRunRail rail={foldWorkflowRunRail(phases)} intl={intl} />
            ) : (
              <WorkflowRunLamp status={run.status === "pending" ? "pending" : "running"} />
            )}
            <span className="min-w-0 flex-1 truncate">{wordsText}</span>
            {elapsed && canStop ? (
              <span
                aria-hidden="true"
                className="hidden shrink-0 tabular-nums [@media(hover:none)]:inline"
              >
                {elapsed}
              </span>
            ) : null}
          </div>
        ) : null}
      </div>
      {canStop && run.workId && onCancelBackgroundWork ? (
        <WorkflowRunStopButton workId={run.workId} onCancel={onCancelBackgroundWork} />
      ) : null}
    </li>
  );
}

/** 独立 Subagent 行：头像 + 标题 + 时长/停滞/停止；透明按钮承接「打开子会话详情」。 */
function RunningSubagentRow({
  now,
  onCancelBackgroundWork,
  onOpenSubagentSession,
  parentSessionId,
  rootSessionId,
  subagent,
}: {
  now: number;
  onCancelBackgroundWork?: (workId: string) => void;
  onOpenSubagentSession?: (request: OpenSubagentSideTabRequest) => void;
  parentSessionId?: string;
  rootSessionId?: string;
  subagent: ConversationStatusPanelRunningSubagent;
}) {
  const { intl } = useNibiIntl();
  const presentation = useToolPresentationCapabilities();
  const configuredColor = presentation.agentColor?.(subagent.subagentType);
  const request = buildRunningSubagentOpenRequest({
    parentSessionId,
    rootSessionId,
    subagent,
  });
  const canOpenSubagentSession = Boolean(request && onOpenSubagentSession);
  // parked：后台子代理这一轮已结束，在等它自己的后台工作；仍在运行、可停止，用等待表情和状态文字区分。
  const parked = subagent.parked === true;

  return (
    <li
      data-testid={
        subagent.controlWorkId
          ? testId(TID_V4_BACKGROUND_WORK_ITEM, subagent.controlWorkId)
          : undefined
      }
      data-background-task-kind="agent"
      data-child-session-id={subagent.childSessionId}
      data-work-id={subagent.controlWorkId}
      data-work-status="running"
      data-work-stalled={subagent.stalled === true ? "true" : undefined}
      data-subagent-status={parked ? "parked" : subagent.status}
      className={cn(
        "group relative flex min-w-0 items-start gap-2 rounded-lg px-2 py-2 hover:bg-[var(--color-hover)]",
        canOpenSubagentSession && "cursor-pointer",
      )}
    >
      {canOpenSubagentSession ? (
        // Agent 行同时包含“打开详情”和 Stop，不能用整行 button 包住
        // Stop 形成嵌套按钮。透明同级按钮承接详情，Stop 保持独立交互层且阻止冒泡。
        <button
          type="button"
          data-running-subagent-session-trigger="true"
          data-child-session-id={subagent.childSessionId}
          aria-label={intl.formatMessage({
            id: "chat.summaryPanel.openRunningSubagentSession",
          })}
          onClick={() => request && onOpenSubagentSession?.(request)}
          className="absolute inset-0 z-0 rounded-lg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[var(--color-input-border-focused)]"
        />
      ) : null}
      {/* 与 Progress 共用 14px 图标列；覆盖头像最小尺寸，并按标题首行居中。 */}
      <span className="pointer-events-none relative z-[1] flex h-5 w-3.5 shrink-0 items-center justify-center">
        <WorkflowAgentFace
          avatarIndex={undefined}
          name={subagent.subagentType}
          status={parked ? undefined : "running"}
          color={configuredColor ? SUBAGENT_WORKFLOW_COLOR[configuredColor] : undefined}
          className="size-3.5 min-h-3.5! min-w-3.5!"
        />
      </span>
      <div className="pointer-events-none relative z-[1] flex min-w-0 flex-1 flex-col gap-1.5">
        <span className="line-clamp-2 break-words [overflow-wrap:anywhere] text-ui-base leading-5 text-foreground">
          {subagent.title}
        </span>
        <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-ui-base">
          <span className="text-ui-base tabular-nums text-foreground-subtle">
            {formatBackgroundTaskElapsedLabel(
              Math.max(0, now - (subagent.startedAt ?? now)),
              intl.formatMessage,
            )}
          </span>
          {parked ? (
            <span
              data-testid="v4-running-subagent-parked"
              className="text-foreground-subtle"
            >
              {intl.formatMessage({ id: "subagentDirectory.status.parked" })}
            </span>
          ) : null}
          {/* 停滞指示（内核无进展提醒已送达、此后没有新进展）：与既有通知行同一枚沙漏
              视觉语言，只描述事实不引导停止；停止走既有取消入口，不另加第二套语义。 */}
          {subagent.stalled === true ? (
            <span
              data-testid="background-work-stalled"
              className="flex min-w-0 items-center gap-1 text-foreground-subtle"
            >
              <HourglassIcon className="size-3.5 shrink-0" aria-hidden />
              {intl.formatMessage({ id: "chat.statusPanel.backgroundWork.stalled" })}
            </span>
          ) : null}
          {subagent.controlWorkId && subagent.cancellable !== false ? (
            <RunningWorkCancelButton
              workId={subagent.controlWorkId}
              onCancel={onCancelBackgroundWork}
            />
          ) : null}
        </span>
      </div>
    </li>
  );
}

/** 本轮已结束的 Bash 结果行：终态词与耗时收尾，不带停止入口（已无可停的东西）。 */
function EndedBashWorkRow({
  work,
}: {
  work: BackgroundWorkSummary;
}) {
  const { intl } = useNibiIntl();
  const statusWord = work.status === "resultPending"
    ? intl.formatMessage({ id: "chat.capsule.activity.completed" })
    : work.status === "failed"
      ? intl.formatMessage({ id: "chat.capsule.activity.failed" })
      : intl.formatMessage({ id: "chat.capsule.activity.stopped" });
  return (
    <li
      data-testid={testId(TID_V4_BACKGROUND_WORK_ITEM, work.workId)}
      data-background-task-kind={work.kind}
      data-work-id={work.workId}
      data-work-status={work.status}
      className="flex min-w-0 items-start gap-2 rounded-lg px-2 py-2"
    >
      <SquareTerminalIcon className="mt-0.5 size-4 shrink-0 text-foreground-subtle" />
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <p className="line-clamp-2 break-words [overflow-wrap:anywhere] text-ui-base leading-5 text-foreground">{work.title}</p>
        <div className="flex min-w-0 flex-wrap items-center gap-x-2 text-ui-base">
          <span
            className={cn(
              "shrink-0",
              work.status === "failed" ? "text-destructive" : "text-foreground-subtle",
            )}
          >
            {statusWord}
          </span>
          {work.endedAt !== undefined ? (
            <span className="shrink-0 tabular-nums text-foreground-subtle">
              {formatBackgroundTaskElapsedLabel(
                Math.max(0, work.endedAt - work.startedAt),
                intl.formatMessage,
              )}
            </span>
          ) : null}
        </div>
      </div>
    </li>
  );
}

/** 本轮已结束的 workflow run 结果行：状态词收尾，详情仍走历史目录。 */
function EndedWorkflowRunRow({
  modelTitle,
  run,
}: {
  modelTitle?: string;
  run: WorkflowRunState;
}) {
  const { intl } = useNibiIntl();
  const statusWord = intl.formatMessage({
    id: `chat.toolCall.workflow.run.status.${run.status}`,
  });
  // 修复原因：不把内部 toolCallId 暴露给用户；优先显示联接到的人类可读标题，缺失时走通用工作流名称。
  const name = modelTitle ?? intl.formatMessage({ id: "chat.toolCall.workflow.fallbackName" });
  return (
    <li
      data-workflow-run-id={run.runId}
      data-work-status={run.status}
      className="flex min-w-0 items-start gap-2 rounded-lg px-2 py-2"
    >
      <Workflow className="mt-0.5 size-4 shrink-0 text-foreground-subtle" />
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <p className="line-clamp-2 break-words [overflow-wrap:anywhere] text-ui-base leading-5 text-foreground">{name}</p>
        <span
          className={cn(
            "text-ui-base",
            run.status === "errored" ? "text-destructive" : "text-foreground-subtle",
          )}
        >
          {statusWord}
        </span>
      </div>
    </li>
  );
}

/**
 * 「已结束的 X · N ›」页脚行：通往历史目录页的入口。
 *
 * `count <= 0` 或缺回调即整行缺席：一个点了没反应的入口比没有入口更糟。
 */
function EndedDirectoryRow({
  count,
  icon,
  label,
  onOpen,
  separated,
  testId: directoryTestId,
}: {
  count: number;
  icon: ReactNode;
  label: string;
  onOpen?: () => void;
  separated: boolean;
  testId?: string;
}) {
  if (count <= 0 || !onOpen) return null;
  return (
    <div className={cn(separated && "border-t border-border/50 pt-2")}>
      <button
        type="button"
        data-testid={directoryTestId}
        className="flex w-full items-center gap-2 rounded-lg px-2 py-2 text-left text-ui-base text-foreground hover:bg-[var(--color-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[var(--color-input-border-focused)]"
        onClick={onOpen}
      >
        {icon}
        <span>{label}</span>
        <span className="ml-auto text-foreground-subtle">{count}</span>
        <ChevronRightIcon className="size-4 text-foreground-subtle" />
      </button>
    </div>
  );
}

function PlanStatusIcon({ status }: { status: PlanState["items"][number]["status"] }) {
  if (status === "completed") {
    return (
      <CheckCircle2Icon
        aria-hidden
        className="mt-0.5 size-3.5 shrink-0 text-success"
      />
    );
  }
  if (status === "inProgress") {
    return (
      <ArrowRightIcon
        aria-hidden
        className="mt-0.5 size-3.5 shrink-0 text-primary"
      />
    );
  }
  return (
    <CircleIcon
      aria-hidden
      className="mt-0.5 size-3.5 shrink-0 text-foreground-subtlest"
    />
  );
}

function PlanStatusItemRows({ items }: { items: PlanState["items"] }) {
  return items.map((item) => (
    <li
      key={item.id}
      data-plan-status={item.status}
      className={cn(
        "flex min-h-8 items-start gap-2 rounded-lg px-2 py-1.5 text-ui-base hover:bg-[var(--color-hover)]",
        item.status === "inProgress" && "bg-primary/6 font-medium",
      )}
    >
      <PlanStatusIcon status={item.status} />
        <span
          title={item.content}
          className={cn(
            "line-clamp-2 min-w-0 flex-1 break-words leading-5",
            item.status === "completed"
              ? "text-foreground-subtlest/75 line-through decoration-foreground-subtlest/45"
              : "text-foreground",
          )}
        >
        {item.content}
      </span>
    </li>
  ));
}

/** Git 详情：查看全部变更、分支切换、提交／推送，全部复用既有宿主能力。 */
function GitStatusDetails({
  activeTaskChangeSummary,
  gitSummary,
  gitWorktreeReviewSourceId,
  model,
  onOpenGitReview,
  onRefreshGit,
  sessionId,
  workspaceIdentity,
  workspacePath,
}: {
  activeTaskChangeSummary?: NibiTaskChangeSummary | null;
  gitSummary: GitRepositorySummary | null | undefined;
  gitWorktreeReviewSourceId?: GitChangeSourceId | null;
  model: ConversationStatusPanelModel;
  onOpenGitReview?: (sourceId?: GitChangeSourceId) => void;
  onRefreshGit?: () => void;
  /** 分支弹窗按会话隔离（上游 scopeKey 的 session 维度）；草稿等无会话面不传。 */
  sessionId?: string;
  workspaceIdentity?: string;
  workspacePath: string;
}) {
  const { intl } = useNibiIntl();
  const git = model.git;
  if (!git || !gitSummary || !onRefreshGit) {
    return null;
  }
  const canOpenReview = Boolean(onOpenGitReview && gitSummary.isRepository);

  return (
    <div className="space-y-0">
      <StatusPopoverHeader title={intl.formatMessage({ id: "chat.capsule.header.git" })} />
      <button
        type="button"
        disabled={!canOpenReview}
        className={cn(
          "flex h-8 w-full min-w-0 items-center gap-2 rounded-lg px-2 text-left text-ui-base text-foreground transition-colors",
          canOpenReview
            ? "hover:bg-[var(--color-hover)] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--color-input-border-focused)]"
            : "cursor-default opacity-50",
        )}
        onClick={() => {
          onOpenGitReview?.(gitWorktreeReviewSourceId ?? undefined);
        }}
      >
        <FileDiffIcon className="size-4 shrink-0 text-foreground" />
        <span className="min-w-0 flex-1 truncate">
          {intl.formatMessage({ id: "chat.statusPanel.changes" })}
        </span>
        <span className="shrink-0 font-mono tabular-nums">
          <span
            className="text-diff-added"
            title={intl.formatMessage({ id: "chat.capsule.diffAdded" }, { count: git.added })}
          >
            +{git.added}
          </span>{" "}
          <span
            className="text-diff-removed"
            title={intl.formatMessage({ id: "chat.capsule.diffRemoved" }, { count: git.removed })}
          >
            -{git.removed}
          </span>
        </span>
      </button>
      <GitBranchSwitcher
        workspacePath={workspacePath}
        scopeKey={sessionId}
        gitSummary={gitSummary}
        dirtyFileCount={git.dirtyFileCount}
        onRefreshGit={onRefreshGit}
        className="w-full px-0 pt-0"
        triggerClassName="flex h-8 w-full min-w-0 justify-start gap-2 rounded-lg px-2 text-left text-ui-base text-foreground hover:bg-[var(--color-hover)] hover:text-foreground [&>span]:!max-w-none [&>span]:flex-1 [&_svg:first-child]:text-foreground"
        popoverClassName="w-72 max-w-[calc(100vw-2rem)]"
        branchListClassName="max-h-56"
        // 胶囊浮层固定向上展开；内层分支弹窗跟随同一方向，避免向下弹进输入框。
        popoverSide="top"
        showFooterActions
      />
      <Suspense fallback={null}>
        <LazyGitActionMenu
          workspacePath={workspacePath}
          workspaceIdentity={workspaceIdentity}
          gitSummary={gitSummary}
          activeTaskChangeSummary={activeTaskChangeSummary ?? null}
          onRefreshGit={onRefreshGit}
          triggerLayout="status-row"
          className="w-full"
        />
      </Suspense>
    </div>
  );
}

/** Goal 详情：完整目标正文打头，一行「已运行 {duration}」+ 编辑／暂停／恢复，下方既有轮次记录。 */
function GoalStatusDetails({
  model,
  onEditGoal,
  onPauseGoal,
  onResumeGoal,
}: {
  model: ConversationStatusPanelModel;
  onEditGoal?: () => void;
  onPauseGoal?: () => void;
  onResumeGoal?: () => void;
}) {
  const { intl } = useNibiIntl();
  const shared = useContext(StatusCapsuleContext);
  const [expandedForObjective, setExpandedForObjective] = useState<string | null>(null);
  const goal = model.goal;
  const isPausable =
    goal?.status === "active" || goal?.status === "verifying" || goal?.status === "notSatisfied";
  const isPaused = goal?.status === "paused";
  const isDone = goal?.status === "verified";
  const iterationRows = useMemo(
    () => (goal ? buildConversationGoalIterationSummaries(goal) : []),
    [goal],
  );
  // 用时秒针只看「有没有在跑」这一个布尔。effect 不能以整个 goal 对象为依赖：
  // 每个 goal 事件都同步 setNow 并重建 interval——落在投影帧的同步提交里，给 React 的嵌套更新计数
  // 记一笔（与工作流卡 React #185 崩溃同形）。
  const now = useNowTicker(isPausable && goal?.activeRunStartedAtMs != null);

  if (!goal) return null;

  const elapsed = formatDurationUnits(
    getConversationGoalElapsedSeconds(goal, now),
    intl.formatMessage,
  );
  const control = isPausable ? (
    <ControlHintTooltip title={intl.formatMessage({ id: "chat.target.pause" })}>
      <Button
        type="button"
        variant="ghost"
        size="icon-sm"
        className="size-7 shrink-0 [@media(hover:none)]:size-9"
        data-goal-action="pause"
        disabled={!onPauseGoal}
        aria-label={intl.formatMessage({ id: "chat.target.pause" })}
        onClick={onPauseGoal}
      >
        <PauseIcon className="size-3.5" />
      </Button>
    </ControlHintTooltip>
  ) : isPaused ? (
    <ControlHintTooltip title={intl.formatMessage({ id: "chat.target.resume" })}>
      <Button
        type="button"
        variant="ghost"
        size="icon-sm"
        className="size-7 shrink-0 [@media(hover:none)]:size-9"
        data-goal-action="resume"
        disabled={!onResumeGoal}
        aria-label={intl.formatMessage({ id: "chat.target.resume" })}
        onClick={onResumeGoal}
      >
        <PlayIcon className="size-3.5" />
      </Button>
    </ControlHintTooltip>
  ) : isDone ? (
    <CircleCheckBigIcon
      aria-label={intl.formatMessage({ id: "chat.goalVerification.complete" })}
      className="size-4 shrink-0 text-success"
    />
  ) : null;

  const canExpandObjective = goal.objective.trim().length > 110 || goal.objective.includes("\n");
  const objectiveExpanded = expandedForObjective === goal.objective;
  const completedIterationCount = iterationRows.filter((row) => row.completed).length;

  return (
    <div className="flex min-w-0 flex-col gap-1">
      <StatusPopoverHeader
        title={intl.formatMessage({ id: "chat.capsule.header.goal" })}
        right={
          iterationRows.length > 0
            ? `${completedIterationCount}/${iterationRows.length}`
            : undefined
        }
      />
      {/* 完整目标正文打头；短标题只活在胶囊上，浮层里不再重复；超长正文可按需展开阅读。 */}
      <p
        data-goal-objective={goal.objective}
        className={cn(
          "min-w-0 break-words px-2 py-1 text-ui-base leading-5 text-foreground",
          !objectiveExpanded && "line-clamp-3",
        )}
      >
        {goal.objective}
      </p>
      {canExpandObjective ? (
        <button
          type="button"
          data-goal-objective-toggle=""
          className="ml-0.5 inline-flex self-start items-center gap-1 rounded-md px-1.5 py-0.5 text-ui-xs font-medium text-foreground-subtle transition-colors hover:bg-[var(--color-hover)] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--color-input-border-focused)]"
          onClick={() =>
            setExpandedForObjective((current) =>
              current === goal.objective ? null : goal.objective,
            )
          }
        >
          <span>
            {intl.formatMessage({
              id: objectiveExpanded
                ? "chat.capsule.goal.collapseObjective"
                : "chat.capsule.goal.expandObjective",
            })}
          </span>
          <ChevronUpIcon
            aria-hidden="true"
            className={cn("size-3 transition-transform", !objectiveExpanded && "rotate-180")}
          />
        </button>
      ) : null}
      <div className="flex min-w-0 items-center gap-1.5 px-2 pb-1">
        <span
          className="shrink-0 text-ui-sm tabular-nums text-foreground-subtle"
          data-goal-elapsed-seconds={getConversationGoalElapsedSeconds(goal, now)}
        >
          {intl.formatMessage({ id: "chat.capsule.goalElapsed" }, { duration: elapsed })}
        </span>
        <span className="ml-auto flex shrink-0 items-center gap-0.5">
          {onEditGoal ? (
            <ControlHintTooltip title={intl.formatMessage({ id: "chat.capsule.goal.edit" })}>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                className="size-7 shrink-0 [@media(hover:none)]:size-9"
                data-goal-action="edit"
                aria-label={intl.formatMessage({ id: "chat.capsule.goal.edit" })}
                onClick={() => {
                  // 修复原因：与队列消息编辑风格统一，先关闭浮层再拉起主输入框 editBar 编辑目标。
                  shared?.setOpen(null);
                  onEditGoal();
                }}
              >
                <PencilIcon className="size-3.5" />
              </Button>
            </ControlHintTooltip>
          ) : null}
          {control}
        </span>
      </div>
      {iterationRows.length > 0 ? (
        <ul className="min-w-0 space-y-0">
          {iterationRows.map((row) => {
            const title =
              row.title ??
              intl.formatMessage(
                { id: "chat.summaryPanel.goalIterationValue" },
                { count: String(row.iteration) },
              );
            return (
              <li
                key={row.iteration}
                data-goal-iteration={row.iteration}
                data-goal-iteration-completed={row.completed}
                data-goal-verification-outcome={row.verificationOutcome ?? undefined}
                className="flex min-w-0 cursor-default items-start gap-2 rounded-lg px-2 py-2 hover:bg-[var(--color-hover)]"
                title={title}
              >
                {row.completed ? (
                  <span className="flex size-4 shrink-0 items-center justify-center rounded-full border border-success text-ui-xs tabular-nums text-success">
                    {row.iteration}
                  </span>
                ) : (
                  <GoalIcon className="size-4 shrink-0 text-foreground-subtle" />
                )}
                <p className="line-clamp-3 min-w-0 flex-1 text-ui-base leading-4 text-foreground">
                  {title}
                </p>
                {row.totalCount > 0 ? (
                  <span className="shrink-0 text-ui-sm tabular-nums text-foreground-subtle">
                    {row.completedCount}/{row.totalCount}
                  </span>
                ) : null}
              </li>
            );
          })}
        </ul>
      ) : null}
    </div>
  );
}

function ConversationStatusPanelImpl({
  workspacePath,
  workspaceIdentity,
  latestFileChanges,
  fileChangesContext,
  gitSummary,
  gitDirtyFileCount = 0,
  gitWorktreeReviewSourceId,
  gitWorktreeChangeSummary,
  activeTaskChangeSummary,
  goal,
  plan,
  backgroundWorks = EMPTY_BACKGROUND_WORKS,
  completedActivityCount,
  activitySummaryDismissed,
  runningSubagents = EMPTY_RUNNING_SUBAGENTS,
  workflowRuns = EMPTY_WORKFLOW_RUNS,
  endedWorkflowRunCount = 0,
  endedSubagentCount = 0,
  rootSessionId,
  parentSessionId,
  onRefreshGit,
  onOpenGitReview,
  onEditGoal,
  onPauseGoal,
  onResumeGoal,
  onOpenBackgroundBash,
  onCancelBackgroundWork,
  onOpenSubagentSession,
  onOpenSubagentDirectory,
  onOpenWorkflowRun,
  onOpenWorkflowRunDirectory,
}: ConversationStatusPanelProps) {
  const { intl } = useNibiIntl();
  const isOfficeMode = useIsOfficeMode();
  // actor.sessionId 是协议中的归属事实；没有关联的旧数据不猜测、不隐藏。
  const workflowChildren = useMemo(
    () => collectWorkflowChildSessionIds(workflowRuns),
    [workflowRuns],
  );
  const model = useMemo(
    () =>
      buildConversationStatusPanelModel({
        isOfficeMode,
        gitSummary,
        gitDirtyFileCount,
        gitWorktreeChangeSummary,
        goal,
        plan,
        backgroundWorks,
        // Workflow 内部子代理在所属 run 的行里看，不重复占独立 Subagent 的位置。
        runningSubagents: runningSubagents.filter(
          (agent) => !workflowChildren.has(agent.childSessionId),
        ),
        workflowRuns,
      }),
    [
      isOfficeMode,
      backgroundWorks,
      gitDirtyFileCount,
      gitSummary,
      gitWorktreeChangeSummary,
      goal,
      plan,
      runningSubagents,
      workflowChildren,
      workflowRuns,
      workspacePath,
    ],
  );
  const activity = useMemo(
    () =>
      buildActivityCapsuleSummary({
        model,
        backgroundWorks,
        workflowRuns,
        completedActivityCount,
        activitySummaryDismissed,
      }),
    [
      activitySummaryDismissed,
      backgroundWorks,
      completedActivityCount,
      model,
      workflowRuns,
    ],
  );

  // 子会话标签切换只隐藏不卸载，Portal 锚点可能先走一步；导航类操作先把浮层关掉再走既有回调。
  // 原地操作（暂停、恢复、停止）不关浮层——那不是导航。
  const capsuleContext = useContext(StatusCapsuleContext);
  const closeOnNavigate = <Args extends unknown[]>(action: ((...args: Args) => void) | undefined) =>
    action
      ? (...args: Args) => {
          capsuleContext?.setOpen(null);
          action(...args);
        }
      : undefined;
  const navigateToGitReview = closeOnNavigate(onOpenGitReview);
  const navigateToBackgroundBash = closeOnNavigate(onOpenBackgroundBash);
  const navigateToSubagentSession = closeOnNavigate(onOpenSubagentSession);
  const navigateToSubagentDirectory = closeOnNavigate(onOpenSubagentDirectory);
  const navigateToWorkflowRun = closeOnNavigate(onOpenWorkflowRun);
  const navigateToWorkflowRunDirectory = closeOnNavigate(onOpenWorkflowRunDirectory);

  // ── Goal 胶囊 ───────────────────────────────────────────────────────────────
  const goalTitle = goal ? goal.summaryTitle?.trim() || goal.objective.trim() || null : null;
  const goalStatus = goal?.status ?? null;
  const goalIsActive = goalStatus === "active";
  const now = useNowTicker(goalIsActive && goal?.activeRunStartedAtMs != null);
  const goalStatusWord =
    goalStatus === "verifying"
      ? intl.formatMessage({ id: "chat.capsule.goal.verifying" })
      : goalStatus === "paused"
        ? intl.formatMessage({ id: "chat.capsule.goal.paused" })
        : goalStatus === "notSatisfied"
          ? intl.formatMessage({ id: "chat.capsule.goal.notSatisfied" })
          : goalStatus === "failed"
            ? intl.formatMessage({ id: "chat.capsule.goal.failed" })
            : null;
  const goalElapsedSeconds = goal ? getConversationGoalElapsedSeconds(goal, now) : 0;
  const goalDetailLabel = goalIsActive
    ? formatDurationUnits(goalElapsedSeconds, intl.formatMessage)
    : goalStatus === "verified"
      ? intl.formatMessage({ id: "chat.goalVerification.complete" })
      : goalStatusWord ?? undefined;
  const goalFullObjective = goal?.objective.trim() ?? "";
  const goalTooltip =
    goalTitle && goalFullObjective && goalFullObjective !== goalTitle
      ? `${goalTitle} — ${goalFullObjective}`
      : goalTitle ?? undefined;
  const goalTone = goalIsActive
    ? "active"
    : goalStatus === "verified"
      ? "verified"
      : goalStatus === "paused" || goalStatus === "notSatisfied"
        ? "warning"
        : goalStatus === "failed"
          ? "destructive"
          : undefined;
  const goalCapsule =
    goal && goalTitle ? (
      <StatusCapsule
        id="goal"
        tone={goalTone}
        accessibleDetail={goalDetailLabel}
        tooltip={goalTooltip}
        icon={
          goalStatus === "verified" ? (
            <CircleCheckBigIcon className="size-4 text-success" />
          ) : (
            <GoalIcon className="size-4" />
          )
        }
        label={goalTitle}
        secondary={
          goalIsActive ? (
            <span data-goal-elapsed-seconds={goalElapsedSeconds}>
              {formatDurationUnits(goalElapsedSeconds, intl.formatMessage)}
            </span>
          ) : goalStatus === "verified" ? (
            // verified 只显示与面板一致的绿色完成图标（图标槽已带），不再补「已完成」文字。
            null
          ) : (
            goalStatusWord
          )
        }
      >
        <GoalStatusDetails
          model={model}
          onEditGoal={onEditGoal}
          onPauseGoal={onPauseGoal}
          onResumeGoal={onResumeGoal}
        />
      </StatusCapsule>
    ) : null;

  // ── Todo 胶囊 ───────────────────────────────────────────────────────────────
  const todo = model.plan;
  const todoHasInProgress = todo?.displayItems.some((item) => item.status === "inProgress") ?? false;
  const todoIsAllCompleted = Boolean(
    todo && todo.totalCount > 0 && todo.completedCount >= todo.totalCount,
  );
  // 修复原因：部分完成且当前无执行项时不再误标「已完成」，改按「全部完成 > 执行中 > 已推进 > 待处理」语义分层。
  const todoWord = todoIsAllCompleted
    ? intl.formatMessage({ id: "chat.capsule.todo.completed" })
    : todoHasInProgress
      ? intl.formatMessage({ id: "chat.capsule.todo.running" })
      : todo && todo.completedCount > 0
        ? intl.formatMessage({ id: "chat.capsule.todo.partial" })
        : intl.formatMessage({ id: "chat.capsule.todo.pending" });
  const todoPercent =
    todo && todo.totalCount > 0 ? Math.round((todo.completedCount / todo.totalCount) * 100) : 0;
  const todoCapsule = todo ? (
    <StatusCapsule
      id="todo"
      tone={todoIsAllCompleted ? "verified" : todoHasInProgress ? "active" : undefined}
      accessibleDetail={`${todo.completedCount}/${todo.totalCount}`}
      tooltip={`${todoWord} (${todo.completedCount}/${todo.totalCount})`}
      icon={
        todoIsAllCompleted ? (
          <CheckCircle2Icon className="size-4 text-success" />
        ) : (
          <TodoProgressRingIcon
            active={todoHasInProgress}
            completed={todo.completedCount}
            total={todo.totalCount}
          />
        )
      }
      label={todoWord}
      secondary={
        <span>
          {todo.completedCount}/{todo.totalCount}
        </span>
      }
    >
      <StatusPopoverHeader
        title={intl.formatMessage({ id: "chat.capsule.header.todo" })}
        right={`${todoPercent}%`}
      />
      <div
        aria-hidden="true"
        className="mx-2 mb-2 mt-0.5 h-0.5 overflow-hidden rounded-full bg-border/60"
      >
        <div
          className={cn(
            "h-full rounded-full transition-[width] duration-200",
            todoIsAllCompleted ? "bg-success" : "bg-primary",
          )}
          style={{ width: `${Math.min(100, todoPercent)}%` }}
        />
      </div>
      {/* 浮层完整渲染权威清单（保持投影原序），取代旧面板的三项聚焦窗口。 */}
      <ul className="space-y-0 pb-1">
        <PlanStatusItemRows items={todo.displayItems} />
      </ul>
    </StatusCapsule>
  ) : null;

  // ── Git 胶囊 ────────────────────────────────────────────────────────────────
  const latestSummary = latestFileChanges?.fileChanges;
  const changesCapsule =
    latestSummary && latestSummary.files > 0 && fileChangesContext && latestFileChanges ? (
      <LatestChangesStatusCapsule
        header={latestFileChanges}
        context={fileChangesContext}
        onViewAllChanges={
          onOpenGitReview
            ? (closePopover) => {
                closePopover();
                onOpenGitReview("last-turn");
              }
            : undefined
        }
      />
    ) : null;
  const canRenderGit = Boolean(model.git && gitSummary && onRefreshGit);
  const gitLabel = model.git
    ? model.git.dirtyFileCount > 0
      ? intl.formatMessage(
          { id: "chat.capsule.files" },
          { count: String(model.git.dirtyFileCount) },
        )
      : intl.formatMessage({ id: "chat.statusPanel.changes" })
    : "";
  const gitCapsule =
    canRenderGit && model.git ? (
      <StatusCapsule
        id="git"
        accessibleDetail={`+${model.git.added} -${model.git.removed}`}
        tooltip={`${gitLabel} (+${model.git.added} / -${model.git.removed})`}
        icon={<FileDiffIcon className="size-4" />}
        label={gitLabel}
        secondary={
          <>
            {/* 颜色不是唯一状态说明：增删两数各自展示语义化的行数说明。 */}
            <span
              className="text-diff-added"
              title={intl.formatMessage({ id: "chat.capsule.diffAdded" }, { count: model.git.added })}
            >
              +{model.git.added}
            </span>
            <span
              className="text-diff-removed"
              title={intl.formatMessage(
                { id: "chat.capsule.diffRemoved" },
                { count: model.git.removed },
              )}
            >
              -{model.git.removed}
            </span>
          </>
        }
      >
        <GitStatusDetails
          model={model}
          gitSummary={gitSummary}
          gitWorktreeReviewSourceId={gitWorktreeReviewSourceId}
          workspacePath={workspacePath}
          workspaceIdentity={workspaceIdentity}
          sessionId={parentSessionId}
          activeTaskChangeSummary={activeTaskChangeSummary}
          onRefreshGit={onRefreshGit}
          onOpenGitReview={navigateToGitReview}
        />
      </StatusCapsule>
    ) : null;

  // ── Activity 胶囊 ───────────────────────────────────────────────────────────
  // 两类历史目录按各自已收起身份独立展示，与本轮结果共存；首次完成不提前显示目录。
  const hasSubagentDirectory = Boolean(
    activity.hasArchivedSubagents &&
      parentSessionId &&
      onOpenSubagentDirectory &&
      endedSubagentCount > 0,
  );
  const hasWorkflowDirectory = Boolean(
    activity.hasArchivedWorkflowRuns &&
      parentSessionId &&
      onOpenWorkflowRunDirectory &&
      endedWorkflowRunCount > 0,
  );
  const hasHistoryEntry = hasSubagentDirectory || hasWorkflowDirectory;
  const activityLabel =
    activity.result === "running"
      ? intl.formatMessage({ id: "chat.capsule.activity.running" })
      : activity.result === "stopped"
        ? intl.formatMessage({ id: "chat.capsule.activityLabel" })
        : activity.result === "failed"
          ? intl.formatMessage({ id: "chat.capsule.activity.failed" })
          : intl.formatMessage({ id: "chat.capsule.activity.completed" });
  // 数量只统计对应状态：运行数、失败数或完成数；完成数未知（null/旧 CLI 无成功项）不显示数字。
  const activityCount =
    activity.result === "running"
      ? activity.runningCount
      : activity.result === "failed"
        ? activity.failedCount
        : activity.completedCount;
  const activityNow = useSecondClock(activity.runningCount > 0);
  const activityTone =
    activity.result === "failed"
      ? "destructive"
      : activity.result === "running"
        ? "active"
        : activity.result === "completed"
          ? "idle"
          : undefined;
  const activityCapsule =
    activity.runningCount > 0 || activity.endedCount > 0 || hasHistoryEntry ? (
      <StatusCapsule
        id="activity"
        // 计数与实际渲染共用去重模型；已结束摘要不计入运行数。
        dataAttributes={{
          "data-background-bash-count": activity.runningBashWorks.length,
          "data-background-workflow-count": activity.runningWorkflowRuns.length,
          "data-background-subagent-count": activity.runningSubagentWorks.length,
          "data-background-total-count": activity.runningCount,
        }}
        icon={<MonitorActivityIcon className="size-4" />}
        label={activityLabel}
        accessibleDetail={typeof activityCount === "number" ? String(activityCount) : undefined}
        tooltip={
          typeof activityCount === "number" ? `${activityLabel} (${activityCount})` : activityLabel
        }
        secondary={
          typeof activityCount === "number" ? <span>{activityCount}</span> : null
        }
        tone={activityTone}
      >
        <StatusPopoverHeader title={intl.formatMessage({ id: "chat.capsule.header.activity" })} />
        {activity.runningCount > 0 ? (
          <p className="px-2 pb-1 pt-0.5 text-ui-xs font-medium text-foreground-subtle">
            {intl.formatMessage({ id: "chat.capsule.activity.sectionRunning" })}
          </p>
        ) : null}
        {activity.runningBashWorks.length > 0 ? (
          <ul className="space-y-0">
            {activity.runningBashWorks.map((work) => (
              <RunningStatusItem
                key={work.workId}
                work={work}
                now={activityNow}
                onOpenBackgroundBash={navigateToBackgroundBash}
                onCancelBackgroundWork={onCancelBackgroundWork}
              />
            ))}
          </ul>
        ) : null}
        {activity.runningWorkflowRuns.length > 0 ? (
          <ul
            className={cn(
              "space-y-0 pb-1",
              activity.runningBashWorks.length > 0 && "border-t border-border/50 pt-2",
            )}
          >
            {activity.runningWorkflowRuns.map((run) => (
              <WorkflowRunRow
                key={run.runId}
                run={run}
                now={activityNow}
                onCancelBackgroundWork={onCancelBackgroundWork}
                onOpenWorkflowRun={navigateToWorkflowRun}
              />
            ))}
          </ul>
        ) : null}
        {activity.runningSubagentWorks.length > 0 ? (
          <ul
            className={cn(
              "space-y-0 pb-1",
              activity.runningBashWorks.length + activity.runningWorkflowRuns.length > 0 &&
                "border-t border-border/50 pt-2",
            )}
          >
            {activity.runningSubagentWorks.map((subagent) => (
              <RunningSubagentRow
                key={subagent.childSessionId}
                subagent={subagent}
                now={activityNow}
                onCancelBackgroundWork={onCancelBackgroundWork}
                onOpenSubagentSession={navigateToSubagentSession}
                parentSessionId={parentSessionId}
                rootSessionId={rootSessionId}
              />
            ))}
          </ul>
        ) : null}
        {activity.endedCount > 0 ? (
          <div
            className={cn(
              "space-y-0 pb-1",
              activity.runningCount > 0 && "border-t border-border/50 pt-2",
            )}
          >
            <p className="px-2 pb-1 pt-0.5 text-ui-xs font-medium text-foreground-subtle">
              {intl.formatMessage({ id: "chat.capsule.activity.sectionEnded" })}
            </p>
            {activity.endedBashWorks.length > 0 ? (
              <ul className="space-y-0">
                {activity.endedBashWorks.map((work) => (
                  <EndedBashWorkRow key={work.workId} work={work} />
                ))}
              </ul>
            ) : null}
            {activity.endedWorkflowRuns.length > 0 ? (
              <ul
                className={cn(
                  "space-y-0",
                  activity.endedBashWorks.length > 0 && "mt-1 border-t border-border/50 pt-1",
                )}
              >
                {activity.endedWorkflowRuns.map((run) => (
                  <EndedWorkflowRunRow
                    key={run.runId}
                    run={run}
                    modelTitle={activity.endedWorkflowTitleByRunId[run.runId]}
                  />
                ))}
              </ul>
            ) : null}
          </div>
        ) : null}
        {hasHistoryEntry ? (
          <>
            <EndedDirectoryRow
              count={hasSubagentDirectory ? endedSubagentCount : 0}
              icon={<SubagentCollectionIcon className="size-4 min-h-4! min-w-4!" />}
              label={intl.formatMessage({ id: "chat.statusPanel.endedAgents" })}
              testId="activity-subagent-directory"
              separated={activity.runningCount + activity.endedCount > 0}
              onOpen={
                parentSessionId && navigateToSubagentDirectory
                  ? () =>
                      navigateToSubagentDirectory({
                        parentSessionId,
                        rootSessionId: rootSessionId ?? parentSessionId,
                      })
                  : undefined
              }
            />
            <EndedDirectoryRow
              count={hasWorkflowDirectory ? endedWorkflowRunCount : 0}
              icon={<Workflow className="size-4 shrink-0 text-foreground-subtle" />}
              label={intl.formatMessage({ id: "chat.statusPanel.endedWorkflows" })}
              separated={
                activity.runningCount + activity.endedCount > 0 || hasSubagentDirectory
              }
              testId="workflow-run-directory-trigger"
              onOpen={
                parentSessionId && navigateToWorkflowRunDirectory
                  ? () => navigateToWorkflowRunDirectory({ parentSessionId })
                  : undefined
              }
            />
          </>
        ) : null}
      </StatusCapsule>
    ) : null;

  // 固定顺序 Goal → Todo → Git → Activity；最近一轮文件变更优先占用 Git 胶囊，
  // 旧 snapshot 没有 latestFileChanges 时回退到工作区 Git 摘要。
  return (
    <>
      {goalCapsule}
      {todoCapsule}
      {changesCapsule ?? gitCapsule}
      {activityCapsule}
    </>
  );
}

function LatestChangesStatusCapsule({
  header,
  context,
  onViewAllChanges,
}: {
  header: NonNullable<ConversationSnapshot["latestFileChanges"]>;
  context: ConversationRowRenderContext;
  onViewAllChanges?: (closePopover: () => void) => void;
}) {
  const { intl } = useNibiIntl();
  const capsuleContext = useContext(StatusCapsuleContext);
  const fileSummary = header.fileChanges;
  if (!fileSummary || fileSummary.files <= 0) return null;
  const label = intl.formatMessage(
    {
      id:
        fileSummary.files === 1
          ? "chat.changeSummary.filesChanged.one"
          : "chat.changeSummary.filesChanged.other",
    },
    { count: String(fileSummary.files) },
  );
  const closePopover = () => capsuleContext?.setOpen(null);
  return (
    <StatusCapsule
      id="git"
      accessibleDetail={
        fileSummary.discontinuous
          ? label
          : `${label} +${fileSummary.additions} -${fileSummary.deletions}`
      }
      tooltip={
        fileSummary.discontinuous
          ? label
          : `${label} (+${fileSummary.additions} / -${fileSummary.deletions})`
      }
      icon={<FileDiffIcon className="size-4" />}
      label={label}
      secondary={
        fileSummary.discontinuous ? (
          intl.formatMessage({ id: "chat.changeSummary.separateEdits" })
        ) : (
          <>
            <span className="text-diff-added">+{fileSummary.additions}</span>
            <span className="text-diff-removed">−{fileSummary.deletions}</span>
          </>
        )
      }
    >
      <ConversationFileSummaryPanel
        variant="capsule"
        header={header}
        context={context}
        onViewAllChanges={
          onViewAllChanges ? () => onViewAllChanges(closePopover) : undefined
        }
      />
    </StatusCapsule>
  );
}

export const ConversationStatusPanel = memo(ConversationStatusPanelImpl);
