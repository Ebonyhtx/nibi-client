import { homedir } from "node:os";
import { join } from "node:path";
import type { CuaProductMcpServerResolver } from "#src/cua-permission-broker/index.js";
import type { CloudProjectMcpServerResolver } from "#src/cloud-project/cloudProjectMcpServerResolver.js";
import type { ManagedWorktreeCleanup } from "#src/git/managedWorktreeCleanup.js";
import type { createServiceLogger } from "#src/logger/serviceLogger.js";
import { AUTOMATION_MUTATION_TOOL_NAMES } from "#src/nibi-agent/automationToolPolicy.js";
import type { INibiAgentService, NibiAgentWorkspaceTarget } from "#src/nibi-agent/nibiAgent.js";
import type { NibiTaskIndexSyncer } from "#src/nibi-agent/nibiTaskIndexSyncer.js";
import type {
  NibiTaskListQuery,
  NibiWorkspaceEventSubscriptionParams,
} from "#src/session/nibiTaskService.js";
import type { TaskIndexRepo } from "#src/session/taskIndexRepo.js";
import type { ISettingService } from "#src/setting/setting.js";
import {
  NIBI_AGENT_PROVIDER,
  resolveNibiVisibleSessionTitle,
  resolveWorkspaceKey,
  type NibiAgentMcpServer,
  type NibiBackgroundTurnAttribution,
  type NibiDeliveryKind,
  type NibiPersistedToolCall,
  type NibiProvider,
  type NibiSessionStateSnapshot,
  type NibiSlashCommand,
  type NibiStreamEvent,
  type NibiTaskMeta,
  type NibiTaskRuntimeCommand,
  type NibiTaskSnapshot,
} from "@nibi/shared";

export type ServiceLogger = ReturnType<typeof createServiceLogger>;

export interface CreateNibiTaskServiceAdapterOptions {
  nibiAgentService: INibiAgentService;
  taskIndexRepo?: TaskIndexRepo;
  // syncer 现在持有 workspace emitter 和 broadcast 入口，adapter 必须共用同一实例，
  // 否则 desktop-continuous 路径和 task adapter 路径的事件订阅会分裂成两份，UI 收不全。
  taskIndexSyncer: NibiTaskIndexSyncer;
  settingService?: Pick<ISettingService, "get">;
  cuaProductMcpServerResolver?: CuaProductMcpServerResolver;
  cloudProjectMcpServerResolver?: CloudProjectMcpServerResolver;
  /** 任务删除与草稿回收共用；缺省时旧装配不触碰 worktree。 */
  managedWorktreeCleanup?: ManagedWorktreeCleanup;
}

export interface TaskTarget {
  taskId: string;
  workspacePath: string;
  workspaceIdentity?: string;
  cronAutomationId?: string;
  remoteSessionId?: string;
}

export interface TaskTargetWithMcpServers extends TaskTarget {
  additionalDirectories?: string[];
  model?: string;
  thoughtLevel?: string;
  mcpServers?: NibiAgentMcpServer[];
  toolDenylist?: string[];
}

export type WorkspaceEventInput = string | NibiWorkspaceEventSubscriptionParams;
export type NibiSendPromptRuntimeCommand = Extract<NibiTaskRuntimeCommand, { type: "send_prompt" }>;
export type NibiTerminalStreamEvent =
  | Extract<NibiStreamEvent, { type: "task_complete" }>
  | Extract<NibiStreamEvent, { type: "task_error" }>;

export interface LiveToolProjection {
  order: number;
  parentToolUseId: string | null;
  tool: NibiPersistedToolCall;
  toolId: string;
}

export interface TaskTargetStore {
  rememberTaskTarget(params: TaskTarget): void;
  getTaskTarget(taskId: string): TaskTarget;
  getOptionalTaskTarget(taskId: string): TaskTarget | undefined;
  rememberIndexedTaskMeta(meta: NibiTaskMeta): NibiTaskMeta;
  deleteMatchedWorkspaceTarget(params: TaskTarget): void;
  deleteWorkspaceTargets(workspaceKeyValue: string): void;
  clear(): void;
}

export interface SnapshotRecoveryCallbacks {
  readLegacyTaskSnapshot(params: TaskTarget): Promise<NibiTaskSnapshot | null>;
  repairEmptyImportedClaudeSnapshot(
    params: TaskTargetWithMcpServers,
    snapshot: NibiSessionStateSnapshot,
  ): Promise<NibiSessionStateSnapshot>;
}

export const NIBI_AGENT_RUNTIME_PROVIDER: NibiProvider = NIBI_AGENT_PROVIDER;
export const EMPTY_SLASH_COMMANDS: NibiSlashCommand[] = [];

export type { NibiTaskListQuery };

function padDatePart(value: number): string {
  return value.toString().padStart(2, "0");
}

function formatNibiAgentLogDate(now: Date): string {
  return [now.getFullYear(), padDatePart(now.getMonth() + 1), padDatePart(now.getDate())].join("-");
}

export function resolveNibiAgentCurrentLogFilePath(now = new Date()): string {
  const configuredLogDir = process.env.NIBI_LOG_DIR?.trim();
  // 兜底目录跟**存储根**走：dev / e2e 实例的日志在自己的存储根下，写死主目录会读另一个实例的日志。
  // `NIBI_DATA_BASE_DIR` 不算存储根（它只挪 `.nibi/v2`）；内核写日志用的是 NIBI_STORAGE_DIR，两者必须同源。
  const fallbackRoot =
    process.env.NIBI_STORAGE_DIR?.trim() ||
    process.env.NIBI_HOME?.trim() ||
    join(homedir(), ".nibi");
  const logDir = configuredLogDir || join(fallbackRoot, "cli", "log");
  return join(logDir, `nibi-${formatNibiAgentLogDate(now)}.jsonl`);
}

export function workspaceKey(params: {
  workspacePath: string;
  workspaceIdentity?: string;
}): string {
  return resolveWorkspaceKey(params);
}

export function taskKey(params: {
  workspacePath: string;
  workspaceIdentity?: string;
  taskId: string;
}): string {
  return `${workspaceKey(params)}\u0000${params.taskId}`;
}

export function createTaskOwnerCommandError(
  message: string,
  code: "NO_ACTIVE_TASK_OWNER" | "STALE_TASK_OWNER_COMMAND",
): Error & { code: "NO_ACTIVE_TASK_OWNER" | "STALE_TASK_OWNER_COMMAND" } {
  return Object.assign(new Error(message), { code });
}

export function isSessionMissingError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error ?? "");
  return /\bSession (not found|is not active):/i.test(message);
}

export function normalizeWorkspaceParams(params: {
  workspacePath: string;
  workspaceIdentity?: string;
}): NibiAgentWorkspaceTarget {
  return {
    workspacePath: params.workspacePath,
    workspaceIdentity: params.workspaceIdentity,
  };
}

export function deriveTitleFromSnapshot(snapshot: NibiSessionStateSnapshot): string {
  return resolveNibiVisibleSessionTitle({
    title: snapshot.session.title,
    messages: snapshot.messages,
    target: snapshot.projection.target,
  });
}

function normalizeSnapshotMessageLimit(messageLimit: number | undefined): number | undefined {
  if (!messageLimit || !Number.isFinite(messageLimit) || messageLimit <= 0) {
    return undefined;
  }
  return Math.floor(messageLimit);
}

function buildSnapshotHistory(
  totalMessages: number,
  messageLimit: number,
): NonNullable<NibiTaskSnapshot["history"]> {
  return {
    truncatedBefore: totalMessages > messageLimit,
    totalMessages,
  };
}

export function getTaskSnapshotMessageDiagnostics(snapshot: NibiTaskSnapshot) {
  let assistantMessages = 0;
  let userMessages = 0;
  let toolCalls = 0;
  let bodyRefs = 0;
  let toolSliceMessages = 0;
  let contentChars = 0;
  let thoughtChars = 0;

  for (const message of snapshot.messages) {
    if (message.role === "assistant") {
      assistantMessages += 1;
    } else {
      userMessages += 1;
    }
    toolCalls += message.tools?.length ?? 0;
    bodyRefs += message.bodyRefs?.length ?? 0;
    if (message.toolSlice) {
      toolSliceMessages += 1;
    }
    contentChars += message.content.length;
    thoughtChars += message.thought?.length ?? 0;
  }

  return {
    assistantMessages,
    bodyRefs,
    contentChars,
    fileChanges: snapshot.fileChanges?.length ?? 0,
    historyTotalMessages: snapshot.history?.totalMessages ?? snapshot.messages.length,
    messages: snapshot.messages.length,
    slashCommands: snapshot.slashCommands?.length ?? 0,
    thoughtChars,
    toolCalls,
    toolSliceMessages,
    truncatedBefore: snapshot.history?.truncatedBefore ?? false,
    userMessages,
  };
}

export function limitTaskSnapshotMessages(
  snapshot: NibiTaskSnapshot,
  messageLimit: number | undefined,
): NibiTaskSnapshot {
  const limit = normalizeSnapshotMessageLimit(messageLimit);
  if (!limit) {
    return snapshot;
  }
  const history = buildSnapshotHistory(snapshot.messages.length, limit);
  return {
    ...snapshot,
    messages: history.truncatedBefore ? snapshot.messages.slice(-limit) : snapshot.messages,
    // 手机 replayable 首屏为了性能只拿尾部窗口。
    // UI 不能再用“返回条数是否等于 limit”猜测是否还有更早历史，因为短尾部终态快照也可能是裁剪窗口。
    history,
  };
}

export function resolvePromptToolDenylist(params: {
  automationId?: string;
  toolDenylist?: string[];
}): string[] | undefined {
  const toolDenylist = new Set(params.toolDenylist);
  // 持久化的 cronAutomationId 不能当成当前 turn 的执行身份，否则定时任务
  // 跑过一次后，用户在同一会话主动修改调度也永久看不到 CronUpdate。权限必须只看本轮
  // automationId；cronAutomationId 仅保留任务归属和 UI 展示语义。
  if (params.automationId) {
    for (const toolName of AUTOMATION_MUTATION_TOOL_NAMES) {
      toolDenylist.add(toolName);
    }
  }
  return toolDenylist.size > 0 ? [...toolDenylist] : undefined;
}

export function turnAttributionOf(
  params: NibiBackgroundTurnAttribution,
): NibiBackgroundTurnAttribution {
  if (params.automationId) return { automationId: params.automationId };
  return {};
}

export function toNibiDeliveryKind(
  deliveryKind: "continuous" | "bot-channel-continuous" | "replayable" | "mixed" | undefined,
): NibiDeliveryKind {
  return deliveryKind === "replayable" ? "web-remote-replayable" : "desktop-continuous";
}

export async function resolveProductMcpServers(
  options: Pick<
    CreateNibiTaskServiceAdapterOptions,
    "cuaProductMcpServerResolver" | "cloudProjectMcpServerResolver"
  >,
  servers: NibiAgentMcpServer[] | undefined,
  workspacePath: string,
): Promise<NibiAgentMcpServer[] | undefined> {
  const configuredServers = (servers?.length ?? 0) > 0 ? servers : undefined;
  if (!configuredServers) {
    return configuredServers;
  }
  const withCua = options.cuaProductMcpServerResolver
    ? await options.cuaProductMcpServerResolver.resolveMcpServers(configuredServers)
    : configuredServers;
  if (!withCua || !options.cloudProjectMcpServerResolver || !workspacePath.trim()) {
    return withCua;
  }
  return options.cloudProjectMcpServerResolver.resolveMcpServers(withCua, { workspacePath });
}
