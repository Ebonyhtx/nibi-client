import { mkdirSync } from "node:fs";
import { join } from "node:path";
import type { ModelSelectionView } from "@nibi/provider";
import {
  NIBI_AGENT_PROVIDER_NOT_READY_CODE,
  NIBI_AGENT_PROVIDER_NOT_READY_REASON,
  NIBI_MODEL_REASONING_SEPARATOR,
  resolveWorkspaceKey,
  type DynamicWorkflowMode,
  type ModelSelection,
  type NibiAutomation,
  type NibiSavedWorkflowScope,
  type NibiWorkspaceRef,
} from "@nibi/shared";
import { PROTOCOL_V4_LIMITS, utf8JsonByteLength } from "@nibi/shared/nibi-protocol-v4";
import { getDataBaseDir } from "../../paths.js";
import { assertPluginPromptMentionsUsable } from "#src/plugins/pluginPromptMentionGate.js";
import { NIBI_AGENT_RUNTIME_UNAVAILABLE_CODE } from "../nibiAgent.js";
import type {
  NibiAgentCompactParams,
  NibiAgentCreateSessionParams,
  NibiAgentResumeSessionParams,
  NibiAgentSavedWorkflowTarget,
  NibiAgentSendPromptParams,
  NibiAgentSessionTarget,
  NibiAgentWorkspaceTarget,
} from "../nibiAgent.js";
import { NibiProtocolRequestTimeoutError, type NibiProtocolClient } from "../nibiProtocolClient.js";
import { requestPluginReferenceCatalog } from "../pluginReferenceCatalogRequest.js";
import {
  logger,
  MAX_TRACKED_SESSION_EVENT_IDS,
  PLUGIN_MANAGEMENT_WORKSPACE_DIR_NAME,
  SESSION_CREATE_OPTIONAL_COMPAT_FIELDS,
  SESSION_RESUME_OPTIONAL_COMPAT_FIELDS,
  SESSION_SEND_OPTIONAL_COMPAT_FIELDS,
  type NibiAgentProviderReadinessSnapshot,
  type SessionCreateCompatField,
  type SessionResumeCompatField,
  type SessionSendCompatField,
} from "./types.js";

const SSH_REMOTE_WORKSPACE_IDENTITY_PREFIX = "remote:ssh:";
const WSL_REMOTE_WORKSPACE_IDENTITY_PREFIX = "remote:wsl:";

export function supportsLegacyRemoteTaskAllowlist(workspaceIdentity: string | undefined): boolean {
  return Boolean(
    workspaceIdentity?.startsWith(SSH_REMOTE_WORKSPACE_IDENTITY_PREFIX) ||
    workspaceIdentity?.startsWith(WSL_REMOTE_WORKSPACE_IDENTITY_PREFIX),
  );
}

/**
 * 内核没有实现这个旧方法（-32601）。重试不会变好：Rust 内核的旧会话面没有 `session/subscribe`
 * （141 审计的 live 缺口，Host 的读路径迁移属 M5 波次 3）。识别出来就直接降级为本地事件，
 * 不再白等约 23 秒，也不刷无意义的重试日志。
 */
export function isProtocolMethodNotFound(error: unknown): boolean {
  return error instanceof Error && /Method not found/i.test(error.message);
}

export function isClosedStdioTransportError(error: unknown): boolean {
  return error instanceof Error && error.message === "NIBI agent stdio transport is closed";
}

export function isProtocolMethodNotFoundError(error: unknown): boolean {
  return (
    typeof error === "object" &&
    error !== null &&
    "code" in error &&
    (error as { code?: unknown }).code === -32601
  );
}

export function buildWorkspaceRef(params: NibiAgentWorkspaceTarget): NibiWorkspaceRef {
  return {
    workspacePath: params.workspacePath,
    workspaceIdentity: params.workspaceIdentity,
    remoteSessionId: params.remoteSessionId,
    workspaceKey: resolveWorkspaceKey(params),
  };
}

/**
 * 发送侧兜底：消息里带 canonical Plugin mention（`[@X](plugin://id)`）时，按 workspace 当前
 * catalog 复核插件是否仍可用。UI 已经把「未启用 / 无会员」的试用入口挡住，这里是绕过 UI
 * （旧界面、快捷键、远控命令）时的最后一道门；不满足就直接抛错，绝不把引用发进会话。
 *
 * 用 workspace catalog（不带 sessionId）而不是 session-owned 快照：新草稿在发送当下才创建
 * Session，session 目录此时还不存在；workspace 口径也正是 @ Picker 与本次 Session 创建时
 * 冻结的同一份事实。只读方法不可用（旧 Host/远端进程）时放行并记日志——观测面缺失不能
 * 反过来阻断正常发送；真正的运行时门禁仍由 Agent 发现层执行。
 */
export async function guardPluginPromptMentionsUsable(
  client: Pick<NibiProtocolClient, "request">,
  target: NibiAgentWorkspaceTarget,
  content: string,
): Promise<void> {
  await assertPluginPromptMentionsUsable({
    content,
    requestCatalog: () =>
      requestPluginReferenceCatalog(client, {
        workspace: buildWorkspaceRef(target),
      }),
    onCatalogError: (error) => {
      logger.warn(undefined, "插件引用发送门禁读取 catalog 失败，按放行处理", {
        workspaceKey: resolveWorkspaceKey(target),
        workspacePath: target.workspacePath,
        message: error instanceof Error ? error.message : String(error),
      });
    },
  });
}

// 已保存工作流的 target 是否带 workspace：项目档、以及
// GUI 项目组里明说 `scope:"global"` 的动作都带 workspacePath；只给 `{ scope: "global" }` 的
// 全局组动作不带，交给 services 自选载体。
export function savedWorkflowTargetHasWorkspace(
  params: NibiAgentSavedWorkflowTarget,
): params is NibiAgentWorkspaceTarget & { scope?: NibiSavedWorkflowScope } {
  return typeof (params as Partial<NibiAgentWorkspaceTarget>).workspacePath === "string";
}

// 只在 `scope` 有定义时下推到 RPC params：不给 scope 的项目档保持与今天逐字一致的线上形状。
export function savedWorkflowScopeParam(params: NibiAgentSavedWorkflowTarget): {
  scope?: NibiSavedWorkflowScope;
} {
  return params.scope === undefined ? {} : { scope: params.scope };
}

export function ensurePluginManagementWorkspacePath(): string {
  const workspacePath = join(getDataBaseDir(), ".nibi", PLUGIN_MANAGEMENT_WORKSPACE_DIR_NAME);
  // 插件管理是控制面能力，不能复用可能因真实 workspace 被删而 EPIPE 的会话进程。
  // 这里给它固定一个内部 cwd；真实 workspace 仍通过协议参数传给 CLI 做 workspace-scope 判定。
  mkdirSync(workspacePath, { recursive: true });
  return workspacePath;
}

// NOTE: this counts ONLY the per-session MCP servers passed through the NIBI Protocol
// session/create params (the app→protocol channel). It is deliberately independent of the
// CLI/bootstrap MCP servers configured in ~/.nibi/cli/config.json (mcp.servers), which the agent
// runtime connects separately and reports via the `mcp.server.connected`/toolCount events. So a
// createSession log line with mcpServerCount:0 is EXPECTED when computer-use is a CLI-config MCP server
// (e.g. the product Helper broker path injected through the gated bootstrap env): the model still receives those
// tools — the two numbers describe different channels, not a missing tool set. Verified on-machine:
// real kimi-k2.6 turns call mcp__computer-use__* tools (get_app_state/type/open_application, status
// completed) in sessions whose createSession logged mcpServerCount:0.
export function getMcpServerCount(params: { mcpServers?: readonly unknown[] }): number {
  return params.mcpServers?.length ?? 0;
}

export function getMcpServerNames(params: { mcpServers?: readonly { name: string }[] }): string[] {
  return params.mcpServers?.map((server) => server.name) ?? [];
}

function parseInvalidParamsIssues(error: unknown): unknown[] {
  const errorLike = error as {
    code?: unknown;
    data?: unknown;
    message?: unknown;
  };
  const message = errorLike.message;
  if (
    errorLike.code !== -32602 ||
    typeof message !== "string" ||
    (message !== "Invalid params" && !message.startsWith("Invalid params — "))
  ) {
    return [];
  }
  const data = errorLike.data;
  if (!data || typeof data !== "object") {
    return [];
  }
  // 新版 Agent 会把 Zod 摘要附加到顶层 message，旧兼容解析却只接受严格等于
  // "Invalid params"，导致 App/Agent 版本错位时无法省略新增字段重试。字段判断仍只信任
  // data 中的结构化 issues，不能从可变的人类可读摘要里猜字段名。
  const serializedIssues = (data as { message?: unknown }).message;
  if (typeof serializedIssues !== "string") {
    return [];
  }
  try {
    const parsed = JSON.parse(serializedIssues) as unknown;
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

export function getUnrecognizedTopLevelKeys(error: unknown): string[] {
  const keys = new Set<string>();
  for (const issue of parseInvalidParamsIssues(error)) {
    if (!issue || typeof issue !== "object") {
      continue;
    }
    const issueLike = issue as {
      code?: unknown;
      keys?: unknown;
      path?: unknown;
    };
    if (
      issueLike.code !== "unrecognized_keys" ||
      (Array.isArray(issueLike.path) && issueLike.path.length > 0) ||
      !Array.isArray(issueLike.keys)
    ) {
      continue;
    }
    for (const key of issueLike.keys) {
      if (typeof key === "string") {
        keys.add(key);
      }
    }
  }
  return [...keys];
}

export function getSessionCreateCompatFields(error: unknown): SessionCreateCompatField[] {
  const keys = getUnrecognizedTopLevelKeys(error);
  if (keys.length === 0) {
    return [];
  }
  if (
    !keys.every((key): key is SessionCreateCompatField =>
      SESSION_CREATE_OPTIONAL_COMPAT_FIELDS.has(key as SessionCreateCompatField),
    )
  ) {
    return [];
  }
  return keys;
}

export function getSessionResumeCompatFields(error: unknown): SessionResumeCompatField[] {
  const keys = getUnrecognizedTopLevelKeys(error);
  if (keys.length === 0) {
    return [];
  }
  if (
    !keys.every((key): key is SessionResumeCompatField =>
      SESSION_RESUME_OPTIONAL_COMPAT_FIELDS.has(key as SessionResumeCompatField),
    )
  ) {
    return [];
  }
  return keys;
}

export function getSessionSendCompatFields(error: unknown): SessionSendCompatField[] {
  const keys = getUnrecognizedTopLevelKeys(error);
  if (keys.length === 0) {
    return [];
  }
  if (
    !keys.every((key): key is SessionSendCompatField =>
      SESSION_SEND_OPTIONAL_COMPAT_FIELDS.has(key as SessionSendCompatField),
    )
  ) {
    return [];
  }
  return keys;
}

export function isProtocolRequestTimeout(error: unknown, method: string): boolean {
  if (error instanceof NibiProtocolRequestTimeoutError) {
    return error.method === method;
  }
  return error instanceof Error && error.message === `NIBI Protocol request timed out: ${method}`;
}

export function assertV4AttachmentNdjsonEnvelope(method: string, params: unknown): void {
  // 实际 CLI request id 是递增整数；这里用更宽的 32-char id 做保守 exact-JSON meter。
  const bytes = utf8JsonByteLength({ id: "9".repeat(32), method, params }) + 1; // NDJSON newline
  if (bytes > PROTOCOL_V4_LIMITS.maxFrameBytes) {
    throw new Error("proto.frameTooLarge");
  }
}

/**
 * 灰度 mode 与布尔同行（launch.md「On demand: activation」）：只在开启时写，且只在布尔也在写时
 * 写——mode 单独出现对 CLI 没有意义。旧 CLI strict schema 不认时经 compat 省略，按 alwaysOn 行事。
 */
function buildDynamicWorkflowModeField(
  params: { dynamicWorkflowEnabled?: boolean; dynamicWorkflowMode?: DynamicWorkflowMode },
  omittedFields: ReadonlySet<SessionCreateCompatField | SessionResumeCompatField>,
): { dynamicWorkflowMode?: DynamicWorkflowMode } {
  return params.dynamicWorkflowEnabled === true &&
    params.dynamicWorkflowMode !== undefined &&
    !omittedFields.has("dynamicWorkflowEnabled") &&
    !omittedFields.has("dynamicWorkflowMode")
    ? { dynamicWorkflowMode: params.dynamicWorkflowMode }
    : {};
}

export function buildSessionCreateParams(
  params: NibiAgentCreateSessionParams & {
    dynamicWorkflowEnabled?: boolean;
    dynamicWorkflowMode?: DynamicWorkflowMode;
  },
  omittedFields: ReadonlySet<SessionCreateCompatField> = new Set(),
) {
  return {
    sessionId: params.sessionId,
    additionalDirectories: params.additionalDirectories,
    workspace: buildWorkspaceRef(params),
    parentSessionId: params.parentSessionId,
    mode: params.mode,
    model: params.model,
    ...(params.persistence !== undefined && !omittedFields.has("persistence")
      ? { persistence: params.persistence }
      : {}),
    ...(params.thoughtLevel !== undefined && !omittedFields.has("thoughtLevel")
      ? { thoughtLevel: params.thoughtLevel }
      : {}),
    ...(params.titleGenerationEnabled !== undefined
      ? { titleGenerationEnabled: params.titleGenerationEnabled }
      : {}),
    // desktop-continuous 首发/恢复走 session service，不经过 legacy task adapter。
    // 之前这里没有把 UI 已解析的 MCP 带进 strict protocol params，runtimeConfig 只能看到空 MCP。
    // MCP 是 runtime 启动期配置，必须在 create/resume 请求边界显式传递，后续 sendPrompt 无法补上。
    ...(params.mcpServers !== undefined && !omittedFields.has("mcpServers")
      ? { mcpServers: params.mcpServers }
      : {}),
    // CUA 工具隔离字段是可降级的：旧 app-server 的 .strict() schema 若不认，兼容重试会把它们放进
    // omittedFields 省略后重试（而不是硬失败）。故这里必须同样受 omittedFields 门控。
    ...(params.toolAllowlist !== undefined && !omittedFields.has("toolAllowlist")
      ? { toolAllowlist: params.toolAllowlist }
      : {}),
    ...(params.toolDenylist !== undefined && !omittedFields.has("toolDenylist")
      ? { toolDenylist: params.toolDenylist }
      : {}),
    // importedHistory 是导入历史的完整性边界，不能像 thoughtLevel/persistence
    // 那样在旧协议兼容重试里省略，否则会创建一个可切模型但没有历史内容的空 session。
    ...(params.importedHistory !== undefined ? { importedHistory: params.importedHistory } : {}),
    // 动态工作流灰度：关闭时不写字段——CLI 的缺省就是不注册那九个工具。
    ...(params.dynamicWorkflowEnabled === true && !omittedFields.has("dynamicWorkflowEnabled")
      ? { dynamicWorkflowEnabled: true }
      : {}),
    ...buildDynamicWorkflowModeField(params, omittedFields),
  };
}

export function buildSessionResumeParams(
  params: NibiAgentResumeSessionParams & {
    dynamicWorkflowEnabled?: boolean;
    dynamicWorkflowMode?: DynamicWorkflowMode;
  },
  omittedFields: ReadonlySet<SessionResumeCompatField> = new Set(),
) {
  return {
    sessionId: params.sessionId,
    additionalDirectories: params.additionalDirectories,
    workspace: buildWorkspaceRef(params),
    ...(params.thoughtLevel !== undefined && !omittedFields.has("thoughtLevel")
      ? { thoughtLevel: params.thoughtLevel }
      : {}),
    // 冷恢复 session 时 app-server 可能重新创建 runtime；MCP 同样需要随 resume 请求下发。
    ...(params.mcpServers !== undefined && !omittedFields.has("mcpServers")
      ? { mcpServers: params.mcpServers }
      : {}),
    // 工具面约束必须和 create 路径一致随 resume 下发，否则冷恢复重建 runtime 后会丢失 allow/deny
    // 隔离（CUA 会话会重新可见 Bash 等被禁工具）。旧 app-server 不认时经 omittedFields 降级。
    ...(params.toolAllowlist !== undefined && !omittedFields.has("toolAllowlist")
      ? { toolAllowlist: params.toolAllowlist }
      : {}),
    ...(params.toolDenylist !== undefined && !omittedFields.has("toolDenylist")
      ? { toolDenylist: params.toolDenylist }
      : {}),
    // 同因：resume 不带该 flag 会让冷恢复丢掉工作流工具簇。
    ...(params.dynamicWorkflowEnabled === true && !omittedFields.has("dynamicWorkflowEnabled")
      ? { dynamicWorkflowEnabled: true }
      : {}),
    ...buildDynamicWorkflowModeField(params, omittedFields),
  };
}

export function buildSessionSendParams(
  params: NibiAgentSendPromptParams,
  omittedFields: ReadonlySet<SessionSendCompatField> = new Set(),
) {
  return {
    sessionId: params.sessionId,
    // 执行身份/约束不是可忽略的兼容字段；旧 Worker 不支持时必须失败，不能静默剥掉。
    ...(params.modelSelection ? { modelSelection: params.modelSelection } : {}),
    ...(params.modelExecution ? { modelExecution: params.modelExecution } : {}),
    inputId: params.inputId,
    queryId: params.queryId,
    content: params.content,
    attachments: params.attachments,
    ...(params.browserAmbientContext !== undefined && !omittedFields.has("browserAmbientContext")
      ? { browserAmbientContext: params.browserAmbientContext }
      : {}),
    expectedRevision: params.expectedRevision,
    expectedProviderRevision: params.expectedProviderRevision,
    ...(params.automationId !== undefined && !omittedFields.has("automationId")
      ? { automationId: params.automationId }
      : {}),
    ...(params.botDeliveryTarget !== undefined && !omittedFields.has("botDeliveryTarget")
      ? { botDeliveryTarget: params.botDeliveryTarget }
      : {}),
    ...(params.toolDenylist !== undefined && !omittedFields.has("toolDenylist")
      ? { toolDenylist: params.toolDenylist }
      : {}),
  };
}

export function buildSessionCompactParams(params: NibiAgentCompactParams) {
  return {
    sessionId: params.sessionId,
    inputId: params.inputId,
    instructions: params.instructions,
    expectedRevision: params.expectedRevision,
  };
}

export function formatModelSelectionForLog(ref: ModelSelection | undefined): string | null {
  if (!ref) {
    return null;
  }

  const base = `${ref.providerId}/${ref.modelId}`;
  const reasoningLevel = ref.options?.reasoningLevel;
  return reasoningLevel ? `${base}${NIBI_MODEL_REASONING_SEPARATOR}${reasoningLevel}` : base;
}

export function sessionEventKey(params: NibiAgentSessionTarget): string {
  return `${resolveWorkspaceKey(params)}\u0000${params.sessionId}`;
}

export function rememberBoundedEventId(
  ids: Set<string>,
  order: string[],
  eventId: string,
): boolean {
  if (ids.has(eventId)) {
    return false;
  }
  ids.add(eventId);
  order.push(eventId);
  while (order.length > MAX_TRACKED_SESSION_EVENT_IDS) {
    const removed = order.shift();
    if (removed) {
      ids.delete(removed);
    }
  }
  return true;
}

export function permissionRequestKey(
  params: NibiAgentSessionTarget & { requestId: string },
): string {
  return `${sessionEventKey(params)}\u0000${params.requestId}`;
}

export function userInputRequestKey(
  params: NibiAgentSessionTarget & { requestId: string },
): string {
  return `${sessionEventKey(params)}\u0000${params.requestId}`;
}

export function providerRuntimeHeadersRequestKey(
  params: NibiAgentSessionTarget & { requestId: string },
): string {
  return `${sessionEventKey(params)}\u0000${params.requestId}`;
}

export function createProviderReadinessSnapshotFromSelectionView(
  view: ModelSelectionView,
): NibiAgentProviderReadinessSnapshot {
  for (const provider of view.providers) {
    const model = provider.models[0];
    if (!model) continue;
    return {
      providerCount: view.providers.length,
      revision: `model-selection:${view.revision}`,
      readiness: {
        ready: true,
        providerId: provider.providerId,
        modelId: model.modelId,
      },
    };
  }
  return {
    providerCount: view.providers.length,
    revision: `model-selection:${view.revision}`,
    readiness: { ready: false },
  };
}

export function requiresProviderRegistryRefresh(commandType: string): boolean {
  // Bug 原因：模型切换遗漏刷新屏障，会用存量 Worker 的旧 Registry 校验新下发的 Provider。
  // 复用同一刷新队列，成功后才下发切换命令，失败则直接拒绝本次切换。
  switch (commandType) {
    case "createSession":
    case "createSelectionSideSession":
    case "sendText":
    case "sendGoalCommand":
    case "compact":
    case "forkAssistant":
    case "editUserQuery":
    case "retryTurn":
    case "sendQueuedNow":
    case "switchModelConfig":
      return true;
    default:
      return false;
  }
}

export function createRuntimeUnavailableError(params: NibiAgentWorkspaceTarget): Error & {
  code: typeof NIBI_AGENT_RUNTIME_UNAVAILABLE_CODE;
  workspaceKey: string;
} {
  const error = new Error("NIBI Agent runtime is not running.") as Error & {
    code: typeof NIBI_AGENT_RUNTIME_UNAVAILABLE_CODE;
    workspaceKey: string;
  };
  error.code = NIBI_AGENT_RUNTIME_UNAVAILABLE_CODE;
  error.workspaceKey = resolveWorkspaceKey(params);
  return error;
}

export function createProviderNotReadyError(params: {
  snapshot?: NibiAgentProviderReadinessSnapshot;
  workspace: NibiAgentWorkspaceTarget;
}): Error & {
  code: typeof NIBI_AGENT_PROVIDER_NOT_READY_CODE;
  data: {
    providerCount: number;
    reason: typeof NIBI_AGENT_PROVIDER_NOT_READY_REASON;
    revision: string | null;
    workspaceKey: string;
    workspacePath: string;
  };
} {
  const workspaceKey = resolveWorkspaceKey(params.workspace);
  const error = new Error("当前没有可用的模型供应商和模型，请先登录或配置 API Key。") as Error & {
    code: typeof NIBI_AGENT_PROVIDER_NOT_READY_CODE;
    data: {
      providerCount: number;
      reason: typeof NIBI_AGENT_PROVIDER_NOT_READY_REASON;
      revision: string | null;
      workspaceKey: string;
      workspacePath: string;
    };
  };
  error.code = NIBI_AGENT_PROVIDER_NOT_READY_CODE;
  error.data = {
    providerCount: params.snapshot?.providerCount ?? 0,
    reason: NIBI_AGENT_PROVIDER_NOT_READY_REASON,
    revision: params.snapshot?.revision ?? null,
    workspaceKey,
    workspacePath: params.workspace.workspacePath,
  };
  return error;
}

export function isProviderNotReadyError(
  error: unknown,
): error is Error & { code: typeof NIBI_AGENT_PROVIDER_NOT_READY_CODE } {
  return (
    error instanceof Error &&
    (error as { code?: unknown }).code === NIBI_AGENT_PROVIDER_NOT_READY_CODE
  );
}

export function toProtocolAutomation(automation: NibiAutomation) {
  return {
    automationId: automation.automationId,
    title: automation.title,
    cronExpr: automation.cronExpr,
    prompt: automation.prompt,
    modelSelection: automation.modelSelection,
    mode: automation.mode,
    targetTaskId: automation.targetTaskId,
    enabled: automation.enabled,
    lifecycleStatus: automation.lifecycleStatus,
    nextRunAt: automation.nextRunAt,
    lastRunAt: automation.lastRunAt,
    runCount: automation.runCount,
    recurring: automation.recurring,
    maxRuns: automation.maxRuns,
    // 透传权威 scheduleRule；会话卡片必须读到本字段才能展示 cron 无法表达的真实间隔
    // （如每50小时、每40天），否则只能从兼容 cronExpr 推断出「每小时的第00分」等错误展示。
    scheduleRule: automation.scheduleRule,
  };
}
