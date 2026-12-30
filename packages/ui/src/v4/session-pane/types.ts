import type { MutableRefObject, ReactNode } from "react";
import type {
  ConversationShareAccessMode,
  GitChangeSourceId,
  GitRepositorySummary,
  NibiProvider,
  NibiTaskChangeSummary,
  SessionCreateSource,
} from "@nibi/shared";
import type {
  AttachmentRef,
  CommandAck,
  CommandEnvelope,
  CommandType,
  ConversationRow,
  ConversationSnapshot,
  QueueItem,
} from "@nibi/shared/nibi-protocol-v4";
import type { AssistantPreviewCardsAutoOpenRequest } from "@/lib/assistantPreviewCards.js";
import type { CodeViewerSource } from "@/lib/codeViewer.js";
import type { SessionOpenTrigger } from "@/lib/sessionOpenArmsTelemetry.js";
import type { OpenAutomationsMain } from "@/lib/taskNavigationHistory.js";
import type {
  OpenBackgroundBashSideTabRequest,
  OpenScopedPlanDetailSideTabRequest,
  OpenScopedSubagentDirectorySideTabRequest,
  OpenScopedSubagentSideTabRequest,
  OpenScopedWorkflowActorSessionSideTabRequest,
  OpenScopedWorkflowArtifactSideTabRequest,
  OpenScopedWorkflowRunDirectorySideTabRequest,
  OpenScopedWorkflowRunSideTabRequest,
  OpenScopedWorkflowWorkspaceSideTabRequest,
  OpenSelectionSideChatRequest,
  SyncSubagentSessionTabsRequest,
} from "@/lib/workspaceSidePane.js";
import type { MessageFileLinkTarget } from "@/components/ai-elements/message.js";
import type { ComposerSubmissionConfig } from "@/v4/composer/composerSubmissionConfig.js";
import type { ConversationDropTargetController } from "@/v4/composer/conversationDropTarget.js";
import type { ComposerRestoreRequest } from "@/v4/ConversationComposer.js";
import type { PaneWorkspaceBadge } from "@/v4/ConversationHeader.js";
import type { ConversationTurnRenderUnit } from "@/v4/conversationTurnRenderUnits.js";
import type {
  ChatSearchResultHighlightRequest,
  ConversationFindMatchState,
} from "@/v4/legacyChatViewTypes.js";
import type { SessionLease } from "@/v4/sessionDataLayer.js";
import type { ConversationPromptTelemetrySeed } from "@/v4/telemetry/conversationTelemetrySupervisor.js";
import type { buildConversationShareItems } from "@/v4/conversationShareItems.js";

export const EMPTY_TIMELINE_ROWS: readonly ConversationRow[] = [];
export const EMPTY_TIMELINE_PENDING_GUIDES: readonly QueueItem[] = [];
export const EMPTY_SHARE_RENDER_UNITS: ConversationTurnRenderUnit[] = [];
export const EMPTY_SHARE_ITEMS: ReturnType<typeof buildConversationShareItems> = [];
export const EMPTY_SHARE_PRODUCT_TURN_IDS: string[] = [];
// memo 组件（状态面板/时间线）的数组/映射 prop 必须是稳定引用：`?? []` 每帧都会造新数组，
// 会在流式输出期间把所有下游 memo 全部击穿。
export const EMPTY_BACKGROUND_WORKS: [] = [];
export const EMPTY_WORKFLOW_RUNS: [] = [];

export const MOBILE_PLAN_INTERACTION_RECONCILE_DELAY_MS = 500;
export const MAX_CONVERSATION_FILE_CHANGES_CACHE_ENTRIES = 20;

export const EMPTY_SUBAGENT_PROJECTION: NonNullable<ConversationSnapshot["subagents"]> = {
  revision: 0,
  childSessionIds: [],
  running: [],
  endedTotal: 0,
};

/**
 * U36 队列编辑锁：新路径 = lockQueueItemEdit → composer 编辑 → editQueueItem → release。
 * 旧路径（deleteQueueItem 后撤回到 composer）保留一个发布周期，旗标置 false 可回退。
 */
export const ENABLE_QUEUE_EDIT_LOCK = true;

/**
 * U03：历史 user query / 队列项统一在底部 Composer 编辑。
 * 旧行内编辑器保留一个发布周期；旗标置 false 可回退到 `onInlineEdit` 路径。
 */
export const ENABLE_COMPOSER_EDIT_MODE = true;

export interface SessionPaneProps {
  paneId: string;
  sessionId: string | null;
  /** 低基数打开入口，由 pane 宿主提供；缺省仅用于兼容旧调用。 */
  openTrigger?: SessionOpenTrigger;
  rootSessionId?: string;
  /** subagent 右侧详情等观察视图：不显示 composer/input，也不发送行内编辑类命令。 */
  readOnly?: boolean;
  /** 观察视图的显式例外：允许文件摘要恢复 workspace，但不开放会话编辑能力。 */
  allowWorkspaceFileRewind?: boolean;
  /** 框选副屏：保留普通 composer/tools，但隐藏并禁止 edit/retry/fork/goal。 */
  selectionSideChat?: boolean;
  /** 主会话划词动作只投递到 Side Pane 当前激活的辅助 child。 */
  activeSelectionSideChatSessionId?: string | null;
  workspacePath: string;
  workspaceIdentity?: string;
  remoteSessionId?: string | null;
  /** Prompt 模板埋点当前仅覆盖 Desktop；Web / 手机远控保留 UI 行为但不触发该事件。 */
  isDesktop?: boolean;
  compactForRemoteControl?: boolean;
  provider?: NibiProvider;
  onSessionCreated?: (sessionId: string) => void;
  /** deleteSession：删除当前会话后回到 draft（shell 起新草稿）。 */
  onSessionDeleted?: () => void;
  /** 隐藏副屏的 child 已不存在时，由宿主移除对应 tab。 */
  onSelectionSideChatUnavailable?: () => void;
  /**
   * Focus 层：全局快捷键（Esc stop）与 add-to-chat 事件只路由到
   * focused pane。单 pane 消费者（V4ChatPane）缺省 true。
   */
  focused?: boolean;
  /** 右侧面板关闭时，主区 focused pane 可接收对话外的 Esc。 */
  allowEscapeStopOutsidePane?: boolean;
  /**
   * pane 是否真实可见。分屏的非 focused pane 仍传 true；forceMount 的隐藏侧栏 tab 传 false。
   * 只影响 foreground UI telemetry，不影响 live subscription 或后台 /event/report。
   */
  telemetryVisible?: boolean;
  /** 关闭本窗格（仅非 primary pane 下发；关 pane ≠ 停 session）。 */
  onClosePane?: () => void;
  /** 跨 workspace pane 的归属徽标（pane workspace ≠ shell 当前 workspace 时下发）。 */
  workspaceBadge?: PaneWorkspaceBadge;
  /**
   * 草稿态 composer 上方的 contextHeader（m5：workspace 切换菜单 + Git 分支）。
   * 由 app-shell 构造下发（依赖 workspaceTabs / 远程连接回调等壳层能力）；
   * 非 primary pane 不下发（workspace 切换是壳级动作）。
   */
  draftComposerHeader?: ReactNode;
  /** 主草稿把 drop controller 提给 app shell 的标题栏；其他 pane 只在自身 surface 消费。 */
  onDropTargetControllerChange?: (controller: ConversationDropTargetController | null) => void;
  gitSummary?: GitRepositorySummary | null;
  gitDirtyFileCount?: number;
  gitWorktreeReviewSourceId?: GitChangeSourceId | null;
  gitWorktreeChangeSummary?: { added: number; removed: number } | null;
  activeTaskChangeSummary?: NibiTaskChangeSummary | null;
  onRefreshGit?: () => void;
  onOpenGitReview?: (sourceId?: GitChangeSourceId) => void;
  onOpenBrowserUrl?: (url: string) => void;
  onOpenAutomationsMain?: OpenAutomationsMain;
  onOpenCodeViewer?: (source: CodeViewerSource) => void;
  onAutoOpenAssistantPptx?: (request: AssistantPreviewCardsAutoOpenRequest) => void;
  onOpenFileLink?: (target: MessageFileLinkTarget) => void;
  onOpenBackgroundBash?: (request: OpenBackgroundBashSideTabRequest) => void;
  onOpenSubagentSession?: (request: OpenScopedSubagentSideTabRequest) => void;
  onOpenSubagentDirectory?: (request: OpenScopedSubagentDirectorySideTabRequest) => void;
  onSyncSubagentSessionTabs?: (request: SyncSubagentSessionTabsRequest) => void;
  onOpenSelectionSideChat?: (request: OpenSelectionSideChatRequest) => void;
  onOpenPlanDetail?: (request: OpenScopedPlanDetailSideTabRequest) => void;
  onOpenWorkflowRun?: (request: OpenScopedWorkflowRunSideTabRequest) => void;
  /** 通知行的产物 chip → 全尺寸查看 tab。 */
  onOpenWorkflowArtifact?: (request: OpenScopedWorkflowArtifactSideTabRequest) => void;
  onOpenWorkflowRunDirectory?: (request: OpenScopedWorkflowRunDirectorySideTabRequest) => void;
  /** 工具卡上的子代理药丸 → transcript tab；与详情页子代理行同一个宿主处理器。 */
  onOpenWorkflowActorSession?: (request: OpenScopedWorkflowActorSessionSideTabRequest) => void;
  /** 工具卡上的脚本药丸 → 脚本 transcript tab；与详情页脚本行同一个宿主处理器。 */
  onOpenWorkflowWorkspace?: (request: OpenScopedWorkflowWorkspaceSideTabRequest) => void;
  conversationFindQuery?: string;
  conversationFindActiveIndex?: number;
  conversationFindNavigationRequestId?: number;
  onConversationFindMatchStateChange?: (state: ConversationFindMatchState) => void;
  searchResultHighlightRequest?: ChatSearchResultHighlightRequest | null;
  onSearchResultHighlightDone?: (requestId: number) => void;
}

export interface QueuedComposerRestoreTarget {
  baseRevision: number;
  queueItemId: string;
  sourceCommandId: string;
  inputKind: "sendText" | "sendGoalCommand";
  text: string;
  attachments: readonly AttachmentRef[];
  config?: ComposerRestoreRequest["config"];
}

export interface SessionPaneLeaseBinding {
  sessionId: string | null;
  layer: object;
  lease: SessionLease | null;
}

export interface QueueEditOperation {
  queueItemId: string;
  sessionId: string;
  workspaceKey: string;
  /** restore = 旧路径（delete 后撤回）；lock-edit = 新路径（项留在队列里冻结）。 */
  mode: "restore" | "lock-edit";
}

export interface LocalQueueEditLock {
  queueItemId: string;
  editorId: string;
}

export type DispatchCommandFn = (
  type: CommandType,
  payload: Record<string, unknown>,
  targetSessionId: string | null,
  baseRevision?: number,
  baseLogEpoch?: string,
  telemetrySeed?: ConversationPromptTelemetrySeed,
  onEnvelopeCreated?: (envelope: CommandEnvelope) => void,
  creationProjectId?: string | null,
  sessionCreateSource?: SessionCreateSource,
  recentSubmissionOverride?: ComposerSubmissionConfig | null,
  creationTaskGroupId?: string | null,
  submittedDraftText?: string,
) => Promise<CommandAck>;

export type DispatchConfigCasFn = (
  type: CommandType,
  payload: Record<string, unknown>,
  options?: { initialBaseRevision?: number; targetSessionId?: string },
) => Promise<CommandAck | null>;

export type DraftSessionCreatedHandler = (
  createdSessionId: string,
  createSource?: SessionCreateSource,
  messageId?: string,
  taskGroupId?: string | null,
) => Promise<void>;

export type ShareDockUpdater = (
  sessionId: string,
  patch: Partial<{
    accessMode: ConversationShareAccessMode;
  }>,
) => void;

export interface SessionPaneRefs {
  snapshotRef: MutableRefObject<ConversationSnapshot | null>;
  sessionIdRef: MutableRefObject<string | null>;
  composerBindingRef: MutableRefObject<{ sessionId: string | null; workspaceKey: string }>;
}
