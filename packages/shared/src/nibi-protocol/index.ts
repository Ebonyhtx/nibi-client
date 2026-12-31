import { requestVerificationReasons } from "../request-security-edition/verification-policy.js";
import { nibiProtocolTraceSchema } from "./trace.js";
// Bot 反向回复的名字解析/待澄清结果与 App、CLI 使用同一严格 schema。
export { channelReplyRequestSchema, channelReplyResultSchema } from "../channel-mention.js";
export { nibiProtocolTraceSchema, type NibiProtocolTrace } from "./trace.js";
import {
  databaseMigrationFactsSchema,
  databaseStartupErrorCodeSchema,
  databaseStartupErrorDetailsSchema,
} from "../database-startup.js";
import {
  MCP_APPS_APP_TOOLS_MAX_PER_INSTANCE,
  MCP_APPS_APP_TOOL_CALL_ID_MAX_CHARS,
  MCP_APPS_APP_TOOL_ERROR_MESSAGE_MAX_CHARS,
  mcpAppsAppToolCallResultSchema,
  mcpAppsAppToolDescriptorSchema,
} from "../mcp-apps/appTools.js";
import { mcpAppsSamplingParamsSchema, mcpAppsSamplingResultSchema } from "../mcp-apps/sampling.js";
import { mcpAppInstanceSchema } from "../mcp-apps/instance.js";
export { conversationQuoteSchema, conversationQuotesSchema } from "../conversationSelection.js";
/* oxlint-disable eslint(max-lines) -- NIBI Protocol schema 需要单文件导出，方便 app 与 agent 共享同一份协议契约。 */
// ── 旧协议删除边界──────────────────────
// 剩余 ~257 个导出：旧 NIBI Protocol 方法契约、请求/响应/事件 schema、
// session/workspace state snapshot 投影等（承重类型已迁 nibi-protocol-legacy-types.ts）。
// 已连根删除的死词（词表+schema+两侧实现）：session/steer、session/rewind、
// session/rewindCascade、session/previewFileRewind、session/applyFileRewind、
// prompt/enhance 全簇（含 promptEnhanceResult 通知）、plugins/marketplace/list；
// session/fork 客户端链已删（op+schema 留存 = v4 forkSessionAtMessage 钩子消费）。
// 消费者：services 旧栈（nibiProtocolClient/nibiAgent/nibiAgentService/nibiSession*）、
// CLI bootstrap 旧协议 server（nibi-protocol/server-operations、plugins、session-mapper 等）、
// UI 旧投影（nibiSessionProjection 等读路径）。
// 上述旧协议 client/server 组删除时，本文件整体删除。
// 注：外部零消费 schema 多为存活 schema 联合的内部依赖，随宿主文件一起处理，勿单删。
import { z } from "zod";
import { accountProviderUnavailableReasonSchema } from "../account-provider-state.js";
import { bashOutputDisplaySchema } from "../bash-output-display.js";
import { nibiAutomationBotDeliveryTargetSchema } from "../bots.js";
import { executionOutputPreviewSchema } from "../execution-output-preview.js";
import { completeModelPropertiesDataSchema } from "../model-config.js";
import { modelExecutionSchema } from "../model-execution.js";
import { modelSelectionSchema } from "../model-selection.js";
import { APP_USAGE_RANGES, appUsageSnapshotSchema } from "../usage-stats.js";
import { DYNAMIC_WORKFLOW_MODES } from "../dynamic-workflow-feature.js";
import { errorAttributionSchema } from "../nibi-protocol-v4/snapshot.js";
// 后台详情共享精简的只读响应 schema，不携带命令或计时元数据。
export * from "../background-bash-output.js";
export * from "../process-diagnostic.js";
export { attachmentSourceKindSchema, type AttachmentSourceKind } from "../attachment-source.js";
import { PROTOCOL_V4_LIMITS } from "../nibi-protocol-v4/core.js";

export const nibiTopicResourceReadParamsSchema = z
  .object({
    requestId: z.string().min(1).max(256),
    taskId: z.string().min(1).max(256),
    inputId: z.string().min(1).max(256),
    authorizationId: z.string().min(1).max(256),
    messageId: z.string().min(1).max(256),
    resourceIndex: z.number().int().nonnegative(),
  })
  .strict();
export const nibiTopicResourceReadResultSchema = z
  .object({
    ref: z.string().min(1),
    fileName: z.string().min(1).max(1024),
    mime: z.string().min(1).max(256),
    bytes: z.number().int().min(0).max(PROTOCOL_V4_LIMITS.attachmentMaxBytes),
  })
  .strict();
export const nibiTopicResourceCancelParamsSchema = z
  .object({ requestId: z.string().min(1).max(256), taskId: z.string().min(1).max(256) })
  .strict();
export const nibiTopicResourceCancelResultSchema = z.object({ cancelled: z.boolean() }).strict();
export type NibiTopicResourceReadParams = z.infer<typeof nibiTopicResourceReadParamsSchema>;
export type NibiTopicResourceReadResult = z.infer<typeof nibiTopicResourceReadResultSchema>;
export { activeWorkSummarySchema, type ActiveWorkSummary } from "../nibi-protocol-v4/snapshot.js";
// browser-use 命令/结果契约单一来源：agent 构造、协议校验和 main executor 共用同一 schema。
import {
  browserBackendListResultSchema,
  browserSessionContextKindSchema,
} from "../browser-use/backend.js";
import { browserClientModeSchema, browserCommandSchema } from "../browser-use/commands.js";
import { browserCommandResultSchema } from "../browser-use/result.js";
import { appToolSearchModeSchema } from "../app-runtime-preferences.js";
import {
  integratedTerminalShellSelectionSchema,
  replyLanguageSchema,
} from "../validationAppSettings.js";
import { nibiTaskModeSchema } from "../nibi-task-mode-schema.js";
import {
  nibiSyntheticUserMessageSourceSchema as legacyNibiSyntheticUserMessageSourceSchema,
  nibiDeliveryKindSchema,
  nibiInteractionRequestOriginSchema,
  nibiMessagePartSchema,
  nibiMessageVisibilitySchema,
  nibiMessageWithPartsSchema,
  nibiPermissionDecisionSchema,
  nibiPermissionResponseSchema,
  nibiPermissionUpdateSchema,
  nibiSessionApiRetryStatusSchema,
  nibiSessionContextUsageSchema,
  nibiSessionGoalSchema,
  nibiSessionGoalVerificationSchema,
  nibiSessionGoalVerificationTimelineSchema,
  nibiSessionInfoSchema,
  nibiSessionKindSchema,
  nibiSessionModeSchema,
  nibiSessionRuntimeStateSchema,
  nibiSessionStatusSchema,
  nibiToolStateSchema,
  nibiWorkspaceRefSchema,
} from "../nibi-protocol-legacy-types.js";

export * from "../localTtft.js";
export {
  hookExecutionProjectionSchema,
  hookInvocationRowSchema,
  type HookExecutionProjection,
  type HookInvocationRow,
} from "../nibi-protocol-v4/rows.js";

export {
  sessionsIndexReconcileParamsSchema,
  sessionsIndexReconcileResultSchema,
  type SessionsIndexReconcileParams,
  type SessionsIndexReconcileResult,
} from "../nibi-protocol-v4/sessions-index.js";

export const NIBI_PROTOCOL_NAME = "NIBI Protocol" as const;
export const NIBI_PROTOCOL_VERSION = 1 as const;
// V4 wire 与 legacy 主协议并存；禁止为了 V4 physical framing 改写 legacy 版本。
export const NIBI_PROTOCOL_V4_WIRE_VERSION = 3 as const;
export const nibiRuntimeCapabilitiesSchema = z.object({
  historyFirst: z.boolean().optional(),
  independentPlanState: z.boolean().optional(),
  /** CLI 是否接受选区引用上的 comment/agent 并原样写入模型文本（选区批注）。 */
  conversationQuoteComment: z.boolean().optional(),
  /** CLI 是否支持会话 cwd 与 workspace 不同（受管 worktree 任务）。 */
  worktreeCwd: z.boolean().optional(),
});
export const nibiProtocolErrorCodes = {
  sessionUnavailable: -32004,
} as const;

const nonEmptyString = z.string().trim().min(1);
const jsonObjectSchema = z.record(z.string(), z.unknown());
const timestampMsSchema = z.number().int().nonnegative();
const protocolInstantSchema = z.union([timestampMsSchema, nonEmptyString, z.date()]);

// Tool result display 不受模型文本 budget 约束；Node REPL 图片必须在 Agent/App 协议边界
// 做严格限长，避免截图把 continuous 或 replayable 消息扩成无界载荷。
export const nibiNodeReplImageToolResultDisplaySchema = z
  .object({
    kind: z.literal("node_repl_images"),
    images: z
      .array(
        z
          .object({
            base64: z
              .string()
              .min(1)
              .max(200 * 1024),
            mimeType: z.string().regex(/^image\/[a-z0-9.+-]+$/iu),
          })
          .strict(),
      )
      .min(1)
      .max(2),
    truncated: z.boolean().optional(),
    source: z.literal("browser_turn_end").optional(),
  })
  .strict();

// 同理：CreateWorkflow 的类型检查诊断也是 display 通道，必须在协议边界限长，
// 避免大量诊断把 continuous/replayable 消息扩成无界载荷。
// causalityGraph 在工具输出边界已限长，这里镜像同一组上界（与 v4 rows 保持一致）。
// 图的词汇表刻意很小：step 卡片 + actor 车道 + 一种箭头（runs after，`back` 只标回边）+
// 返回物标记。分析器的 kind / certainty / exact / region 不进载荷。
// 名字只在运行时成形（`` agent(`研究员${i + 1}`) ``）时静态能拿到的形状：第一个洞之前的
// 字面量（head）与最后一个洞之后的字面量（tail）。至少一个在场，两者都已 trim 且含实义字符。
// Bug 修复：这两个字段随 0a8b059f40 落进 contracts 与 v4 镜像，v3 这份漏改——.strict()
// 之下带插值名的工作流会让整个 display 验证失败、图整块消失，所以这里必须与 v4 逐字段对齐。
const nibiWorkflowNamePatternSchema = z
  .object({
    head: z.string().min(1).max(128).optional(),
    tail: z.string().min(1).max(128).optional(),
  })
  .strict();

// 一条边 = runs after；step 边与阶段边同形，`back` 只标循环回边。
const nibiWorkflowEdgeSchema = z
  .object({
    from: z.string().min(1).max(64),
    to: z.string().min(1).max(64),
    back: z.literal(true).optional(),
  })
  .strict();

const nibiCreateWorkflowCausalityGraphDisplaySchema = z
  .object({
    steps: z
      .array(
        z
          .object({
            id: z.string().min(1).max(64),
            // `hole`：开着的留白自己的站点（docs/dynamic-workflow/presentation.md「Holes on the timeline」）；镜像 v4。
            kind: z.enum(["ask", "world-read", "hole"]),
            label: z.string().min(1).max(128),
            // 内联 `agent()` receiver 让 label 落到兜底串时，那个名字的静态形状。
            labelPattern: nibiWorkflowNamePatternSchema.optional(),
            line: z.number().int().positive().optional(),
            column: z.number().int().positive().optional(),
            lane: z.string().min(1).max(64),
            lanes: z.array(z.string().min(1).max(64)).max(32).optional(),
            // 展开自的站点 id，只出现在 may-set 车道展开的拷贝上（实时叠加的关联键）；
            // 加字段是 additive 的，不带它的旧载荷照常通过 .strict()。
            source: z.string().min(1).max(64).optional(),
            // 作者用 `phase("…")` 标记划入的阶段。
            // 与图的 phases / phaseEdges / exits 同进同退：全在场或全缺席。
            phase: z.string().min(1).max(64).optional(),
            repeat: z.enum(["stack", "serial"]).optional(),
            // 这个站点是某次补全写进来的：值是那个留白的站点 id；镜像 v4。
            fill: z.string().min(1).max(64).optional(),
          })
          .strict(),
      )
      .max(64),
    lanes: z
      .array(
        z
          .object({
            id: z.string().min(1).max(64),
            name: z.string().min(1).max(128).optional(),
            // `name` 缺席而 agent() 首参是带洞的模板串时的静态形状；与 name 互斥。
            namePattern: nibiWorkflowNamePatternSchema.optional(),
            line: z.number().int().positive().optional(),
            column: z.number().int().positive().optional(),
          })
          .strict(),
      )
      .max(32),
    // 参与者与交接；镜像 v4。
    participants: z
      .array(
        z
          .object({
            id: z.string().min(1).max(64),
            phase: z.string().min(1).max(64),
            lane: z.string().min(1).max(64),
            steps: z.array(z.string().min(1).max(64)).min(1).max(64),
            member: z
              .object({ index: z.number().int().nonnegative(), of: z.number().int().positive() })
              .strict()
              .optional(),
            many: z.literal(true).optional(),
          })
          .strict(),
      )
      .max(64),
    handoffs: z
      .array(
        nibiWorkflowEdgeSchema
          .extend({ types: z.array(z.string().min(1).max(128)).min(1).max(8).optional() })
          .strict(),
      )
      .max(256),
    // 阶段词汇表：作者施加的分组结构，主画面以它为节点。与 phaseEdges / exits / Step.phase
    // 全有或全无——零标记脚本全缺席，UI 据此退回 step/车道视图。零成员阶段也在表里。
    // `unphased` 无 name，显示名由 UI 本地化。
    phases: z
      .array(
        z
          .object({
            id: z.string().min(1).max(64),
            name: z.string().min(1).max(128).optional(),
            line: z.number().int().positive().optional(),
            column: z.number().int().positive().optional(),
            // 进入本阶段时还在跑的其他阶段（它们的 strand 尚未 join），阶段表序，不含自己，
            // 为空时缺席。是节点事实而不是边——控制没有从那里转移过来，所以不进 phaseEdges。
            // 时间轴据此把相邻阶段折成一条分叉的「带」，侧栏迷你轨道画成双线段。
            alongside: z.array(z.string().min(1).max(64)).min(1).max(32).optional(),
            // 这个阶段是某次补全写进来的：值是那个留白的站点 id；镜像 v4。
            fill: z.string().min(1).max(64).optional(),
          })
          .strict(),
      )
      .max(32)
      .optional(),
    phaseEdges: z.array(nibiWorkflowEdgeSchema).max(128).optional(),
    // 阶段流（docs/dynamic-workflow/presentation.md「Streams」）：两端互为 alongside 的 data 边，
    // 只有 {from, to}——不是 runs after，不进 phaseEdges、不带 back。与词汇表同进同退。
    phaseStreams: z
      .array(z.object({ from: z.string().min(1).max(64), to: z.string().min(1).max(64) }).strict())
      .max(128)
      .optional(),
    // 还开着的留白，源码序（docs/dynamic-workflow/authoring.md「Holes」）；镜像 v4。
    holes: z
      .array(
        z
          .object({
            siteId: z.string().min(1).max(64),
            name: z.string().min(1).max(128),
            type: z.string().min(1).max(128),
            phase: z.string().min(1).max(64).optional(),
            tail: z.boolean().optional(),
          })
          .strict(),
      )
      .max(32)
      .optional(),
    // 控制流可在其后正常完成的阶段（阶段视图的「阶段 → 返回物」箭头）；组内可为空数组。
    exits: z.array(z.string().min(1).max(64)).max(32).optional(),
    sink: z.array(z.string().min(1).max(64)).max(64).optional(),
    truncated: z.boolean().optional(),
  })
  .strict();

export const nibiCreateWorkflowToolResultDisplaySchema = z
  .object({
    kind: z.literal("create_workflow"),
    ok: z.boolean(),
    errorCount: z.number().int().nonnegative(),
    diagnostics: z
      .array(
        z
          .object({
            line: z.number().int().nonnegative(),
            column: z.number().int().nonnegative(),
            code: z.number().int().nonnegative(),
            message: z.string().min(1).max(2_048),
          })
          .strict(),
      )
      .max(100),
    causalityGraph: nibiCreateWorkflowCausalityGraphDisplaySchema.optional(),
    truncated: z.boolean().optional(),
    // FillWorkflowHole 行补的是哪处留白（docs/dynamic-workflow/presentation.md「The fill row」）；镜像 v4。
    // 修复原因：dwf-recursive 只给 contracts 与 v4 加了留白字段，v3 的 .strict() 拒掉整条 tool.updated，
    // 桌面端 v3 订阅于是把含留白的 CreateWorkflow / FillWorkflowHole 结果当无效事件丢掉。
    fill: z
      .object({
        siteId: z.string().min(1).max(64),
        name: z.string().min(1).max(128),
        draftPath: z.string().min(1).max(1_024).optional(),
        line: z.number().int().positive().optional(),
      })
      .strict()
      .optional(),
  })
  .strict();

const nibiToolResultObjectSchema = jsonObjectSchema.superRefine((result, context) => {
  const display = result.display;
  if (typeof display !== "object" || display === null || Array.isArray(display)) {
    return;
  }
  const kind = (display as Record<string, unknown>).kind;
  const schemaByKind: Record<string, z.ZodTypeAny> = {
    node_repl_images: nibiNodeReplImageToolResultDisplaySchema,
    create_workflow: nibiCreateWorkflowToolResultDisplaySchema,
    bash_output: bashOutputDisplaySchema,
  };
  const schema = typeof kind === "string" ? schemaByKind[kind] : undefined;
  if (!schema) return;
  const parsed = schema.safeParse(display);
  if (parsed.success) return;
  for (const issue of parsed.error.issues) {
    context.addIssue({ ...issue, path: ["display", ...issue.path] });
  }
});

export const nibiProtocolRequestIdSchema = z.union([z.string(), z.number().int()]);
export type NibiProtocolRequestId = z.infer<typeof nibiProtocolRequestIdSchema>;

// 远程历史附件仅通过现有连接的私有反向频道传输，单块保持在 RPC 帧预算内。
export const TOPIC_RESOURCE_RELAY_CHUNK_BYTES = 384 * 1024;
export const TOPIC_RESOURCE_RELAY_CHANNEL = "host-topic-resource";
export const nibiTopicResourceRelayRequestSchema = nibiTopicResourceReadParamsSchema
  .extend({
    workspacePath: z.string().min(1).max(4096),
    workspaceIdentity: z.string().min(1).max(4096),
    remoteSessionId: z.string().min(1).max(256),
    trace: nibiProtocolTraceSchema.optional(),
  })
  .strict();
export type NibiTopicResourceRelayRequest = z.infer<typeof nibiTopicResourceRelayRequestSchema>;
export const nibiTopicResourceRelayKeySchema = nibiTopicResourceCancelParamsSchema;
export const nibiTopicResourceRelayChunkRequestSchema = nibiTopicResourceRelayKeySchema
  .extend({
    index: z.number().int().nonnegative(),
  })
  .strict();
export const nibiTopicResourceRelayMetadataSchema = z
  .object({
    fileName: z.string().min(1).max(1024),
    mime: z.string().min(1).max(256),
    bytes: z.number().int().min(0).max(PROTOCOL_V4_LIMITS.attachmentMaxBytes),
    totalChunks: z
      .number()
      .int()
      .min(0)
      .max(Math.ceil(PROTOCOL_V4_LIMITS.attachmentMaxBytes / TOPIC_RESOURCE_RELAY_CHUNK_BYTES)),
    checksum: z.string().regex(/^sha256:[a-f0-9]{64}$/),
  })
  .strict();
export const nibiTopicResourceRelayChunkSchema = z
  .object({
    dataBase64: z.string().max((TOPIC_RESOURCE_RELAY_CHUNK_BYTES / 3) * 4),
  })
  .strict();

export const nibiProtocolRequestSchema = z
  .object({
    id: nibiProtocolRequestIdSchema,
    method: nonEmptyString,
    params: z.unknown().optional(),
    trace: nibiProtocolTraceSchema.optional(),
  })
  .strict();
export type NibiProtocolRequest = z.infer<typeof nibiProtocolRequestSchema>;

export const nibiProtocolNotificationSchema = z
  .object({
    method: nonEmptyString,
    params: z.unknown().optional(),
    trace: nibiProtocolTraceSchema.optional(),
  })
  .strict();
export type NibiProtocolNotification = z.infer<typeof nibiProtocolNotificationSchema>;

export const nibiProtocolResponseSchema = z
  .object({
    id: nibiProtocolRequestIdSchema,
    result: z.unknown(),
  })
  .strict();
export type NibiProtocolResponse = z.infer<typeof nibiProtocolResponseSchema>;

export const nibiProtocolErrorSchema = z
  .object({
    id: nibiProtocolRequestIdSchema,
    error: z
      .object({
        code: z.number().int(),
        message: nonEmptyString,
        data: z.unknown().optional(),
      })
      .strict(),
  })
  .strict();
export type NibiProtocolError = z.infer<typeof nibiProtocolErrorSchema>;

export const nibiProtocolMessageSchema = z.union([
  nibiProtocolRequestSchema,
  nibiProtocolNotificationSchema,
  nibiProtocolResponseSchema,
  nibiProtocolErrorSchema,
]);
export type NibiProtocolMessage = z.infer<typeof nibiProtocolMessageSchema>;

export const nibiProtocolNotifications = {
  storageStartup: "startup/storageState",
  providerRuntimeHeadersCancelled: "interaction/providerRuntimeHeadersCancelled",
  mcpTelemetry: "process/mcpTelemetry",
  mcpResourceSamples: "process/mcpResourceSamples",
  toolExecResource: "process/toolExecResource",
  pluginOperationProgress: "plugins/operationProgress",
  processResourceSample: "process/resourceSample",
  processNetworkRequests: "process/networkRequests",
} as const;

/** 启动控制面独立于 task stream；数据库身份不可携带路径/凭据。 */
export const nibiStorageStartupStateSchema = z
  .object({
    schemaVersion: z.literal(1),
    attemptId: z.string().min(1).max(128),
    sequence: z.number().int().positive(),
    databaseId: z.string().min(1).max(128),
    databaseKind: z.enum(["session", "tasks-index"]),
    phase: z.enum(["checking", "waiting_for_lock", "migrating", "committing", "ready", "failed"]),
    // 包含锁内、版本 SQL 之前的可选 lastAppliedMigrationId；旧通知仍可解析。
    migration: databaseMigrationFactsSchema.optional(),
    elapsedMs: z.number().nonnegative().finite(),
    completed: z.number().int().nonnegative().optional(),
    total: z.number().int().nonnegative().optional(),
    errorCode: databaseStartupErrorCodeSchema.optional(),
    ...databaseStartupErrorDetailsSchema.shape,
  })
  .strict()
  .superRefine((state, context) => {
    if (state.phase === "failed" && !state.errorCode)
      context.addIssue({ code: "custom", message: "failed requires errorCode" });
  });
export type NibiStorageStartupState = z.infer<typeof nibiStorageStartupStateSchema>;

const nibiMcpTelemetryPlatformSchema = z.enum([
  "aix",
  "android",
  "darwin",
  "freebsd",
  "haiku",
  "linux",
  "netbsd",
  "openbsd",
  "sunos",
  "win32",
  "cygwin",
]);
const nibiMcpTelemetryArchSchema = z.enum([
  "arm",
  "arm64",
  "ia32",
  "loong64",
  "mips",
  "mipsel",
  "ppc",
  "ppc64",
  "riscv64",
  "s390",
  "s390x",
  "x64",
]);
const nibiMcpTelemetryBaseSchema = z
  .object({
    arch: nibiMcpTelemetryArchSchema,
    occurredAt: z.number().int().nonnegative(),
    platform: nibiMcpTelemetryPlatformSchema,
  })
  .strict();
const nibiMcpProcessTelemetryBaseShape = {
  mcpId: z
    .string()
    .regex(
      /^(?:builtin:(?:[A-Za-z0-9._~-]|%[0-9A-F]{2})+(?::(?:[A-Za-z0-9._~-]|%[0-9A-F]{2})+)*|(?:plugin|custom):[a-f0-9]{12})$/,
    ),
  mcpInstanceId: nonEmptyString,
  mcpIsolation: z.enum(["session", "workspace"]),
  mcpSource: z.enum(["builtin", "plugin", "custom"]),
} as const;

export const nibiMcpTelemetryEventSchema = z.discriminatedUnion("kind", [
  nibiMcpTelemetryBaseSchema
    .extend({
      kind: z.literal("process_start"),
      ...nibiMcpProcessTelemetryBaseShape,
    })
    .strict(),
  nibiMcpTelemetryBaseSchema
    .extend({
      kind: z.literal("process_crash"),
      ...nibiMcpProcessTelemetryBaseShape,
      affectedSessionCount: z.number().int().nonnegative().max(10_000),
      exitCode: z.number().int().nullable(),
      signal: nonEmptyString.nullable(),
      uptimeMs: z.number().finite().nonnegative().max(Number.MAX_SAFE_INTEGER),
    })
    .strict(),
  nibiMcpTelemetryBaseSchema
    .extend({
      kind: z.literal("session_startup"),
      configuredCount: z.number().int().nonnegative().max(10_000),
      connectedCount: z.number().int().nonnegative().max(10_000),
      failedCount: z.number().int().nonnegative().max(10_000),
      processCount: z.number().int().nonnegative().max(10_000),
      sessionId: nonEmptyString,
    })
    .strict(),
  nibiMcpTelemetryBaseSchema
    .extend({
      kind: z.literal("memory"),
      ...nibiMcpProcessTelemetryBaseShape,
      memoryKb: z.number().finite().nonnegative().max(Number.MAX_SAFE_INTEGER),
      memoryScope: z.enum(["process_tree", "direct_process"]),
      orphanSuspected: z.boolean(),
      ownerSessionCount: z.number().int().nonnegative().max(10_000),
      unownedSeconds: z.number().finite().nonnegative().max(Number.MAX_SAFE_INTEGER),
    })
    .strict(),
]);
export type NibiMcpTelemetryEvent = z.infer<typeof nibiMcpTelemetryEventSchema>;

/** MCP 每五分钟只探测一次，周期由生产者与设备总量过期判据共用。 */
export const NIBI_MCP_RESOURCE_SAMPLE_INTERVAL_MS = 5 * 60_000;

export const nibiMcpResourceSampleSchema = z
  .object({
    mcpId: nibiMcpProcessTelemetryBaseShape.mcpId,
    instanceToken: z.string().regex(/^[A-Za-z0-9_-]{8,64}$/),
    sampledAt: z.number().int().nonnegative(),
    intervalMs: z.number().finite().positive(),
    processCount: z.number().int().positive().max(100_000),
    rssKbTotal: z.number().finite().nonnegative().max(Number.MAX_SAFE_INTEGER),
    rssKbMaxProcess: z.number().finite().nonnegative().max(Number.MAX_SAFE_INTEGER),
    cpuTimeMsDelta: z.number().finite().nonnegative().max(Number.MAX_SAFE_INTEGER),
    uptimeMinutes: z.number().int().nonnegative(),
    platform: nibiMcpTelemetryPlatformSchema,
    arch: nibiMcpTelemetryArchSchema,
    logicalCpuCount: z.number().int().positive().max(4_096),
    totalMemoryGb: z.number().int().nonnegative().max(1_048_576),
  })
  .strict();
export type NibiMcpResourceSample = z.infer<typeof nibiMcpResourceSampleSchema>;
// 通知输入有界；main 另按每个上报窗口的 32 个 MCP 分组执行事件额度。
export const nibiMcpResourceSamplesSchema = z.array(nibiMcpResourceSampleSchema).max(1_024);

export const BASH_RESOURCE_SAMPLE_INTERVAL_MS = 15_000;
export const BASH_RESOURCE_MAX_SAMPLES = 20;

/** Bash 子进程的有界完成事实；禁止命令、路径与会话标识进入遥测旁路。 */
export const nibiToolExecResourceSchema = z
  .object({
    // 同一完成事实可能经多个 Host 转发；随机标识仅供 main 去重，旧 CLI 缺字段仍兼容。
    completionToken: z.string().uuid().optional(),
    platform: nibiMcpTelemetryPlatformSchema,
    toolName: z.literal("bash"),
    durationMs: z.number().finite().min(BASH_RESOURCE_SAMPLE_INTERVAL_MS),
    exitKind: z.enum(["completed", "timeout", "killed", "error"]),
    treeRssKbPeak: z.number().finite().nonnegative().optional(),
    treeCpuTimeMs: z.number().finite().nonnegative().optional(),
    sampleCount: z.number().int().nonnegative().max(BASH_RESOURCE_MAX_SAMPLES),
    cliRssKb: z.number().finite().nonnegative(),
    systemFreeMemoryKb: z.number().finite().nonnegative(),
  })
  .strict();
export type NibiToolExecResource = z.infer<typeof nibiToolExecResourceSchema>;

export const nibiProcessResourceSampleSchema = z
  .object({
    platform: z.enum([
      "aix",
      "android",
      "darwin",
      "freebsd",
      "haiku",
      "linux",
      "netbsd",
      "openbsd",
      "sunos",
      "win32",
      "cygwin",
    ]),
    arch: z.enum([
      "arm",
      "arm64",
      "ia32",
      "loong64",
      "mips",
      "mipsel",
      "ppc",
      "ppc64",
      "riscv64",
      "s390",
      "s390x",
      "x64",
    ]),
    logicalCpuCount: z.number().int().positive().max(4_096),
    intervalMs: z
      .number()
      .int()
      .positive()
      .max(7 * 24 * 60 * 60 * 1_000),
    cpuCores: z.number().finite().nonnegative().max(4_096),
    cpuPercent: z.number().finite().nonnegative().max(100_000),
    rssKb: z.number().finite().nonnegative().max(Number.MAX_SAFE_INTEGER),
    /**
     * 以下四项为遥测新增字段，全部可选：旧 CLI 发来的样本仍能通过校验，因此
     * **不递增协议握手版本号**（握手版本是兼容性开关，不是字段版本）。
     */
    heapUsedKb: z.number().finite().nonnegative().max(Number.MAX_SAFE_INTEGER).optional(),
    uptimeMinutes: z
      .number()
      .int()
      .nonnegative()
      .max(10 * 365 * 24 * 60)
      .optional(),
    totalMemoryGb: z.number().int().nonnegative().max(1_048_576).optional(),
    /**
     * CLI 进程启动时随机生成的实例标识，仅供 app 侧 main 统计「同时存活几个 CLI 进程」
     * 与「最大单进程 RSS」。不进 ARMS 属性、不含 pid。收紧字符集是隐私红线的机械保障：
     * 路径、workspace 标识这类内容不可能通过校验。
     */
    instanceToken: z
      .string()
      .regex(/^[A-Za-z0-9_-]{8,64}$/)
      .optional(),
  })
  .strict();
export type NibiProcessResourceSample = z.infer<typeof nibiProcessResourceSampleSchema>;

export const nibiProcessChildProcessesParamsSchema = z.object({}).strict();
export const nibiProcessChildProcessSchema = z
  .object({
    pid: z.number().int().positive(),
    serverName: nonEmptyString,
    mcpSource: z.enum(["builtin", "plugin", "custom"]),
    /** 官方/第三方插件的插件名（`plugin:<name>:<key>` 的 name，或官方 host MCP 对应插件）；custom 无 */
    pluginName: nonEmptyString.optional(),
  })
  .strict();
export const nibiProcessChildProcessesResultSchema = z
  .object({
    processes: z.array(nibiProcessChildProcessSchema).max(10_000),
  })
  .strict();
export type NibiProcessChildProcess = z.infer<typeof nibiProcessChildProcessSchema>;
export type NibiProcessChildProcessesResult = z.infer<typeof nibiProcessChildProcessesResultSchema>;

export type NibiDeliveryKind = z.infer<typeof nibiDeliveryKindSchema>;
// TurnStarted 与持久 message 必须共用同一来源词表；否则 live event 能通过而 cold
// message 在 app/agent 边界被拒绝，造成 continuous/replayable 语义分叉。
// 持久消息与输入沿用同一 source schema；agent_listing_delta 只作 provider context，不触发新 turn。
const nibiTurnInputSourceSchema = legacyNibiSyntheticUserMessageSourceSchema;
export const nibiSessionPersistenceSchema = z.enum(["immediate", "deferred"]);
export type NibiSessionPersistence = z.infer<typeof nibiSessionPersistenceSchema>;
export type NibiWorkspaceRef = z.infer<typeof nibiWorkspaceRefSchema>;
export const nibiPermissionOptionSchema = z
  .object({
    optionId: nonEmptyString,
    kind: nonEmptyString,
    name: nonEmptyString,
    description: z.string().optional(),
    response: nibiPermissionResponseSchema,
  })
  .strict();

const nibiProtocolMcpEntrySchema = z
  .object({
    name: nonEmptyString,
    value: z.string(),
  })
  .strict();

const nibiProtocolMcpOAuthSchema = z.union([
  z
    .object({
      type: z.literal("client_credentials"),
      clientId: nonEmptyString,
      clientSecret: nonEmptyString,
      clientName: nonEmptyString.optional(),
      scope: z.string().optional(),
    })
    .strict(),
  z
    .object({
      type: z.literal("authorization_code"),
      clientId: nonEmptyString.optional(),
      clientSecret: nonEmptyString.optional(),
      clientName: nonEmptyString.optional(),
      redirectPath: nonEmptyString.optional(),
      scope: z.string().optional(),
    })
    .strict(),
]);

export const nibiProtocolMcpServerSchema = z.union([
  z
    .object({
      name: nonEmptyString,
      command: nonEmptyString,
      args: z.array(z.string()),
      env: z.array(nibiProtocolMcpEntrySchema),
      isolation: z.enum(["session", "workspace"]).optional(),
      protocolVersion: z.enum(["legacy", "auto", "2026-07-28"]).optional(),
      alwaysLoad: z.boolean().optional(),
      timeoutMs: z.number().int().positive().optional(),
    })
    .strict(),
  z
    .object({
      name: nonEmptyString,
      type: z.enum(["http", "sse"]),
      url: nonEmptyString,
      headers: z.array(nibiProtocolMcpEntrySchema),
      oauth: nibiProtocolMcpOAuthSchema.optional(),
      isolation: z.enum(["session", "workspace"]).optional(),
      protocolVersion: z.enum(["legacy", "auto", "2026-07-28"]).optional(),
      alwaysLoad: z.boolean().optional(),
      timeoutMs: z.number().int().positive().optional(),
    })
    .strict(),
]);
export type NibiProtocolMcpServer = z.infer<typeof nibiProtocolMcpServerSchema>;

export const nibiMcpServerStatusKindSchema = z.enum([
  "connecting",
  "connected",
  "disabled",
  "disconnected",
  "failed",
  "untrusted",
]);
export const MCP_SERVER_FAILURE_KINDS = [
  "config_invalid",
  "runtime_unavailable",
  "process_start_failed",
  "network_unreachable",
  "connection_timeout",
  "protocol_negotiation_failed",
  "tool_list_failed",
  "unexpected_disconnect",
  "oauth_authorization_failed",
  "official_origin_untrusted",
  "not_authenticated",
  "coding_plan_required",
  "server_not_found",
  "server_unavailable",
  "rate_limited",
  "server_internal_error",
  "protocol_error",
  "status_unavailable",
  "connection_failed",
] as const;
export const mcpServerFailureKindSchema = z.enum(MCP_SERVER_FAILURE_KINDS);
export type McpServerFailureKind = z.infer<typeof mcpServerFailureKindSchema>;
export const nibiMcpServerStatusSnapshotSchema = z
  .object({
    status: nibiMcpServerStatusKindSchema,
    transport: z.enum(["stdio", "http", "sse"]),
    toolCount: z.number().int().nonnegative(),
    updatedAt: nonEmptyString,
    error: z.string().optional(),
    failureKind: mcpServerFailureKindSchema.optional(),
    serverRequestId: nonEmptyString.optional(),
    protocolEra: z.enum(["legacy", "modern"]).optional(),
    authorization: z
      .object({
        type: z.literal("oauth_authorization_code"),
        authorizationUrl: nonEmptyString,
        startedAt: nonEmptyString,
      })
      .strict()
      .optional(),
  })
  .strict();
export type NibiMcpServerStatusSnapshot = z.infer<typeof nibiMcpServerStatusSnapshotSchema>;

export const nibiMcpListModeSchema = z.enum(["connect", "status"]);
export type NibiMcpListMode = z.infer<typeof nibiMcpListModeSchema>;

export const nibiMcpListParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    mcpServers: z.array(nibiProtocolMcpServerSchema).optional(),
    mode: nibiMcpListModeSchema.default("connect"),
  })
  .strict();
export const nibiMcpListResultSchema = z
  .object({
    statuses: z.record(z.string(), nibiMcpServerStatusSnapshotSchema),
  })
  .strict();
export type NibiMcpListResult = z.infer<typeof nibiMcpListResultSchema>;

// 插件 UI：UI 发起的 MCP 资源读取与工具调用，
// 按 pluginId 限定 server 归属，agent 侧 fail closed。
export const nibiMcpUiOpenInstanceParamsSchema = z
  .object({
    accountContext: z.string().max(256).optional(),
    workspace: nibiWorkspaceRefSchema,
    sessionId: nonEmptyString,
    pluginId: nonEmptyString,
    serverName: nonEmptyString,
    scopeId: nonEmptyString.max(4096),
    resourceUri: nonEmptyString.max(2048),
    ownerWebContentsId: z.number().int().positive(),
  })
  .strict();
export const nibiMcpUiOpenInstanceResultSchema = mcpAppInstanceSchema;
export type NibiMcpUiOpenInstanceParams = z.infer<typeof nibiMcpUiOpenInstanceParamsSchema>;
const nibiMcpUiPluginScopeShape = {
  instance: mcpAppInstanceSchema,

  workspace: nibiWorkspaceRefSchema,
  sessionId: nonEmptyString,
  pluginId: nonEmptyString,
  serverName: nonEmptyString,
};
export const nibiMcpUiCloseInstanceParamsSchema = z
  .object({ ...nibiMcpUiPluginScopeShape, onlyIfIdle: z.boolean().optional() })
  .strict();
export const nibiMcpUiCloseInstanceResultSchema = z.object({ closed: z.boolean() }).strict();
export const nibiMcpReadResourceParamsSchema = z
  .object({ ...nibiMcpUiPluginScopeShape, uri: nonEmptyString.max(2048) })
  .strict();
export type NibiMcpReadResourceParams = z.infer<typeof nibiMcpReadResourceParamsSchema>;
export const nibiMcpResourceContentSchema = z
  .object({
    uri: z.string(),
    mimeType: z.string().optional(),
    text: z.string().optional(),
    blob: z.string().optional(),
    _meta: z.record(z.string(), z.unknown()).optional(),
  })
  .strict();
export const nibiMcpReadResourceResultSchema = z
  .object({ contents: z.array(nibiMcpResourceContentSchema) })
  .strict();
export type NibiMcpReadResourceResult = z.infer<typeof nibiMcpReadResourceResultSchema>;

/**
 * 插件页面发起的 `resources/read` 代理。
 * 与 `mcp/readResource`（宿主取 ui:// HTML）参数同形，但结果去掉 `_meta`、受 8 MiB 与 mimeType 白名单约束。
 */
export const nibiMcpUiReadResourceParamsSchema = nibiMcpReadResourceParamsSchema;
export type NibiMcpUiReadResourceParams = z.infer<typeof nibiMcpUiReadResourceParamsSchema>;
export const nibiMcpUiResourceContentSchema = z
  .object({
    uri: z.string(),
    mimeType: z.string().optional(),
    text: z.string().optional(),
    blob: z.string().optional(),
  })
  .strict();
export const nibiMcpUiReadResourceResultSchema = z
  .object({ contents: z.array(nibiMcpUiResourceContentSchema) })
  .strict();
export type NibiMcpUiReadResourceResult = z.infer<typeof nibiMcpUiReadResourceResultSchema>;

export const nibiMcpUiSamplingParamsSchema = z
  .object({
    ...nibiMcpUiPluginScopeShape,
    operationId: nonEmptyString.max(128),
    request: mcpAppsSamplingParamsSchema,
  })
  .strict();
export const nibiMcpUiCancelSamplingParamsSchema = z
  .object({ ...nibiMcpUiPluginScopeShape, operationId: nonEmptyString.max(128) })
  .strict();
export const nibiMcpUiSamplingResultSchema = mcpAppsSamplingResultSchema;
export type NibiMcpUiSamplingParams = z.infer<typeof nibiMcpUiSamplingParamsSchema>;
export type NibiMcpUiCancelSamplingParams = z.infer<typeof nibiMcpUiCancelSamplingParamsSchema>;

export const nibiMcpUiCallToolParamsSchema = z
  .object({
    ...nibiMcpUiPluginScopeShape,
    toolName: nonEmptyString,
    arguments: z.record(z.string(), z.unknown()).optional(),
    /** 宿主生成的调用 id，配合 `mcp/uiCancelCall` 取消进行中的调用。 */
    callId: nonEmptyString.max(128),
  })
  .strict();
export type NibiMcpUiCallToolParams = z.infer<typeof nibiMcpUiCallToolParamsSchema>;
/** 取消页面发起的工具调用（卡片卸载、会话切换）；agent 侧 abort 到 MCP client。 */
export const nibiMcpUiCancelCallParamsSchema = z
  .object({ ...nibiMcpUiPluginScopeShape, callId: nonEmptyString.max(128) })
  .strict();
export type NibiMcpUiCancelCallParams = z.infer<typeof nibiMcpUiCancelCallParamsSchema>;
export const nibiMcpUiCancelCallResultSchema = z.object({ cancelled: z.boolean() }).strict();
export type NibiMcpUiCancelCallResult = z.infer<typeof nibiMcpUiCancelCallResultSchema>;
/** 页面发起的 resources/list、resources/templates/list、subscribe、unsubscribe 代理。 */
export const nibiMcpUiListResourcesParamsSchema = z
  .object({ ...nibiMcpUiPluginScopeShape, cursor: nonEmptyString.max(2048).optional() })
  .strict();
export type NibiMcpUiListResourcesParams = z.infer<typeof nibiMcpUiListResourcesParamsSchema>;
const nibiMcpUiResourceDescriptorSchema = z
  .object({
    uri: z.string(),
    name: z.string().optional(),
    title: z.string().optional(),
    description: z.string().optional(),
    mimeType: z.string().optional(),
    // MCP Resource 的标准字段；规范把资源级 csp / prefersBorder 放在这里，宿主读 HTML 项缺 _meta 时回退用。
    _meta: z.record(z.string(), z.unknown()).optional(),
  })
  .strict();
export const nibiMcpUiListResourcesResultSchema = z
  .object({
    resources: z.array(nibiMcpUiResourceDescriptorSchema),
    nextCursor: z.string().optional(),
  })
  .strict();
export type NibiMcpUiListResourcesResult = z.infer<typeof nibiMcpUiListResourcesResultSchema>;
export const nibiMcpUiListResourceTemplatesResultSchema = z
  .object({
    resourceTemplates: z.array(
      z
        .object({
          uriTemplate: z.string(),
          name: z.string().optional(),
          title: z.string().optional(),
          description: z.string().optional(),
          mimeType: z.string().optional(),
        })
        .strict(),
    ),
    nextCursor: z.string().optional(),
  })
  .strict();
export type NibiMcpUiListResourceTemplatesResult = z.infer<
  typeof nibiMcpUiListResourceTemplatesResultSchema
>;
/** 订阅者身份 = 会话 + 沙箱作用域 + 实例代际（initId）；dispose 只退订本代际，新实例不受影响。 */
export const nibiMcpUiResourceSubscriptionParamsSchema = z
  .object({
    ...nibiMcpUiPluginScopeShape,
    scopeId: nonEmptyString.max(256),
    generation: z.number().int().nonnegative(),
    uri: nonEmptyString.max(2048),
  })
  .strict();
export type NibiMcpUiResourceSubscriptionParams = z.infer<
  typeof nibiMcpUiResourceSubscriptionParamsSchema
>;
export const nibiMcpUiResourceSubscriptionResultSchema = z.object({}).strict();
/**
 * App-Provided Tools：实例身份 = 会话 + 沙箱作用域 + 代际（与资源订阅同一三元组）。
 * 登记按实例整体替换；调用认领 / 回传按 callId 幂等。
 */
const nibiMcpUiAppToolInstanceShape = {
  ...nibiMcpUiPluginScopeShape,
  scopeId: nonEmptyString.max(256),
  generation: z.number().int().nonnegative(),
};
export const nibiMcpUiRegisterAppToolsParamsSchema = z
  .object({
    ...nibiMcpUiAppToolInstanceShape,
    tools: z.array(mcpAppsAppToolDescriptorSchema).max(MCP_APPS_APP_TOOLS_MAX_PER_INSTANCE),
  })
  .strict();
export type NibiMcpUiRegisterAppToolsParams = z.infer<typeof nibiMcpUiRegisterAppToolsParamsSchema>;
export const nibiMcpUiRegisterAppToolsResultSchema = z
  .object({ tools: z.array(z.object({ name: z.string(), modelName: z.string() }).strict()) })
  .strict();
export type NibiMcpUiRegisterAppToolsResult = z.infer<typeof nibiMcpUiRegisterAppToolsResultSchema>;
export const nibiMcpUiUnregisterAppToolsParamsSchema = z
  .object(nibiMcpUiAppToolInstanceShape)
  .strict();
export type NibiMcpUiUnregisterAppToolsParams = z.infer<
  typeof nibiMcpUiUnregisterAppToolsParamsSchema
>;
export const nibiMcpUiUnregisterAppToolsResultSchema = z
  .object({ removed: z.number().int().nonnegative() })
  .strict();
export type NibiMcpUiUnregisterAppToolsResult = z.infer<
  typeof nibiMcpUiUnregisterAppToolsResultSchema
>;
export const nibiMcpUiClaimAppToolCallParamsSchema = z
  .object({
    ...nibiMcpUiAppToolInstanceShape,
    callId: nonEmptyString.max(MCP_APPS_APP_TOOL_CALL_ID_MAX_CHARS),
  })
  .strict();
export type NibiMcpUiClaimAppToolCallParams = z.infer<typeof nibiMcpUiClaimAppToolCallParamsSchema>;
export const nibiMcpUiAppToolAcceptedResultSchema = z.object({ accepted: z.boolean() }).strict();
export type NibiMcpUiAppToolAcceptedResult = z.infer<typeof nibiMcpUiAppToolAcceptedResultSchema>;
export const nibiMcpUiResolveAppToolCallParamsSchema = z
  .object({
    ...nibiMcpUiAppToolInstanceShape,
    callId: nonEmptyString.max(MCP_APPS_APP_TOOL_CALL_ID_MAX_CHARS),
    result: mcpAppsAppToolCallResultSchema.optional(),
    error: z
      .object({ message: z.string().max(MCP_APPS_APP_TOOL_ERROR_MESSAGE_MAX_CHARS) })
      .strict()
      .optional(),
  })
  .strict()
  .refine((value) => (value.result === undefined) !== (value.error === undefined), {
    message: "exactly one of result or error is required",
  });
export type NibiMcpUiResolveAppToolCallParams = z.infer<
  typeof nibiMcpUiResolveAppToolCallParamsSchema
>;
export const nibiMcpUiCallToolResultSchema = z
  .object({
    content: z.array(z.record(z.string(), z.unknown())),
    structuredContent: z.unknown().optional(),
    isError: z.boolean().optional(),
    _meta: z.record(z.string(), z.unknown()).optional(),
  })
  .strict();
export type NibiMcpUiCallToolResult = z.infer<typeof nibiMcpUiCallToolResultSchema>;

export const nibiSessionImportMessageSchema = z
  .object({
    role: z.enum(["user", "assistant"]),
    content: z.string(),
    timestamp: timestampMsSchema.optional(),
  })
  .strict();
export type NibiSessionImportMessage = z.infer<typeof nibiSessionImportMessageSchema>;

export const nibiSessionImportHistorySchema = z.discriminatedUnion("source", [
  z
    .object({
      source: z.literal("claudeCode"),
      title: z.string().optional(),
      createdAt: timestampMsSchema.optional(),
      updatedAt: timestampMsSchema.optional(),
      messages: z.array(nibiSessionImportMessageSchema).min(1),
    })
    .strict(),
  z
    .object({
      source: z.literal("sharedContext"),
      title: z.string().trim().min(1),
      createdAt: timestampMsSchema.optional(),
      markdown: z.string().min(1),
      provenance: z
        .object({
          shareId: z.string().trim().min(1),
          contextId: z.string().trim().min(1).optional(),
          shareUrl: z.string().url().optional(),
          status: z.enum(["pending", "reserved", "attached", "discarded"]).optional(),
          projectionSha256: z.string().regex(/^[0-9a-f]{64}$/u),
          artifactSetSha256: z.string().regex(/^[0-9a-f]{64}$/u),
          formatterVersion: z.literal(1),
          markdownSha256: z.string().regex(/^[0-9a-f]{64}$/u),
          installedArtifacts: z.array(
            z
              .object({
                artifactId: z.string().trim().min(1),
                workspaceRelativePath: z.string().trim().min(1),
              })
              .strict(),
          ),
        })
        .strict(),
    })
    .strict(),
]);
export type NibiSessionImportHistory = z.infer<typeof nibiSessionImportHistorySchema>;

export const nibiThoughtLevelOptionSchema = z
  .object({
    value: nonEmptyString,
    label: nonEmptyString,
    description: z.string().optional(),
  })
  .strict();
export const nibiModelReasoningOptionsSchema = z
  .object({
    levels: z.array(nibiThoughtLevelOptionSchema),
    defaultLevel: nonEmptyString.optional(),
  })
  .strict();
export type NibiModelReasoningOptions = z.infer<typeof nibiModelReasoningOptionsSchema>;

export const nibiModelFormatPropertiesSchema = completeModelPropertiesDataSchema.pick({
  inputFormat: true,
  outputFormat: true,
});
export type NibiModelFormatProperties = z.infer<typeof nibiModelFormatPropertiesSchema>;

export const nibiModelOptionSchema = z
  .object({
    ref: modelSelectionSchema,
    label: nonEmptyString,
    providerLabel: nonEmptyString.optional(),
    description: z.string().optional(),
    contextWindow: z.number().int().positive().optional(),
    maxOutputTokens: z.number().int().positive().optional(),
    reasoning: nibiModelReasoningOptionsSchema.optional(),
    properties: nibiModelFormatPropertiesSchema,
    disabledReason: z.string().optional(),
  })
  .strict();
export type NibiModelOption = z.infer<typeof nibiModelOptionSchema>;

export const nibiAccountAccessSchema = z.discriminatedUnion("planKind", [
  z
    .object({
      type: z.literal("zhipu-account"),
      family: z.enum(["zai", "bigmodel"]),
      planKind: z.literal("start-plan"),
    })
    .strict(),
  z
    .object({
      type: z.literal("zhipu-account"),
      family: z.enum(["zai", "bigmodel"]),
      planKind: z.literal("individual-coding-plan"),
    })
    .strict(),
  z
    .object({
      type: z.literal("zhipu-account"),
      family: z.enum(["zai", "bigmodel"]),
      planKind: z.literal("team-coding-plan"),
      productId: nonEmptyString,
      organizationId: nonEmptyString,
      projectId: nonEmptyString,
    })
    .strict(),
]);
export type NibiAccountAccess = z.infer<typeof nibiAccountAccessSchema>;

/** Active Model 固定的账号访问类别；当前商品和 Team scope 由账号服务在请求期解析。 */
export const nibiProviderAccountAccessSchema = z
  .object({
    type: z.literal("zhipu-account"),
    accountType: z.enum(["zai", "bigmodel"]),
    mode: z.enum(["start-plan", "individual-coding-plan", "team-coding-plan"]),
    entitled: z.boolean(),
  })
  .strict();
export type NibiProviderAccountAccess = z.infer<typeof nibiProviderAccountAccessSchema>;

export type NibiSessionMode = z.infer<typeof nibiSessionModeSchema>;
export type NibiSessionKind = z.infer<typeof nibiSessionKindSchema>;
export type NibiSessionGoal = z.infer<typeof nibiSessionGoalSchema>;

export const nibiSessionTodoItemSchema = z
  .object({
    content: nonEmptyString,
    status: z.enum(["pending", "in_progress", "completed"]),
    priority: z.enum(["high", "medium", "low"]),
  })
  .strict();
export const nibiSessionGoalStatsSchema = z
  .object({
    timeUsedSeconds: z.number().int().nonnegative(),
    tokensUsed: z.number().int().nonnegative(),
    tokenBudget: z.number().int().positive().nullable(),
    contextUsed: z.number().int().nonnegative(),
    contextWindow: z.number().int().nonnegative(),
    toolCallCount: z.number().int().nonnegative(),
    iterationCount: z.number().int().nonnegative(),
  })
  .strict();
export type NibiSessionGoalStats = z.infer<typeof nibiSessionGoalStatsSchema>;
export type NibiSessionGoalVerification = z.infer<typeof nibiSessionGoalVerificationSchema>;
export type NibiSessionGoalVerificationTimeline = z.infer<
  typeof nibiSessionGoalVerificationTimelineSchema
>;

export const nibiSessionTodoGroupSchema = z
  .object({
    id: nonEmptyString,
    source: z.enum(["goal_iteration", "session"]),
    goalIteration: z.number().int().positive().optional(),
    targetId: nonEmptyString.optional(),
    startedAt: timestampMsSchema.optional(),
    updatedAt: timestampMsSchema.optional(),
    todos: z.array(nibiSessionTodoItemSchema),
  })
  .strict();
export type NibiSessionTodoGroup = z.infer<typeof nibiSessionTodoGroupSchema>;

export const nibiSessionSettingsStateSchema = z
  .object({
    model: z
      .object({
        // 未绑定是合法恢复状态；不能为满足协议而伪造模型或阻断历史读取。
        current: modelSelectionSchema.optional(),
        available: z.array(nibiModelOptionSchema),
        lastUsed: modelSelectionSchema.optional(),
      })
      .strict(),
    thoughtLevel: z
      .object({
        enabled: z.boolean(),
        current: nonEmptyString.optional(),
        defaultLevel: nonEmptyString.optional(),
        available: z.array(nibiThoughtLevelOptionSchema),
      })
      .strict(),
    mode: z
      .object({
        current: nibiSessionModeSchema,
      })
      .strict(),
    permission: z
      .object({
        mode: nibiSessionModeSchema.optional(),
        rulesRevision: z.number().int().nonnegative().optional(),
      })
      .strict()
      .optional(),
  })
  .strict();
export type NibiSessionSettingsState = z.infer<typeof nibiSessionSettingsStateSchema>;
export const nibiPendingPermissionSchema = z
  .object({
    requestId: nonEmptyString,
    toolCallId: nonEmptyString,
    toolName: nonEmptyString,
    reason: z.string(),
    riskLevel: z.enum(["low", "medium", "high", "critical"]),
    input: z.unknown().optional(),
    origin: nibiInteractionRequestOriginSchema.optional(),
    options: z.array(nibiPermissionOptionSchema).min(1),
    requestedAt: timestampMsSchema,
  })
  .strict();
export type NibiPendingPermission = z.infer<typeof nibiPendingPermissionSchema>;

export const nibiActiveToolCallSchema = z
  .object({
    toolCallId: nonEmptyString,
    toolName: nonEmptyString,
    status: z.enum(["pending", "running", "completed", "failed", "denied"]),
    startedAt: timestampMsSchema.optional(),
  })
  .strict();
export type NibiActiveToolCall = z.infer<typeof nibiActiveToolCallSchema>;

export const nibiSessionProjectionSchema = z
  .object({
    sessionId: nonEmptyString,
    status: nibiSessionStatusSchema,
    mode: nibiSessionModeSchema,
    turnCount: z.number().int().nonnegative(),
    totalTokenCount: z.number().int().nonnegative(),
    contextUsed: z.number().int().nonnegative(),
    contextWindow: z.number().int().nonnegative(),
    currentTurnId: nonEmptyString.optional(),
    pendingPermissions: z.array(nibiPendingPermissionSchema),
    activeToolCalls: z.array(nibiActiveToolCallSchema),
    backgroundJobs: z.array(jsonObjectSchema),
    target: nibiSessionGoalSchema.nullable().optional(),
    lastError: z
      .object({
        type: nonEmptyString,
        code: nonEmptyString.optional(),
        message: nonEmptyString,
        detail: z.string().optional(),
        attribution: errorAttributionSchema.optional(),
      })
      .strict()
      .optional(),
  })
  .strict();
export type NibiSessionProjection = z.infer<typeof nibiSessionProjectionSchema>;
export type NibiToolState = z.infer<typeof nibiToolStateSchema>;
export const nibiSlashCommandSchema = z
  .object({
    name: nonEmptyString,
    description: z.string(),
    inputHint: z.string().optional(),
    source: z.enum(["builtin", "custom"]).optional(),
  })
  .strict();
export type NibiSessionApiRetryStatus = z.infer<typeof nibiSessionApiRetryStatusSchema>;
export type NibiSessionContextUsage = z.infer<typeof nibiSessionContextUsageSchema>;
export const nibiModelStreamingKindSchema = z.enum([
  "start",
  "finish",
  "error",
  "text_start",
  "text_delta",
  "text_end",
  "reasoning_start",
  "reasoning_delta",
  "reasoning_end",
  "tool_input_start",
  "tool_input_delta",
  "tool_input_end",
  "tool_call",
]);
export const nibiModelStreamingEventPayloadSchema = z
  .object({
    assistantMessageId: z.string().optional(),
    delta: z.string().optional(),
    done: z.boolean().optional(),
    input: z.unknown().optional(),
    kind: nibiModelStreamingKindSchema,
    partId: z.string().optional(),
    providerExecuted: z.boolean().optional(),
    toolCallId: z.string().optional(),
    toolName: z.string().optional(),
  })
  .strict();
export const nibiSessionStateSnapshotSchema = z
  .object({
    protocol: z
      .object({
        name: z.literal(NIBI_PROTOCOL_NAME),
        version: z.literal(NIBI_PROTOCOL_VERSION),
      })
      .strict(),
    session: nibiSessionInfoSchema,
    settings: nibiSessionSettingsStateSchema,
    projection: nibiSessionProjectionSchema,
    runtime: nibiSessionRuntimeStateSchema,
    messages: z.array(nibiMessageWithPartsSchema),
    goalStats: nibiSessionGoalStatsSchema.optional(),
    todos: z.array(nibiSessionTodoItemSchema).optional(),
    todoGroups: z.array(nibiSessionTodoGroupSchema).optional(),
    slashCommands: z.array(nibiSlashCommandSchema).optional(),
  })
  .strict();
export type NibiSessionStateSnapshot = z.infer<typeof nibiSessionStateSnapshotSchema>;

export const nibiEventEnvelopeSchema = z
  .object({
    eventId: nonEmptyString,
    sessionId: nonEmptyString,
    turnId: nonEmptyString.optional(),
    seq: z.number().int().nonnegative(),
    traceId: nonEmptyString.optional(),
    timestamp: timestampMsSchema,
    deliveryKind: nibiDeliveryKindSchema.optional(),
  })
  .strict();

const nibiComputerUseOperationEventBaseSchema = z
  .object({
    eventId: nonEmptyString,
    sequenceNumber: z.number().int().nonnegative(),
    sessionId: nonEmptyString,
    timestamp: timestampMsSchema,
  })
  .strict();

const nibiComputerUseTurnStartedEventSchema = nibiComputerUseOperationEventBaseSchema.extend({
  kind: z.literal("turn-started"),
  turnId: nonEmptyString,
});
const nibiComputerUseTurnCompletedEventSchema = nibiComputerUseOperationEventBaseSchema.extend({
  kind: z.literal("turn-completed"),
  turnId: nonEmptyString,
});
const nibiComputerUseTurnFailedEventSchema = nibiComputerUseOperationEventBaseSchema.extend({
  kind: z.literal("turn-failed"),
  turnId: nonEmptyString,
});
const nibiComputerUseToolScheduledEventSchema = nibiComputerUseOperationEventBaseSchema.extend({
  kind: z.literal("tool-scheduled"),
  turnId: nonEmptyString,
  toolCallId: nonEmptyString,
  toolName: nonEmptyString,
  // 这个 cell 是否在用 Computer Use。只表达布尔事实，不再携带动作名——旧的
  // operationAction 靠从模型源码里抽取动作名得到，SDK 面一变就整体失配（见
  // bootstrap/src/nibi-protocol/computer-use-operation-event.ts 的 usesComputerUse）。
  // 只挂在 scheduled 上：ToolCallStartedPayload 没有 input，start 时已拿不到模型源码。
  computerUse: z.literal(true).optional(),
});
const nibiComputerUseToolStartedEventSchema = nibiComputerUseOperationEventBaseSchema.extend({
  kind: z.literal("tool-started"),
  turnId: nonEmptyString.optional(),
  toolCallId: nonEmptyString,
  toolName: nonEmptyString.optional(),
});
const nibiComputerUseSessionClosedEventSchema = nibiComputerUseOperationEventBaseSchema.extend({
  kind: z.literal("session-closed"),
});

export const nibiComputerUseOperationEventSchema = z.discriminatedUnion("kind", [
  nibiComputerUseTurnStartedEventSchema,
  nibiComputerUseTurnCompletedEventSchema,
  nibiComputerUseTurnFailedEventSchema,
  nibiComputerUseToolScheduledEventSchema,
  nibiComputerUseToolStartedEventSchema,
  nibiComputerUseSessionClosedEventSchema,
]);
export type NibiComputerUseOperationEvent = z.infer<typeof nibiComputerUseOperationEventSchema>;

export const nibiSessionEventTypeSchema = z.enum([
  "session.created",
  "session.resumed",
  "session.updated",
  "session.titleUpdated",
  "session.closed",
  "turn.started",
  "turn.steerQueued",
  "turn.steerDrained",
  "turn.completed",
  "turn.failed",
  "message.upserted",
  "message.removed",
  "part.started",
  "part.delta",
  "part.upserted",
  "part.removed",
  "model.streaming",
  "tool.updated",
  "permission.requested",
  "permission.resolved",
  "userInput.requested",
  "userInput.resolved",
  "checkpoint.created",
  "rewind.triggered",
  "streamRecovery.updated",
]);
export type NibiSessionEventType = z.infer<typeof nibiSessionEventTypeSchema>;

export const nibiProtocolErrorDetailSchema = z
  .object({
    type: nonEmptyString,
    message: nonEmptyString,
    stack: z.string().optional(),
    code: z.string().optional(),
    detail: z.string().optional(),
    underlyingErrorMessage: z.string().optional(),
    underlyingErrorDetail: z.string().optional(),
    attribution: errorAttributionSchema.optional(),
    retryable: z.boolean().optional(),
    data: z.unknown().optional(),
  })
  .strict();
export const nibiSessionCreatedEventPayloadSchema = z
  .object({
    mode: nibiSessionModeSchema,
    contextWindow: z.number().int().nonnegative(),
  })
  .strict();
export const nibiSessionResumedEventPayloadSchema = z
  .object({
    directory: nonEmptyString,
    interruptedToolCount: z.number().int().nonnegative(),
    messageCount: z.number().int().nonnegative(),
    partCount: z.number().int().nonnegative(),
    recoveredCompactTimelineCount: z.number().int().nonnegative().optional(),
    recoveredSteerInputCount: z.number().int().nonnegative().optional(),
    resumedTodoCount: z.number().int().nonnegative().optional(),
  })
  .strict();
export const nibiSessionTitleUpdatedEventPayloadSchema = z
  .object({
    messageID: nonEmptyString.optional(),
    previousTitle: z.string(),
    source: z.enum(["default", "first_input", "generated", "custom"]),
    title: z.string(),
  })
  .strict();
export const nibiTurnStartedEventPayloadSchema = z
  .object({
    // CLI 的高精度执行时间可含小数；漏声明会使 strict 校验丢弃整条开始事件，Bot 因此无法清空上一轮回复。
    executionStartedAt: z.number().nonnegative().optional(),
    turnNumber: z.number().int().nonnegative(),
    input: z.string(),
    inputId: nonEmptyString.optional(),
    queryId: nonEmptyString.optional(),
    inputSource: nibiTurnInputSourceSchema.optional(),
    inputVisibility: nibiMessageVisibilitySchema.optional(),
    executionKind: z.enum(["agent", "controlOnly"]).optional(),
    targetId: nonEmptyString.optional(),
    messageId: nonEmptyString.optional(),
    foregroundExecutionId: nonEmptyString.optional(),
    intent: jsonObjectSchema.optional(),
    originMeta: jsonObjectSchema.optional(),
    // runtime 会透传后台唤醒来源，strict schema 必须同步声明以免丢弃整条事件。
    backgroundSource: z.enum(["bash", "subagent"]).optional(),
    attachments: z.array(jsonObjectSchema).optional(),
  })
  .strict();
const nibiTurnSteerSourceSchema = z.enum(["plan_approval_feedback", "workflow_refine_feedback"]);
const nibiTurnSteerCommandKindSchema = z.enum(["sendText", "sendGoalCommand", "compact"]);
const nibiTurnSteerDeliverySchema = z.enum(["queue", "guide"]);

export const nibiTurnSteerQueuedEventPayloadSchema = z
  .object({
    pendingInputId: nonEmptyString,
    inputId: nonEmptyString.optional(),
    queryId: nonEmptyString.optional(),
    input: z.string(),
    inputPreview: z.string(),
    inputSize: z.number().int().nonnegative(),
    commandKind: nibiTurnSteerCommandKindSchema.optional(),
    source: nibiTurnSteerSourceSchema.optional(),
    toolDisallowlist: z.array(nonEmptyString).optional(),
    delivery: nibiTurnSteerDeliverySchema.optional(),
    targetTurnId: nonEmptyString,
    queueLength: z.number().int().nonnegative(),
    intent: jsonObjectSchema.optional(),
  })
  .strict();
export const nibiTurnSteerDrainedEventPayloadSchema = z
  .object({
    pendingInputIds: z.array(nonEmptyString),
    queryIds: z.array(nonEmptyString).optional(),
    targetTurnId: nonEmptyString,
    injectedMessageIds: z.array(nonEmptyString),
    drainedInputs: z
      .array(
        z
          .object({
            pendingInputId: nonEmptyString,
            messageId: nonEmptyString,
            text: z.string(),
            delivery: nibiTurnSteerDeliverySchema.optional(),
            intent: jsonObjectSchema.optional(),
            toolDisallowlist: z.array(nonEmptyString).optional(),
          })
          .strict(),
      )
      .optional(),
  })
  .strict();
export const nibiTurnCompletedEventPayloadSchema = z
  .object({
    response: z.string(),
    tokenCount: z.number().int().nonnegative(),
    usage: z.unknown().optional(),
    toolCallCount: z.number().int().nonnegative(),
    historyRoundCount: z.number().int().nonnegative().optional(),
    duration: z.number().nonnegative(),
    // runtime turn.completed 会附带 cacheStats，协议 schema 之前漏掉该字段。
    // strict 校验失败会让桌面端丢掉终态事件，表现为消息已完成但 UI 一直没有回复。
    cacheStats: z
      .object({
        totalMessages: z.number().int().nonnegative(),
        cachedMessages: z.number().int().nonnegative(),
        lastCacheHit: z.boolean(),
        cacheReadTokens: z.number().int().nonnegative().optional(),
      })
      .strict()
      .optional(),
    inputId: nonEmptyString.optional(),
    resultType: z.enum([
      "success",
      // "cancelled": 用户主动中断属于正常结束，复用 turn.completed 上报，避免被映射成 turn.failed。
      "cancelled",
      "error_max_turns",
      "error_max_budget",
      "error_during_execution",
      "error_max_tool_calls",
    ]),
    backgroundSubagentResultConsumed: z.boolean().optional(),
  })
  .strict();
export const nibiTurnFailedEventPayloadSchema = z
  .object({
    error: nibiProtocolErrorDetailSchema,
    turnPhase: z.string(),
    inputId: nonEmptyString.optional(),
    backgroundSubagentResultConsumed: z.boolean().optional(),
  })
  .strict();
export const nibiMessageUpsertedEventPayloadSchema = z
  .object({
    content: z.string(),
    attachments: z.array(z.unknown()).optional(),
    toolCalls: z.array(z.unknown()).optional(),
    type: z.string().optional(),
    compactBoundary: z.unknown().optional(),
  })
  .strict();
export const nibiMessageRemovedEventPayloadSchema = z
  .object({
    messageId: nonEmptyString,
    reason: z.string().optional(),
  })
  .strict();
export const nibiMessagePartDeltaEventPayloadSchema = z
  .object({
    messageId: nonEmptyString,
    partId: nonEmptyString,
    field: z.enum(["text", "reasoning", "input", "output"]).optional(),
    delta: z.string(),
  })
  .strict();
export const nibiMessagePartUpsertedEventPayloadSchema = z
  .object({
    part: nibiMessagePartSchema,
  })
  .strict();
export const nibiMessagePartRemovedEventPayloadSchema = z
  .object({
    messageId: nonEmptyString,
    partId: nonEmptyString,
    reason: z.string().optional(),
  })
  .strict();
const nibiToolCallBasePayloadSchema = z
  .object({
    toolCallId: nonEmptyString,
    toolName: z.string().optional(),
    parentToolCallId: nonEmptyString.optional(),
    source: z.enum(["subagent"]).optional(),
    agentId: nonEmptyString.optional(),
    agentType: nonEmptyString.optional(),
    // subagent mirror 会携带后台归因；strict schema 漏字段会让 session/event 整条被丢弃。
    background: z.boolean().optional(),
    childSessionId: nonEmptyString.optional(),
    childToolCallId: nonEmptyString.optional(),
    description: z.string().optional(),
  })
  .strict();

export const nibiToolUpdatedEventPayloadSchema = z.discriminatedUnion("kind", [
  nibiToolCallBasePayloadSchema
    .extend({
      kind: z.literal("scheduled"),
      // 修复：CLI 调度事件已携带所属消息 ID；漏声明会让严格校验丢弃整条事件。
      assistantMessageId: nonEmptyString.optional(),
      toolName: nonEmptyString,
      input: z.unknown().optional(),
      inputByteLength: z.number().int().nonnegative().optional(),
      inputOmitted: z.boolean().optional(),
      inputRef: z.literal("model_stream").optional(),
      dependencies: z.array(nonEmptyString).optional(),
      parallelGroupIndex: z.number().int().nonnegative().optional(),
      canRunParallel: z.boolean().optional(),
      schedule: jsonObjectSchema.optional(),
    })
    .strict(),
  nibiToolCallBasePayloadSchema
    .extend({
      kind: z.literal("started"),
      startedAt: protocolInstantSchema,
    })
    .strict(),
  nibiToolCallBasePayloadSchema
    .extend({
      kind: z.literal("progress"),
      elapsedMs: z.number().nonnegative().optional(),
      pid: z.number().int().optional(),
      stdoutBytes: z.number().int().nonnegative().optional(),
      stderrBytes: z.number().int().nonnegative().optional(),
      outputBytes: z.number().int().nonnegative().optional(),
      outputPreview: executionOutputPreviewSchema.optional(),
      stdoutTail: z.string().optional(),
      stderrTail: z.string().optional(),
    })
    .strict(),
  nibiToolCallBasePayloadSchema
    .extend({
      kind: z.literal("result"),
      result: nibiToolResultObjectSchema,
      duration: z.number().nonnegative(),
    })
    .strict(),
  nibiToolCallBasePayloadSchema
    .extend({
      kind: z.literal("error"),
      error: nibiProtocolErrorDetailSchema,
    })
    .strict(),
  z
    .object({
      kind: z.literal("batch"),
      toolCallIds: z.array(nonEmptyString),
      successCount: z.number().int().nonnegative(),
      errorCount: z.number().int().nonnegative(),
    })
    .strict(),
  nibiToolCallBasePayloadSchema
    .extend({
      kind: z.literal("raw"),
      payload: jsonObjectSchema,
    })
    .strict(),
]);
export const nibiPermissionRequestedEventPayloadSchema = z
  .object({
    requestId: nonEmptyString.optional(),
    toolCallId: nonEmptyString,
    toolName: nonEmptyString,
    riskLevel: z.enum(["low", "medium", "high", "critical"]),
    reason: z.string(),
    input: z.unknown(),
    suggestedPermissionUpdates: z.array(nibiPermissionUpdateSchema).optional(),
    approvalMode: z.literal("user-once").optional(),
    origin: nibiInteractionRequestOriginSchema.optional(),
    options: z.array(nibiPermissionOptionSchema).min(1),
    childSessionId: nonEmptyString.optional(),
    background: z.boolean().optional(),
  })
  .strict();
export const nibiPermissionResolvedEventPayloadSchema = z
  .object({
    requestId: nonEmptyString.optional(),
    toolCallId: nonEmptyString,
    toolName: nonEmptyString.optional(),
    decision: nibiPermissionDecisionSchema.optional(),
    reason: z.string().optional(),
    modifiedInput: z.unknown().optional(),
    inputSummary: z.unknown().optional(),
    childSessionId: nonEmptyString.optional(),
    background: z.boolean().optional(),
  })
  .strict();
export const nibiUserInputRequestedEventPayloadSchema = z
  .object({
    requestId: nonEmptyString,
    prompt: z.string(),
    inputType: z.enum(["text", "choice", "confirm"]).optional(),
    choices: z.array(z.string()).optional(),
  })
  .strict();
export const nibiUserInputResolvedEventPayloadSchema = z
  .object({
    requestId: nonEmptyString,
    value: z.unknown().optional(),
    cancelled: z.boolean().optional(),
  })
  .strict();
export const nibiSessionClosedEventPayloadSchema = z
  .object({
    reason: z.string().optional(),
  })
  .strict();

function nibiSessionEventEnvelopeFor<T extends NibiSessionEventType>(
  type: T,
  payload: z.ZodTypeAny,
) {
  return nibiEventEnvelopeSchema.extend({
    type: z.literal(type),
    payload: payload.optional(),
  });
}

export const nibiSessionEventSchema = z.discriminatedUnion("type", [
  nibiSessionEventEnvelopeFor("session.created", nibiSessionCreatedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("session.resumed", nibiSessionResumedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("session.updated", jsonObjectSchema),
  nibiSessionEventEnvelopeFor("session.titleUpdated", nibiSessionTitleUpdatedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("session.closed", nibiSessionClosedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("turn.started", nibiTurnStartedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("turn.steerQueued", nibiTurnSteerQueuedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("turn.steerDrained", nibiTurnSteerDrainedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("turn.completed", nibiTurnCompletedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("turn.failed", nibiTurnFailedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("message.upserted", nibiMessageUpsertedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("message.removed", nibiMessageRemovedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("part.started", nibiMessagePartUpsertedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("part.delta", nibiMessagePartDeltaEventPayloadSchema),
  nibiSessionEventEnvelopeFor("part.upserted", nibiMessagePartUpsertedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("part.removed", nibiMessagePartRemovedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("model.streaming", nibiModelStreamingEventPayloadSchema),
  nibiSessionEventEnvelopeFor("tool.updated", nibiToolUpdatedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("permission.requested", nibiPermissionRequestedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("permission.resolved", nibiPermissionResolvedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("userInput.requested", nibiUserInputRequestedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("userInput.resolved", nibiUserInputResolvedEventPayloadSchema),
  nibiSessionEventEnvelopeFor("checkpoint.created", jsonObjectSchema),
  nibiSessionEventEnvelopeFor("rewind.triggered", jsonObjectSchema),
  nibiSessionEventEnvelopeFor("streamRecovery.updated", jsonObjectSchema),
]);
export type NibiSessionEvent = z.infer<typeof nibiSessionEventSchema>;

export const nibiSessionEventsResultSchema = z
  .object({
    events: z.array(nibiSessionEventSchema),
  })
  .strict();
export const nibiSessionMessagesResultSchema = z
  .object({
    messages: z.array(nibiMessageWithPartsSchema),
  })
  .strict();
export const nibiStateUpdatedNotificationSchema = z
  .object({
    type: z.literal("state.updated"),
    scope: z.enum(["server", "workspace", "session"]),
    workspace: nibiWorkspaceRefSchema.optional(),
    sessionId: nonEmptyString.optional(),
    revision: z.number().int().nonnegative(),
    reason: z.string().optional(),
    patch: z.unknown(),
  })
  .strict();
export type NibiStateUpdatedNotification = z.infer<typeof nibiStateUpdatedNotificationSchema>;

export const nibiSessionSubscribeParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    deliveryKind: nibiDeliveryKindSchema,
    afterSeq: z.number().int().nonnegative().optional(),
    includeSnapshot: z.boolean().default(false),
  })
  .strict();
export type NibiSessionSubscribeParams = z.infer<typeof nibiSessionSubscribeParamsSchema>;

export const nibiSessionSubscribeResultSchema = z
  .object({
    sessionId: nonEmptyString,
    eventSeq: z.number().int().nonnegative(),
    events: z.array(nibiSessionEventSchema),
    snapshot: nibiSessionStateSnapshotSchema.optional(),
  })
  .strict();
export const nibiSessionListResultSchema = z
  .object({
    sessions: z.array(nibiSessionInfoSchema),
  })
  .strict();

const nibiSessionSubagentBaseSchema = z
  .object({
    childSessionId: nonEmptyString,
    agentId: nonEmptyString.optional(),
    toolCallId: nonEmptyString.optional(),
    subagentType: nonEmptyString,
    title: nonEmptyString,
    summary: z.string().optional(),
    startedAt: z.number().int().nonnegative().optional(),
    endedAt: z.number().int().nonnegative().optional(),
  })
  .strict();

export const nibiSessionRunningSubagentSchema = nibiSessionSubagentBaseSchema.extend({
  status: z.enum(["running", "waiting", "blocked"]),
});
export type NibiSessionRunningSubagent = z.infer<typeof nibiSessionRunningSubagentSchema>;

export const nibiSessionEndedSubagentSchema = nibiSessionSubagentBaseSchema.extend({
  status: z.enum(["success", "failed", "cancelled", "lost"]),
});
export type NibiSessionEndedSubagent = z.infer<typeof nibiSessionEndedSubagentSchema>;

export const nibiSessionSubagentsResultSchema = z
  .object({
    revision: z.number().int().nonnegative(),
    childSessionIds: z.array(nonEmptyString),
    running: z.array(nibiSessionRunningSubagentSchema),
    ended: z
      .object({
        total: z.number().int().nonnegative(),
        items: z.array(nibiSessionEndedSubagentSchema),
        nextCursor: nonEmptyString.optional(),
      })
      .strict(),
  })
  .strict();
export type NibiSessionSubagentsResult = z.infer<typeof nibiSessionSubagentsResultSchema>;
/** 服务端 feature key 的取值域在协议里的 zod 形态（packages/shared/src/dynamic-workflow-feature.ts）。 */
export const nibiDynamicWorkflowModeSchema = z.enum(DYNAMIC_WORKFLOW_MODES);

export const nibiSessionCreateParamsSchema = z
  .object({
    additionalDirectories: z.array(nonEmptyString).max(256).optional(),
    sessionId: nonEmptyString.optional(),
    workspace: nibiWorkspaceRefSchema,
    parentSessionId: nonEmptyString.optional(),
    mode: nibiSessionModeSchema.optional(),
    model: modelSelectionSchema.optional(),
    persistence: nibiSessionPersistenceSchema.optional(),
    thoughtLevel: nonEmptyString.optional(),
    titleGenerationEnabled: z.boolean().optional(),
    mcpServers: z.array(nibiProtocolMcpServerSchema).optional(),
    toolAllowlist: z.array(nonEmptyString).optional(),
    toolDenylist: z.array(nonEmptyString).optional(),
    importedHistory: nibiSessionImportHistorySchema.optional(),
    // 动态工作流灰度：host 裁决后下发，缺省不下发 = 不注册工作流工具簇（fail-closed）。
    dynamicWorkflowEnabled: z.boolean().optional(),
    // 灰度 mode 随布尔同行下发（launch.md「On demand: activation」）：`onDemand` 让 CLI 把十个
    // 工具推迟到会话首次 `/workflow` 才注册；缺席 = 按布尔行事（alwaysOn），供旧 Host 配对。
    dynamicWorkflowMode: nibiDynamicWorkflowModeSchema.optional(),
  })
  .strict();
export type NibiSessionCreateParams = z.infer<typeof nibiSessionCreateParamsSchema>;

export const nibiSessionResumeParamsSchema = z
  .object({
    additionalDirectories: z.array(nonEmptyString).max(256).optional(),
    sessionId: nonEmptyString,
    workspace: nibiWorkspaceRefSchema.optional(),
    // 旧 session 尚无 runtime/model_selection entry 时，由同 task 的索引元数据提供迁移 hint。
    thoughtLevel: nonEmptyString.optional(),
    mcpServers: z.array(nibiProtocolMcpServerSchema).optional(),
    // 冷恢复重建 runtime 时必须沿用 create 的工具面约束（否则会绕过 allow/deny，尤其 CUA 会话）。
    toolAllowlist: z.array(nonEmptyString).optional(),
    toolDenylist: z.array(nonEmptyString).optional(),
    // 与 create 同语义；resume 不带会导致冷恢复丢工作流工具簇。
    dynamicWorkflowEnabled: z.boolean().optional(),
    dynamicWorkflowMode: nibiDynamicWorkflowModeSchema.optional(),
  })
  .strict();
export type NibiSessionResumeParams = z.infer<typeof nibiSessionResumeParamsSchema>;

export const nibiSessionListParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema.optional(),
    sessionIds: z.array(nonEmptyString).min(1).max(64).optional(),
    limit: z.number().int().positive().optional(),
  })
  .strict();
export type NibiSessionListParams = z.infer<typeof nibiSessionListParamsSchema>;

export const nibiSessionSubagentsParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    endedCursor: nonEmptyString.optional(),
    endedLimit: z.number().int().positive().max(100).default(20),
  })
  .strict();
export type NibiSessionSubagentsParams = z.infer<typeof nibiSessionSubagentsParamsSchema>;

export const nibiUsageStatsParamsSchema = z
  .object({
    range: z.enum(APP_USAGE_RANGES),
    timeZone: z.string().optional(),
  })
  .strict();
export const nibiUsageStatsResultSchema = appUsageSnapshotSchema;
export const nibiTaskTokenUsageParamsSchema = z
  .object({
    sessionId: nonEmptyString,
  })
  .strict();
export const nibiTaskTokenUsageResultSchema = z
  .object({
    sessionId: nonEmptyString,
    totalTokens: z.number().int().nonnegative(),
    inputTokens: z.number().int().nonnegative(),
    outputTokens: z.number().int().nonnegative(),
    reasoningTokens: z.number().int().nonnegative(),
    cacheCreationTokens: z.number().int().nonnegative(),
    cacheReadTokens: z.number().int().nonnegative(),
    modelRequestCount: z.number().int().nonnegative(),
    modelErrorCount: z.number().int().nonnegative(),
    inputBaselineBySource: z.record(z.string(), z.number().int().nonnegative()),
  })
  .strict();
export type NibiTaskTokenUsageResult = z.infer<typeof nibiTaskTokenUsageResultSchema>;

export const nibiSessionReadParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    deliveryKind: nibiDeliveryKindSchema.optional(),
    messageLimit: z.number().int().positive().optional(),
    afterSeq: z.number().int().nonnegative().optional(),
    // "index"：仅 task index resync 使用，返回剥离 tool/reasoning/data URL 大载荷的同结构 snapshot，
    // 结果禁止回写 UI 状态；缺省等同 "full"。
    contentProfile: z.enum(["full", "index"]).optional(),
  })
  .strict();
export type NibiSessionReadParams = z.infer<typeof nibiSessionReadParamsSchema>;

export const nibiSessionMessagesParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    afterMessageId: nonEmptyString.optional(),
    limit: z.number().int().positive().optional(),
  })
  .strict();
export type NibiSessionMessagesParams = z.infer<typeof nibiSessionMessagesParamsSchema>;

export const nibiSessionEventsParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    afterSeq: z.number().int().nonnegative().optional(),
    limit: z.number().int().positive().optional(),
  })
  .strict();
export type NibiSessionEventsParams = z.infer<typeof nibiSessionEventsParamsSchema>;

export const nibiSessionRuntimePreferencesScopeSchema = z.enum([
  "runtime-materialization",
  "user-execution",
]);
export type NibiSessionRuntimePreferencesScope = z.infer<
  typeof nibiSessionRuntimePreferencesScopeSchema
>;

// subagents/readRuntimeConfig 返回 Host 已解析的完整快照或显式内置回退，不再传 Markdown。
export {
  subagentRuntimeConfigSchema,
  type SubagentRuntimeConfig,
} from "../subagent-runtime-config.js";
export const nibiSubagentsReadRuntimeConfigParamsSchema = z
  .object({ sessionId: nonEmptyString })
  .strict();

// session/readReplyLanguage：内核收集输入附件时读取 Agent 回复语言设置。
// Host 从内存同步应答；没有设置或不支持该设置的 Host（远端、Web）回答 null。值是 Host 级的，不带 workspace。
export const NIBI_REPLY_LANGUAGE_REQUEST_TIMEOUT_MS = 2_000;

export const nibiSessionReadReplyLanguageParamsSchema = z
  .object({ sessionId: nonEmptyString })
  .strict();
export type NibiSessionReadReplyLanguageParams = z.infer<
  typeof nibiSessionReadReplyLanguageParamsSchema
>;

export const nibiSessionReadReplyLanguageResultSchema = z
  .object({ language: replyLanguageSchema.nullable() })
  .strict();
export type NibiSessionReadReplyLanguageResult = z.infer<
  typeof nibiSessionReadReplyLanguageResultSchema
>;

export const NIBI_SESSION_RUNTIME_PREFERENCES_REQUEST_TIMEOUT_MS = 15_000;

export const nibiSessionRequestRuntimePreferencesParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    scope: nibiSessionRuntimePreferencesScopeSchema,
  })
  .strict();
export type NibiSessionRequestRuntimePreferencesParams = z.infer<
  typeof nibiSessionRequestRuntimePreferencesParamsSchema
>;

export const DEFAULT_NIBI_MODEL_CONTEXT_BUDGET_STRATEGY = "preflight-v1" as const;

// 3.12.2：legacy 仅为旧协议接收兼容；Runtime 一律归一为上面的共享默认策略。
export const nibiModelContextBudgetStrategySchema = z.enum(["legacy", "preflight-v1"]);
export type NibiModelContextBudgetStrategy = z.infer<typeof nibiModelContextBudgetStrategySchema>;

export const nibiSessionRuntimePreferencesResultSchema = z
  .object({
    additionalDirectories: z.array(nonEmptyString).max(256).optional(),
    nativeSearchEnhancementsEnabled: z.boolean(),
    toolSearchMode: appToolSearchModeSchema.default("off"),
    subagentRuntimeConfigEnabled: z.boolean().optional(),
    memoryEnabled: z.boolean().default(false),
    askUserQuestionAutoResolutionEnabled: z.boolean().default(true),
    integratedTerminalShell: integratedTerminalShellSelectionSchema.optional(),
    // 兼容旧 Host：缺少字段时在协议解析边界使用当前默认策略。
    modelContextBudgetStrategy: nibiModelContextBudgetStrategySchema.default(
      DEFAULT_NIBI_MODEL_CONTEXT_BUDGET_STRATEGY,
    ),
  })
  .strict();
export type NibiSessionRuntimePreferencesResult = z.infer<
  typeof nibiSessionRuntimePreferencesResultSchema
>;

/**
 * App 在提交 prompt 前只读采集的 IAB 可见状态。该字段只用于 provider-visible
 * ambient context，不进入用户可见 transcript；内容有界，禁止携带页面正文或凭据。
 */
export const nibiBrowserAmbientContextSchema = z
  .object({
    tabCount: z.number().int().positive().max(100),
    currentUrl: z.string().trim().min(1).max(4096).optional(),
  })
  .strict();
export type NibiBrowserAmbientContext = z.infer<typeof nibiBrowserAmbientContextSchema>;

export const nibiSessionSendParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    modelSelection: modelSelectionSchema.optional(),
    modelExecution: modelExecutionSchema.optional(),
    inputId: nonEmptyString.optional(),
    queryId: nonEmptyString.optional(),
    content: z.string(),
    attachments: z.array(jsonObjectSchema).optional(),
    browserAmbientContext: nibiBrowserAmbientContextSchema.optional(),
    expectedRevision: z.number().int().nonnegative().optional(),
    expectedProviderRevision: nonEmptyString.optional(),
    automationId: nonEmptyString.optional(),
    botDeliveryTarget: nibiAutomationBotDeliveryTargetSchema.optional(),
    toolDenylist: z.array(nonEmptyString).optional(),
  })
  .strict()
  .superRefine((payload, context) => {
    if (payload.modelExecution && !payload.modelSelection) {
      context.addIssue({
        code: z.ZodIssueCode.custom,
        message: "modelExecution requires modelSelection",
        path: ["modelExecution"],
      });
    }
  });
export const nibiSessionSendResultSchema = z
  .object({
    sessionId: nonEmptyString,
    accepted: z.literal(true),
    stateRevision: z.number().int().nonnegative(),
  })
  .strict();
export type NibiSessionSendResult = z.infer<typeof nibiSessionSendResultSchema>;

export const nibiSessionHistoryTargetSchema = z.discriminatedUnion("kind", [
  z
    .object({
      kind: z.literal("turn"),
      turnIndex: z.number().int().nonnegative(),
    })
    .strict(),
  z
    .object({
      kind: z.literal("message"),
      messageId: nonEmptyString,
    })
    .strict(),
  z
    .object({
      kind: z.literal("checkpoint"),
      checkpointId: nonEmptyString,
    })
    .strict(),
  z
    .object({
      kind: z.literal("latestCheckpoint"),
    })
    .strict(),
]);
export type NibiSessionHistoryTarget = z.infer<typeof nibiSessionHistoryTargetSchema>;

export const nibiSessionForkParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    target: nibiSessionHistoryTargetSchema.default({
      kind: "latestCheckpoint",
    }),
    expectedRevision: z.number().int().nonnegative().optional(),
  })
  .strict();
export type NibiSessionForkParams = z.infer<typeof nibiSessionForkParamsSchema>;

export const nibiSessionForkResultSchema = z
  .object({
    forkedSessionId: nonEmptyString,
    parentSessionId: nonEmptyString.optional(),
    targetMessageId: nonEmptyString.optional(),
    targetCheckpointId: nonEmptyString.optional(),
    response: z.string(),
    snapshot: nibiSessionStateSnapshotSchema,
  })
  .strict();
export type NibiSessionForkResult = z.infer<typeof nibiSessionForkResultSchema>;

export const nibiSessionCompactParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    inputId: nonEmptyString.optional(),
    instructions: z.string().optional(),
    expectedRevision: z.number().int().nonnegative().optional(),
  })
  .strict();
export type NibiSessionCompactParams = z.infer<typeof nibiSessionCompactParamsSchema>;

export const nibiSessionCompactResultSchema = z
  .object({
    response: z.string(),
    snapshot: nibiSessionStateSnapshotSchema,
    compact: z
      .object({
        state: z.enum(["accepted", "already_running"]),
        inputId: nonEmptyString.optional(),
        operationId: nonEmptyString.optional(),
      })
      .strict()
      .optional(),
  })
  .strict();
export type NibiSessionCompactResult = z.infer<typeof nibiSessionCompactResultSchema>;

export const nibiSessionGoalActionSchema = z.enum([
  "show",
  "set",
  "replace",
  "pause",
  "resume",
  "clear",
]);
export type NibiSessionGoalAction = z.infer<typeof nibiSessionGoalActionSchema>;

export const nibiSessionGoalParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    inputId: nonEmptyString.optional(),
    action: nibiSessionGoalActionSchema,
    objective: z.string().optional(),
    expectedRevision: z.number().int().nonnegative().optional(),
  })
  .strict();
export type NibiSessionGoalParams = z.infer<typeof nibiSessionGoalParamsSchema>;

export const nibiSessionGoalResultSchema = z
  .object({
    response: z.string(),
    snapshot: nibiSessionStateSnapshotSchema,
    startedTurn: z.boolean().optional(),
  })
  .strict();
export type NibiSessionGoalResult = z.infer<typeof nibiSessionGoalResultSchema>;

export const nibiSessionStopParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    /**
     * 客户端点击 Stop 时看到的执行身份。Runtime 只取消 id 匹配的当前前台执行；
     * 旧执行的迟到 Stop 必须 no-op，不能误杀后来启动的新执行。旧客户端可省略。
     */
    expectedExecutionId: nonEmptyString.optional(),
  })
  .strict();
const nibiBackgroundTaskInfoStatusSchema = z.enum([
  "running",
  "completed",
  "failed",
  "timed_out",
  "cancelled",
  "spawn_error",
  "lost",
]);

export const nibiBackgroundTaskInfoSchema = z
  .object({
    taskId: nonEmptyString,
    toolCallId: nonEmptyString.optional(),
    toolName: nonEmptyString.optional(),
    taskKind: z.enum(["bash", "subagent"]).optional(),
    blocked: z.boolean().optional(),
    blockedReason: z.string().optional(),
    cancellable: z.boolean().optional(),
    cancelRequestedAt: protocolInstantSchema.optional(),
    command: z.string().optional(),
    description: z.string().optional(),
    status: nibiBackgroundTaskInfoStatusSchema,
    pid: z.number().int().positive().optional(),
    startedAt: protocolInstantSchema.optional(),
    completedAt: protocolInstantSchema.optional(),
    outputPath: z.string().optional(),
    stderrPersistedOutputPath: z.string().optional(),
    stdoutPersistedOutputPath: z.string().optional(),
    outputBytes: z.number().int().nonnegative().optional(),
    outputTruncated: z.boolean().optional(),
    outputTail: z.string().optional(),
    stderrBytes: z.number().int().nonnegative().optional(),
    stderrTail: z.string().optional(),
    stdoutBytes: z.number().int().nonnegative().optional(),
    stdoutTail: z.string().optional(),
    terminalId: nonEmptyString.optional(),
  })
  .strict();
export const nibiSessionCancelBackgroundTaskParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    taskId: nonEmptyString,
  })
  .strict();
export type NibiSessionCancelBackgroundTaskParams = z.infer<
  typeof nibiSessionCancelBackgroundTaskParamsSchema
>;

export const nibiSessionCancelBackgroundTaskResultSchema = z
  .object({
    cancelled: z.boolean(),
    reason: z.string().optional(),
    snapshot: nibiBackgroundTaskInfoSchema.optional(),
    status: nibiBackgroundTaskInfoStatusSchema,
    taskId: nonEmptyString,
  })
  .strict();
export type NibiSessionCancelBackgroundTaskResult = z.infer<
  typeof nibiSessionCancelBackgroundTaskResultSchema
>;

export const nibiSessionSetModelParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    model: modelSelectionSchema,
    expectedRevision: z.number().int().nonnegative().optional(),
    persistAsWorkspaceLastUsed: z.boolean().default(true),
  })
  .strict();
export type NibiSessionSetModelParams = z.infer<typeof nibiSessionSetModelParamsSchema>;

export const nibiSessionSetThoughtLevelParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    thoughtLevel: nonEmptyString.optional(),
    expectedRevision: z.number().int().nonnegative().optional(),
    persistAsWorkspaceLastUsed: z.boolean().default(true),
  })
  .strict();
export type NibiSessionSetThoughtLevelParams = z.infer<
  typeof nibiSessionSetThoughtLevelParamsSchema
>;

export const nibiSessionSetModeParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    mode: nibiSessionModeSchema,
    expectedRevision: z.number().int().nonnegative().optional(),
  })
  .strict();
export type NibiSessionSetModeParams = z.infer<typeof nibiSessionSetModeParamsSchema>;

export const nibiSessionCloseParamsSchema = z
  .object({
    sessionId: nonEmptyString,
    expectedPersistence: nibiSessionPersistenceSchema.optional(),
  })
  .strict();
export type NibiSessionCloseParams = z.infer<typeof nibiSessionCloseParamsSchema>;
export const nibiSessionCloseResultSchema = z
  .object({
    closed: z.boolean().optional(),
  })
  .strict();
export type NibiSessionCloseResult = z.infer<typeof nibiSessionCloseResultSchema>;
/** 请求 CLI 卸载 cwd 位于 directory 内的全部驻留会话；任一会话忙时全部不卸载。 */
export const nibiSessionReleaseUnderDirectoryParamsSchema = z
  .object({ directory: z.string().min(1) })
  .strict();
export type NibiSessionReleaseUnderDirectoryParams = z.infer<
  typeof nibiSessionReleaseUnderDirectoryParamsSchema
>;
export const nibiSessionReleaseUnderDirectoryResultSchema = z
  .object({
    released: z.array(z.string()),
    busy: z.array(z.string()),
  })
  .strict();
export type NibiSessionReleaseUnderDirectoryResult = z.infer<
  typeof nibiSessionReleaseUnderDirectoryResultSchema
>;
export const nibiWorkspaceReadPresentationParamsSchema = z
  .object({ workspace: nibiWorkspaceRefSchema })
  .strict();
export const nibiWorkspacePresentationSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    mode: nibiSessionModeSchema,
    slashCommands: z.array(nibiSlashCommandSchema),
  })
  .strict();
export type NibiWorkspacePresentation = z.infer<typeof nibiWorkspacePresentationSchema>;
const workspaceHookSha256DigestSchema = z.string().regex(/^[a-f0-9]{64}$/u);
export const nibiWorkspaceHookTrustGrantParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    bundleDigest: workspaceHookSha256DigestSchema,
    hookDeclarationDigest: workspaceHookSha256DigestSchema,
  })
  .strict();
export type NibiWorkspaceHookTrustGrantParams = z.infer<
  typeof nibiWorkspaceHookTrustGrantParamsSchema
>;
export const nibiWorkspaceHookTrustGrantReasonCodeSchema = z.enum([
  "workspace_hooks_blocked_by_policy",
  "workspace_hooks_bundle_changed",
  "workspace_hooks_snapshot_mismatch",
  "workspace_hooks_policy_requires_pretrust",
  "workspace_hooks_trust_store_corrupt",
  "workspace_hooks_config_unreadable",
]);
export type NibiWorkspaceHookTrustGrantReasonCode = z.infer<
  typeof nibiWorkspaceHookTrustGrantReasonCodeSchema
>;
export const nibiWorkspaceHookTrustGrantResultSchema = z
  .object({
    accepted: z.boolean(),
    reasonCode: nibiWorkspaceHookTrustGrantReasonCodeSchema.optional(),
  })
  .strict();
export type NibiWorkspaceHookTrustGrantResult = z.infer<
  typeof nibiWorkspaceHookTrustGrantResultSchema
>;
const nibiWorkspaceModelToolCallSchema = z
  .object({
    id: nonEmptyString,
    name: nonEmptyString,
    input: z.unknown(),
  })
  .strict();
const nibiWorkspaceModelMessageSchema = z.discriminatedUnion("role", [
  z.object({ role: z.literal("system"), content: z.string() }).strict(),
  z.object({ role: z.literal("user"), content: z.string() }).strict(),
  z
    .object({
      role: z.literal("assistant"),
      content: z.string(),
      toolCalls: z.array(nibiWorkspaceModelToolCallSchema).optional(),
    })
    .strict(),
  z
    .object({
      role: z.literal("tool"),
      content: z.string(),
      toolCallId: nonEmptyString,
      toolName: nonEmptyString,
      isError: z.boolean().optional(),
    })
    .strict(),
]);
const nibiWorkspaceModelToolSchema = z
  .object({
    name: nonEmptyString,
    description: z.string().optional(),
    inputSchema: z.record(z.string(), z.unknown()),
  })
  .strict();

export const nibiWorkspaceGenerateTextParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    selection: modelSelectionSchema,
    prompt: nonEmptyString.optional(),
    messages: z.array(nibiWorkspaceModelMessageSchema).min(1).optional(),
    tools: z.array(nibiWorkspaceModelToolSchema).optional(),
    querySource: nonEmptyString,
    maxOutputTokens: z.number().int().positive().optional(),
    operationId: nonEmptyString.optional(),
  })
  .strict()
  .refine((value) => value.prompt !== undefined || value.messages !== undefined, {
    message: "prompt 或 messages 至少需要提供一个",
  });
export const nibiWorkspaceGenerateTextResultSchema = z
  .object({
    text: z.string(),
    selection: modelSelectionSchema,
    toolCalls: z.array(nibiWorkspaceModelToolCallSchema).optional(),
    // 可选以兼容仍在运行的旧 app-server；新 CLI 始终返回结构化结束原因。
    finishReason: z.string().optional(),
    usage: z
      .object({
        inputTokens: z.number().nonnegative().optional(),
        outputTokens: z.number().nonnegative().optional(),
        totalTokens: z.number().nonnegative().optional(),
        cacheReadTokens: z.number().nonnegative().optional(),
        cacheWriteTokens: z.number().nonnegative().optional(),
        reasoningTokens: z.number().nonnegative().optional(),
        serverToolUse: z
          .object({
            webSearchRequests: z.number().nonnegative().optional(),
            webFetchRequests: z.number().nonnegative().optional(),
          })
          .strict()
          .optional(),
      })
      .strict()
      .optional(),
  })
  .strict();
export type NibiWorkspaceGenerateTextParams = z.infer<typeof nibiWorkspaceGenerateTextParamsSchema>;
export type NibiWorkspaceModelMessage = z.infer<typeof nibiWorkspaceModelMessageSchema>;
export type NibiWorkspaceModelTool = z.infer<typeof nibiWorkspaceModelToolSchema>;
export type NibiWorkspaceGenerateTextResult = z.infer<typeof nibiWorkspaceGenerateTextResultSchema>;
export const nibiWorkspaceCancelGenerateTextParamsSchema = z
  .object({ operationId: nonEmptyString })
  .strict();
export const nibiWorkspaceCancelGenerateTextResultSchema = z
  .object({ operationId: nonEmptyString, cancelled: z.boolean() })
  .strict();

export const nibiProviderTestModelConnectivityParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    selection: modelSelectionSchema,
  })
  .strict();
export const nibiProviderTestModelConnectivityResultSchema = z
  .object({ success: z.literal(true) })
  .strict();
export type NibiProviderTestModelConnectivityParams = z.infer<
  typeof nibiProviderTestModelConnectivityParamsSchema
>;
export type NibiProviderTestModelConnectivityResult = z.infer<
  typeof nibiProviderTestModelConnectivityResultSchema
>;

export const nibiProviderUpdateAccountConfigParamsSchema = z
  .object({
    revision: nonEmptyString,
    basedOnNibiBuiltinRevision: nonEmptyString,
    // Provider Config 的字段校验由 @nibi/provider 负责；协议层只约束可传输信封。
    providers: z.record(z.string(), z.unknown()),
    // 账号状态与 Overlay 必须一起传递，否则 Worker 会丢失非当前套餐的执行门禁。
    states: z.record(
      z.string(),
      z
        .object({
          availability: z.enum(["available", "pending", "unavailable", "unknown"]),
          entitled: z.boolean(),
          unavailableReason: accountProviderUnavailableReasonSchema.optional(),
          current: z.boolean().optional(),
          connectionKey: z.string().optional(),
          effectiveAt: z.number().finite().optional(),
        })
        .strict(),
    ),
  })
  .strict();
export const nibiProviderUpdateAccountConfigResultSchema = z
  .object({
    // 收到账号结果不代表配套 Built-in 已到达；应用版本只能读取 Registry 快照。
    receivedRevision: nonEmptyString,
    providerCount: z.number().int().nonnegative(),
    status: z.enum(["received", "unchanged"]),
  })
  .strict();
export type NibiProviderUpdateAccountConfigResult = z.infer<
  typeof nibiProviderUpdateAccountConfigResultSchema
>;
/** Worker 从所属 Environment 的正式 Config Store 重建进程内 Provider Registry。 */
export const nibiProviderRefreshRegistryParamsSchema = z
  .object({
    reason: nonEmptyString,
  })
  .strict();
export const nibiProviderRefreshRegistryResultSchema = z
  .object({
    refreshed: z.literal(true),
  })
  .strict();
export type NibiProviderRefreshRegistryParams = z.infer<
  typeof nibiProviderRefreshRegistryParamsSchema
>;
export type NibiProviderRefreshRegistryResult = z.infer<
  typeof nibiProviderRefreshRegistryResultSchema
>;
export const nibiInteractionPreferencesSchema = z
  .object({
    askUserQuestionAutoResolutionEnabled: z.boolean(),
  })
  .strict();
export type NibiInteractionPreferences = z.infer<typeof nibiInteractionPreferencesSchema>;

export const nibiWorkspaceUpdateInteractionPreferencesParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    preferences: nibiInteractionPreferencesSchema,
  })
  .strict();
export type NibiWorkspaceUpdateInteractionPreferencesParams = z.infer<
  typeof nibiWorkspaceUpdateInteractionPreferencesParamsSchema
>;

export const nibiWorkspaceUpdateInteractionPreferencesResultSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    askUserQuestionAutoResolutionEnabled: z.boolean(),
    snoozedInteractionCount: z.number().int().nonnegative(),
  })
  .strict();
export type NibiWorkspaceUpdateInteractionPreferencesResult = z.infer<
  typeof nibiWorkspaceUpdateInteractionPreferencesResultSchema
>;

export const nibiModelIoPreferencesSchema = z
  .object({
    fullRetentionEnabled: z.boolean(),
  })
  .strict();
export type NibiModelIoPreferences = z.infer<typeof nibiModelIoPreferencesSchema>;

export const nibiWorkspaceUpdateModelIoPreferencesParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    preferences: nibiModelIoPreferencesSchema,
  })
  .strict();
export type NibiWorkspaceUpdateModelIoPreferencesParams = z.infer<
  typeof nibiWorkspaceUpdateModelIoPreferencesParamsSchema
>;

export const nibiWorkspaceUpdateModelIoPreferencesResultSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    fullRetentionEnabled: z.boolean(),
    updatedSessionCount: z.number().int().nonnegative(),
  })
  .strict();
export type NibiWorkspaceUpdateModelIoPreferencesResult = z.infer<
  typeof nibiWorkspaceUpdateModelIoPreferencesResultSchema
>;

// 动态工作流灰度门禁：workspace 级事实，host→CLI 同步；旧 CLI method-not-found → host 降级忽略。
export const nibiWorkspaceUpdateDynamicWorkflowPolicyParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    enabled: z.boolean(),
    // launch.md「On demand: activation」：mode 与布尔同行；缺席时 CLI 按布尔行事（alwaysOn）。
    mode: nibiDynamicWorkflowModeSchema.optional(),
  })
  .strict();
export type NibiWorkspaceUpdateDynamicWorkflowPolicyParams = z.infer<
  typeof nibiWorkspaceUpdateDynamicWorkflowPolicyParamsSchema
>;

export const nibiWorkspaceUpdateDynamicWorkflowPolicyResultSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    enabled: z.boolean(),
  })
  .strict();
export type NibiWorkspaceUpdateDynamicWorkflowPolicyResult = z.infer<
  typeof nibiWorkspaceUpdateDynamicWorkflowPolicyResultSchema
>;

export const nibiPermissionRequestParamsSchema = z
  .object({
    requestId: nonEmptyString,
    sessionId: nonEmptyString,
    turnId: nonEmptyString.optional(),
    toolCallId: nonEmptyString,
    toolName: nonEmptyString,
    reason: z.string(),
    riskLevel: z.enum(["low", "medium", "high", "critical"]),
    input: z.unknown(),
    origin: nibiInteractionRequestOriginSchema.optional(),
    options: z.array(nibiPermissionOptionSchema).min(1),
  })
  .strict();
export type NibiPermissionRequestParams = z.infer<typeof nibiPermissionRequestParamsSchema>;

/** Agent 请求 app 枚举当前 workspace/session 可达且已完成握手的 browser backend。 */
export const nibiBrowserListParamsSchema = z
  .object({
    requestId: nonEmptyString,
    sessionId: nonEmptyString,
    turnId: nonEmptyString.optional(),
    workspaceKey: nonEmptyString,
    workspacePath: nonEmptyString,
    workspaceIdentity: nonEmptyString.optional(),
    remoteSessionId: nonEmptyString.optional(),
    clientMode: browserClientModeSchema,
    sessionContext: browserSessionContextKindSchema,
  })
  .strict();
export type NibiBrowserListParams = z.infer<typeof nibiBrowserListParamsSchema>;

export const nibiBrowserListResultSchema = browserBackendListResultSchema;
export type NibiBrowserListResult = z.infer<typeof nibiBrowserListResultSchema>;

/** Agent 把一条 browser-use 命令发送给 app 执行。 */
export const nibiBrowserExecuteParamsSchema = z
  .object({
    requestId: nonEmptyString,
    sessionId: nonEmptyString,
    turnId: nonEmptyString.optional(),
    browserId: nonEmptyString.optional(),
    browserGeneration: z.number().int().nonnegative().optional(),
    workspaceKey: nonEmptyString.optional(),
    workspacePath: nonEmptyString.optional(),
    workspaceIdentity: nonEmptyString.optional(),
    remoteSessionId: nonEmptyString.optional(),
    clientMode: browserClientModeSchema.optional(),
    sessionContext: browserSessionContextKindSchema.optional(),
    command: browserCommandSchema,
  })
  .strict();
export type NibiBrowserExecuteParams = z.infer<typeof nibiBrowserExecuteParamsSchema>;

// browser command result 是 app/agent 的同源协议结果；其中 duplicate_request_id 用于在真正维护
// pending/running 生命周期的边界拒绝 correlation key 冲突，不能依赖上游 UUID 概率保证。
export const nibiBrowserExecuteResultSchema = browserCommandResultSchema;
export type NibiBrowserExecuteResult = z.infer<typeof nibiBrowserExecuteResultSchema>;

export const nibiUserInputOptionSchema = z
  .object({
    value: nonEmptyString,
    label: nonEmptyString,
    description: z.string().optional(),
    preview: z.string().optional(),
  })
  .strict();
export const nibiUserInputQuestionSchema = z
  .object({
    question: nonEmptyString,
    header: nonEmptyString,
    options: z.array(nibiUserInputOptionSchema).min(1),
    multiSelect: z.boolean().optional(),
  })
  .strict();
export type NibiUserInputQuestion = z.infer<typeof nibiUserInputQuestionSchema>;

export const nibiUserInputRequestParamsSchema = z
  .object({
    requestId: nonEmptyString,
    sessionId: nonEmptyString,
    turnId: nonEmptyString.optional(),
    toolCallId: nonEmptyString.optional(),
    toolName: nonEmptyString.optional(),
    prompt: z.string().optional(),
    questions: z.array(nibiUserInputQuestionSchema).min(1).optional(),
    input: z.unknown().optional(),
    origin: nibiInteractionRequestOriginSchema.optional(),
    schema: z.unknown().optional(),
  })
  .strict();
export type NibiUserInputRequestParams = z.infer<typeof nibiUserInputRequestParamsSchema>;

export const nibiUserInputResponseSchema = z
  .object({
    action: z.enum(["accept", "decline", "cancel"]),
    content: jsonObjectSchema.optional(),
    reason: z.string().optional(),
  })
  .strict();
export type NibiUserInputResponse = z.infer<typeof nibiUserInputResponseSchema>;

export const nibiProviderRuntimeHeadersRequestReasonSchema = z.enum(requestVerificationReasons);
export const nibiProviderRuntimeHeadersRequestParamsSchema = z
  .object({
    requestId: nonEmptyString,
    sessionId: nonEmptyString,
    turnId: nonEmptyString.optional(),
    workspace: nibiWorkspaceRefSchema,
    modelSelection: modelSelectionSchema,
    providerId: nonEmptyString,
    accountAccess: nibiProviderAccountAccessSchema.optional(),
    expectedAccountScope: z
      .string()
      .regex(/^[a-f0-9]{64}$/)
      .optional(),
    rejectedProjectTokenFingerprint: z
      .string()
      .regex(/^[a-f0-9]{64}$/)
      .optional(),
    reason: nibiProviderRuntimeHeadersRequestReasonSchema,
  })
  .strict();
export type NibiProviderRuntimeHeadersRequestParams = z.infer<
  typeof nibiProviderRuntimeHeadersRequestParamsSchema
>;

/** 请求取消只作用于同 workspace/session 的这一轮凭据刷新。 */
export const nibiProviderRuntimeHeadersCancelledSchema = z
  .object({
    requestId: nonEmptyString,
    sessionId: nonEmptyString,
    workspace: nibiWorkspaceRefSchema,
  })
  .strict();
export type NibiProviderRuntimeHeadersCancelled = z.infer<
  typeof nibiProviderRuntimeHeadersCancelledSchema
>;

export const nibiProviderRuntimeHeadersResponseSchema = z.discriminatedUnion("headersApplied", [
  z
    .object({
      headersApplied: z.literal(true),
      // 合并重接：成功必须携带当前请求的鉴权材料，不依赖旧 Registry 已被写入。
      requestAuth: z
        .object({
          apiKey: nonEmptyString.optional(),
          apiKeyId: z.string().trim().min(1).optional(),
          accountScope: z
            .string()
            .regex(/^[a-f0-9]{64}$/)
            .optional(),
          headers: z.record(nonEmptyString, nonEmptyString).optional(),
        })
        .strict(),
      errorMessage: nonEmptyString.optional(),
    })
    .strict(),
  z
    .object({
      headersApplied: z.literal(false),
      errorMessage: nonEmptyString.optional(),
    })
    .strict(),
]);
export type NibiProviderRuntimeHeadersResponse = z.infer<
  typeof nibiProviderRuntimeHeadersResponseSchema
>;

// ── Plugin management (list + enable/disable) ──
// 镜像 @nibi/contracts 的 PluginMetadata, 仅保留 UI 需要的可序列化字段。
export const nibiPluginOptionValueSchema = z.union([z.string(), z.number(), z.boolean()]);
export type NibiPluginOptionValue = z.infer<typeof nibiPluginOptionValueSchema>;
export const nibiPluginScopeSchema = z.enum(["user", "workspace"]);
export type NibiPluginScope = z.infer<typeof nibiPluginScopeSchema>;
export const nibiPluginHookDetailSchema = z
  .object({
    event: nonEmptyString,
    matcher: z.string().optional(),
    type: z.enum(["command", "process"]),
    command: nonEmptyString,
    args: z.array(z.string()).optional(),
    async: z.boolean().optional(),
    shell: z.union([z.literal(true), z.string()]).optional(),
    timeout: z.number().positive().optional(),
    timeoutMs: z.number().int().positive().optional(),
    statusMessage: z.string().optional(),
    sourcePath: z.string(),
    runnable: z.boolean(),
  })
  .strict();
export const nibiPluginUserConfigOptionSchema = z
  .object({
    default: nibiPluginOptionValueSchema.optional(),
    description: z.string().optional(),
    required: z.boolean().optional(),
    sensitive: z.boolean().optional(),
    title: z.string().optional(),
    type: z.enum(["string", "number", "boolean", "directory", "file"]).optional(),
  })
  .strict();
export type NibiPluginUserConfigOption = z.infer<typeof nibiPluginUserConfigOptionSchema>;

// 组件类型与详情弹窗/市场详情共用的分组顺序保持一致：agent / command / skill / hook / mcp。
// 注意：这三个 schema 必须定义在 nibiPluginInfoSchema 之前，因为后者（.strict()）的 components 字段引用了它们。
export const nibiPluginComponentKindSchema = z.enum(["agent", "command", "skill", "hook", "mcp"]);
export type NibiPluginComponentKind = z.infer<typeof nibiPluginComponentKindSchema>;

export const nibiPluginComponentItemSchema = z
  .object({
    name: nonEmptyString,
    // 描述来自组件 frontmatter（SKILL.md / command / agent）或 manifest；缺失时省略，不伪造。
    description: z.string().optional(),
  })
  .strict();
export const nibiPluginComponentGroupSchema = z
  .object({
    kind: nibiPluginComponentKindSchema,
    items: z.array(nibiPluginComponentItemSchema),
  })
  .strict();
export type NibiPluginComponentGroup = z.infer<typeof nibiPluginComponentGroupSchema>;

export const nibiPluginUiSurfaceSchema = z
  .object({
    pluginId: nonEmptyString,
    pluginName: nonEmptyString,
    id: nonEmptyString.max(128),
    title: z.union([nonEmptyString, z.record(z.string(), z.string())]),
    icon: z.string().optional(),
    // 运行时 namespaced server 名（plugin:<name>:<server>），可直接用于 mcp/uiReadResource。
    server: nonEmptyString,
    resourceUri: nonEmptyString.max(2048),
    availability: z.literal("session"),
    slot: z.enum(["composer.status", "nav.primary"]).optional(),
  })
  .strict();
export type NibiPluginUiSurface = z.infer<typeof nibiPluginUiSurfaceSchema>;

export const nibiPluginPermissionProfileSchema = z
  .object({
    requested: z.array(z.string()),
    required: z.array(z.string()),
  })
  .strict();
export type NibiPluginPermissionProfile = z.infer<typeof nibiPluginPermissionProfileSchema>;

export const nibiPluginTrustLevelSchema = z.enum(["builtin", "official", "community", "local"]);
export type NibiPluginTrustLevel = z.infer<typeof nibiPluginTrustLevelSchema>;

// 派生的插件来源：信任等级 + 外来适配器生态。只供展示/诊断，不参与身份或门禁。
// external 只接受已知适配器，避免把任意字符串当来源展示。
export const nibiPluginOriginSchema = z
  .string()
  .regex(/^(?:builtin|official|community|local|external:(?:claude|codex|zcode|dsh))$/);
export type NibiPluginOrigin = z.infer<typeof nibiPluginOriginSchema>;

/**
 * 完整性门禁原因。`code` 用字符串而不是枚举：诊断码会随安全规则增加，
 * 协议层强制枚举会让「新 Host + 旧客户端」整页解析失败（plugins schema 是 .strict()）。
 */
export const nibiPluginGateReasonSchema = z
  .object({
    code: nonEmptyString,
    message: z.string(),
  })
  .strict();
export type NibiPluginGateReason = z.infer<typeof nibiPluginGateReasonSchema>;

export const nibiPluginCapabilityGrantSchema = z
  .object({
    id: nonEmptyString,
    scope: z.enum(["workspace", "project", "host"]),
  })
  .strict();
export const nibiPluginCapabilitiesSchema = z
  .object({
    requested: z.array(nibiPluginCapabilityGrantSchema),
    granted: z.array(nibiPluginCapabilityGrantSchema),
  })
  .strict();
export type NibiPluginCapabilities = z.infer<typeof nibiPluginCapabilitiesSchema>;

export const nibiPluginInfoSchema = z
  .object({
    id: nonEmptyString,
    name: nonEmptyString,
    description: z.string().optional(),
    version: z.string().optional(),
    enabled: z.boolean(),
    source: nonEmptyString,
    marketplace: nonEmptyString,
    // 派生的来源（信任等级 + 适配器生态），只供详情页展示/诊断；旧 Host 不下发时省略。
    origin: nibiPluginOriginSchema.optional(),
    // manifest（plugin.json）的作者/主页回退字段；商店 listing 缺失时详情页信息区用它兜底。
    author: z.string().optional(),
    authorUrl: z.string().optional(),
    homepage: z.string().optional(),
    skillCount: z.number().int().nonnegative().optional(),
    skillRootCount: z.number().int().nonnegative(),
    commandRootCount: z.number().int().nonnegative(),
    // 插件验收合同随 list 下发（见 bootstrap/nibi-protocol/plugins.ts）：
    // 宿主门禁与插件详情页读同一份声明。schema 曾经漏掉这两个键，而本 schema 是 .strict()，
    // 结果整页插件列表解析失败并渲染成一行 JSON 错误——实测 2026-10-22 插件市场打不开。
    // 合同内部形态由宿主校验（isPluginAcceptanceUsable），协议层只保证它是对象/数组，避免两处各写一份。
    // 用 unknown 而不是 record：接口类型（PluginAcceptanceContract）没有隐式索引签名，
    // 赋给 Record<string, unknown> 会报 TS2322；合同内部结构由宿主校验，协议层只透传。
    acceptance: z.unknown().optional(),
    acceptanceDiagnostics: z
      .object({
        problems: z.array(z.unknown()).optional(),
        warnings: z.array(z.unknown()).optional(),
      })
      .optional(),
    // 权威组件清单（名称 + 可选描述），由 CLI 对插件根目录枚举得出，与启用态无关。
    // 详情 UI 直接展示，取代旧的「数量取协议、名称靠 UI 侧 join」脆弱方案。optional 兼容旧 payload。
    components: z.array(nibiPluginComponentGroupSchema).optional(),
    uiSurfaces: z.array(nibiPluginUiSurfaceSchema).optional(),
    declaredMcpServerNames: z.array(z.string()).optional(),
    hostMcpServerNames: z.array(z.string()).optional(),
    mcpServerNames: z.array(z.string()),
    hookDetails: z.array(nibiPluginHookDetailSchema).optional(),
    // 权限请求值与运行时实际 required；required 非空且来源非官方时需要用户同意。
    permissions: nibiPluginPermissionProfileSchema.optional(),
    // NIBI Extension 能力：requested 为清单声明，granted 为已持久化授权。
    capabilities: nibiPluginCapabilitiesSchema.optional(),
    // 扩展代码入口只暴露存在性；路径保留在本地清单，不进协议。
    hasCodeRuntime: z.boolean().optional(),
    // 兼容性只报「是否部分可用」与组件键，不含生态名；UI 只在功能不可用时显示一行原因。
    compatibility: z.enum(["full", "partial", "detected"]).optional(),
    skippedComponents: z.array(z.string()).optional(),
    rootPath: z.string(),
    userConfig: z.record(z.string(), nibiPluginUserConfigOptionSchema).optional(),
    configuredOptions: z.record(z.string(), nibiPluginOptionValueSchema).optional(),
    // 缺省表示 package 可用；missing 用于保留已声明但目标 Host 尚未物化的配置行。
    packageStatus: z.literal("missing").optional(),
    // 完整性门禁（撤销/原生模块/包 hash）拦下的原因。有值时 UI 显示「已停用/已撤销」；
    // codeBlockedReason 只挡扩展代码，声明式组件仍可用（两者语义不同，不能合并）。
    blockedReason: nibiPluginGateReasonSchema.optional(),
    codeBlockedReason: nibiPluginGateReasonSchema.optional(),
    // 发现时的包内容 hash；同意记录按它绑定，同版本换内容需要重新确认。
    packageHash: z.string().optional(),
    // 工作区目录插件的声明信任判定（目录插件默认不加载）。缺省 = 非工作区候选；
    // state=pending 时发现层已强制停用，UI 展示待信任徽标与信任入口。
    workspaceTrust: z
      .object({
        state: z.enum(["trusted", "pending"]),
        pluginRoot: z.string(),
        declarationDigest: z.string(),
      })
      .strict()
      .optional(),
    rootSource: nibiPluginScopeSchema.optional(),
    enabledSource: nibiPluginScopeSchema.optional(),
    optionSources: z.record(z.string(), nibiPluginScopeSchema).optional(),
  })
  .strict();
export type NibiPluginInfo = z.infer<typeof nibiPluginInfoSchema>;

export const nibiPluginDiagnosticSchema = z
  .object({
    code: z.string(),
    message: z.string(),
    severity: z.enum(["warning", "error"]).optional(),
    pluginId: z.string().optional(),
  })
  .strict();
export type NibiPluginDiagnostic = z.infer<typeof nibiPluginDiagnosticSchema>;

export const nibiPluginsListParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    configScope: nibiPluginScopeSchema.optional(),
  })
  .strict();
export const nibiPluginsListResultSchema = z
  .object({
    plugins: z.array(nibiPluginInfoSchema),
    diagnostics: z.array(nibiPluginDiagnosticSchema),
  })
  .strict();
export type NibiPluginsListResult = z.infer<typeof nibiPluginsListResultSchema>;

// ── 插件 UI 面板入口──
// 工作区级只读投影：已启用插件清单 `ui.surfaces[]` 的合法条目；插件启停后 host 重新拉取。
export const nibiPluginsListUiSurfacesParamsSchema = z
  .object({ workspace: nibiWorkspaceRefSchema })
  .strict();
export type NibiPluginsListUiSurfacesParams = z.infer<typeof nibiPluginsListUiSurfacesParamsSchema>;
export const nibiPluginsListUiSurfacesResultSchema = z
  .object({ surfaces: z.array(nibiPluginUiSurfaceSchema) })
  .strict();
export type NibiPluginsListUiSurfacesResult = z.infer<typeof nibiPluginsListUiSurfacesResultSchema>;

// ── Plugin 对话引用 catalog（docs/plugin-reference-mention.md）──
// Session-scoped 只读投影：带 sessionId → 该 Session 创建时冻结的身份 catalog；
// 不带 → workspace 当前 catalog（新建草稿 Picker）。身份与能力字段保持
// identifiers-only，不携带 rootPath/配置等；可选 icon/displayName(I18n)/description(I18n)
// 仅供 UI 展示与 Picker 搜索，不参与身份、权限或 runtime reminder。
export const nibiPluginReferenceCatalogEntrySchema = z
  .object({
    // 仅 referenceCatalogWithCategory 返回；旧入口保持原结构。
    category: nonEmptyString.optional(),
    pluginId: nonEmptyString,
    name: nonEmptyString,
    marketplace: nonEmptyString,
    icon: z.string().optional(),
    // 商店 listing 的 display-only 本地化显示名投影（沿 icon 先例）：让 Picker 能按
    // 中文显示名搜索/展示；locale 解析复用 shared 的 plugin-display-name helper。
    displayName: z.string().optional(),
    displayNameI18n: z.record(z.string(), z.string()).optional(),
    // 仅供 Picker 展示，不进入能力身份或 model-only reminder。
    description: z.string().optional(),
    descriptionI18n: z.record(z.string(), z.string()).optional(),
    enabled: z.boolean(),
    // 非空 = 与其他 enabled Plugin 共享 manifest name 的 V1 fail closed 冲突：
    // Picker 禁选并展示原因，runtime 解析按 ambiguous 跳过。
    conflictingPluginIds: z.array(nonEmptyString),
    skillQualifiedNames: z.array(nonEmptyString),
    mcpServerNames: z.array(nonEmptyString),
    // 旧 Host 不投影该字段时按空数组兼容；只有新 Agent 会把它用于 reminder live 交集。
    subagentNames: z.array(nonEmptyString).default([]),
  })
  .strict();
export type NibiPluginReferenceCatalogEntry = z.infer<typeof nibiPluginReferenceCatalogEntrySchema>;

export const nibiPluginsReferenceCatalogParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    // 已有 Session 的 Picker 必须带 sessionId 才能拿到 session-owned catalog；
    // session 不存在时按协议错误 fail closed，禁止静默回退 workspace authority。
    sessionId: nonEmptyString.optional(),
  })
  .strict();
export type NibiPluginsReferenceCatalogParams = z.infer<
  typeof nibiPluginsReferenceCatalogParamsSchema
>;
export const nibiPluginsReferenceCatalogResultSchema = z
  .object({
    authority: z.enum(["session", "workspace"]),
    plugins: z.array(nibiPluginReferenceCatalogEntrySchema),
  })
  .strict();
export type NibiPluginsReferenceCatalogResult = z.infer<
  typeof nibiPluginsReferenceCatalogResultSchema
>;

// ── Skill 对话引用 catalog──
// 新草稿读取 workspace 当前目录；已有 Session 读取 AgentRuntime 首次 context
// 初始化时冻结的发现结果。该协议只承载 Composer 的只读引用投影，不替代 Settings
// 的 Skill 管理接口，也不持久化 runtime 快照。
export const nibiSkillReferenceCatalogEntrySchema = z
  .object({
    id: nonEmptyString,
    name: nonEmptyString,
    description: z.string(),
    path: nonEmptyString,
    scope: z.enum(["workspace", "user", "plugin"]),
    enabled: z.literal(true),
    pluginName: nonEmptyString.optional(),
  })
  .strict();
export type NibiSkillReferenceCatalogEntry = z.infer<typeof nibiSkillReferenceCatalogEntrySchema>;

export const nibiSkillsReferenceCatalogParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    // 带 sessionId 时必须命中该进程内的 resident Session；未知 Session fail closed，
    // 禁止回退到 workspace 当前目录而把新 Skill 泄漏进旧对话。
    sessionId: nonEmptyString.optional(),
  })
  .strict();
export type NibiSkillsReferenceCatalogParams = z.infer<
  typeof nibiSkillsReferenceCatalogParamsSchema
>;
export const nibiSkillsReferenceCatalogResultSchema = z
  .object({
    authority: z.enum(["session", "workspace"]),
    skills: z.array(nibiSkillReferenceCatalogEntrySchema),
  })
  .strict();
export type NibiSkillsReferenceCatalogResult = z.infer<
  typeof nibiSkillsReferenceCatalogResultSchema
>;

// ── 已保存工作流的 GUI 中枢──
// workspace 级、无会话的五个方法，照 skills/referenceCatalog 的先例：每次调用现扫
// `<cwd>/.nibi/workflows/`（挂载时快照会漏掉手改的文件）。形状与 @nibi/contracts 的
// saved-workflow.ts 逐字对齐——依赖方向是 contracts → shared，所以这里结构化地再声明一遍，
// 而不是 import；两边的 strict 形状由 bootstrap 侧的协议测试互相钉住。
export const nibiSavedWorkflowArgTypeSchema = z.enum(["string", "number", "boolean", "json"]);
export type NibiSavedWorkflowArgType = z.infer<typeof nibiSavedWorkflowArgTypeSchema>;
export const nibiSavedWorkflowArgDeclarationSchema = z
  .object({
    type: nibiSavedWorkflowArgTypeSchema,
    description: z.string().optional(),
    required: z.boolean().optional(),
    default: z.unknown().optional(),
  })
  .strict();
export type NibiSavedWorkflowArgDeclaration = z.infer<typeof nibiSavedWorkflowArgDeclarationSchema>;
export const nibiSavedWorkflowArgsDeclarationSchema = z.record(
  z.string(),
  nibiSavedWorkflowArgDeclarationSchema,
);
export type NibiSavedWorkflowArgsDeclaration = z.infer<
  typeof nibiSavedWorkflowArgsDeclarationSchema
>;
export const nibiSavedWorkflowMetaSchema = z
  .object({
    description: nonEmptyString,
    whenToUse: nonEmptyString.optional(),
    args: nibiSavedWorkflowArgsDeclarationSchema.optional(),
  })
  .strict();
export type NibiSavedWorkflowMeta = z.infer<typeof nibiSavedWorkflowMetaSchema>;
// 作用域两档：项目档落 `<cwd>/.nibi/workflows/`、全局档落 agent 机器的 `~/.nibi/workflows/`。作用域由文件所在目录推得，frontmatter 不存 scope。
export const nibiSavedWorkflowScopeSchema = z.enum(["project", "global"]);
export type NibiSavedWorkflowScope = z.infer<typeof nibiSavedWorkflowScopeSchema>;
export const nibiSavedWorkflowEntrySchema = z
  .object({
    name: nonEmptyString,
    description: z.string(),
    whenToUse: z.string().optional(),
    args: nibiSavedWorkflowArgsDeclarationSchema.optional(),
    scope: nibiSavedWorkflowScopeSchema,
    path: nonEmptyString,
  })
  .strict();
export type NibiSavedWorkflowEntry = z.infer<typeof nibiSavedWorkflowEntrySchema>;
export const nibiSavedWorkflowInvalidEntrySchema = z
  .object({ path: nonEmptyString, reason: nonEmptyString })
  .strict();
export type NibiSavedWorkflowInvalidEntry = z.infer<typeof nibiSavedWorkflowInvalidEntrySchema>;
/** 名字非法 / 未找到 / frontmatter 坏 / 读错——与 core store 的 resolve 失败四态逐字对应。 */
export const nibiSavedWorkflowFailureReasonSchema = z.enum([
  "invalid_name",
  "not_found",
  "parse_error",
  "read_error",
]);
export type NibiSavedWorkflowFailureReason = z.infer<typeof nibiSavedWorkflowFailureReasonSchema>;
const nibiSavedWorkflowFailureSchema = z
  .object({
    ok: z.literal(false),
    reason: nibiSavedWorkflowFailureReasonSchema,
    detail: z.string().optional(),
  })
  .strict();

export const nibiWorkflowsListParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    // 缺省即 `project`（本项目档）。给 `global` 时改扫本机 `~/.nibi/workflows/`；此时 `workspace`
    // 仍必填，但只是**载体运行时**——协议处理器对全局档不读它的路径。
    scope: nibiSavedWorkflowScopeSchema.optional(),
  })
  .strict();
export type NibiWorkflowsListParams = z.infer<typeof nibiWorkflowsListParamsSchema>;
export const nibiWorkflowsListResultSchema = z
  .object({
    workflows: z.array(nibiSavedWorkflowEntrySchema),
    invalid: z.array(nibiSavedWorkflowInvalidEntrySchema),
    // 扫过的目录（本地绝对路径），即使目录还不存在也回：GUI 的文件监听靠它 watch。
    dir: nonEmptyString,
  })
  .strict();
export type NibiWorkflowsListResult = z.infer<typeof nibiWorkflowsListResultSchema>;

export const nibiWorkflowsGetParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    name: nonEmptyString,
    // 缺省 `project`；`global` 时只查本机全局根。`workspace` 语义同 list（全局档只当载体）。
    scope: nibiSavedWorkflowScopeSchema.optional(),
  })
  .strict();
export type NibiWorkflowsGetParams = z.infer<typeof nibiWorkflowsGetParamsSchema>;
export const nibiWorkflowsGetResultSchema = z.union([
  z
    .object({
      ok: z.literal(true),
      name: nonEmptyString,
      path: nonEmptyString,
      scope: nibiSavedWorkflowScopeSchema,
      meta: nibiSavedWorkflowMetaSchema,
      /** 脚本本体（frontmatter 之后逐字节），即被类型检查与执行的那一份。 */
      script: z.string(),
    })
    .strict(),
  nibiSavedWorkflowFailureSchema,
]);
export type NibiWorkflowsGetResult = z.infer<typeof nibiWorkflowsGetResultSchema>;

export const nibiWorkflowsUpdateMetaParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    name: nonEmptyString,
    meta: nibiSavedWorkflowMetaSchema,
    // 缺省 `project`；`global` 时只写本机全局根那一份。`workspace` 语义同 list。
    scope: nibiSavedWorkflowScopeSchema.optional(),
  })
  .strict();
export type NibiWorkflowsUpdateMetaParams = z.infer<typeof nibiWorkflowsUpdateMetaParamsSchema>;
export const nibiWorkflowsUpdateMetaResultSchema = z.union([
  z.object({ ok: z.literal(true), path: nonEmptyString }).strict(),
  nibiSavedWorkflowFailureSchema,
]);
export type NibiWorkflowsUpdateMetaResult = z.infer<typeof nibiWorkflowsUpdateMetaResultSchema>;

export const nibiWorkflowsDeleteParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    name: nonEmptyString,
    // 缺省 `project`；`global` 时按 scope 选根删除（不再写死 roots[0]）。`workspace` 语义同 list。
    scope: nibiSavedWorkflowScopeSchema.optional(),
  })
  .strict();
export type NibiWorkflowsDeleteParams = z.infer<typeof nibiWorkflowsDeleteParamsSchema>;
export const nibiWorkflowsDeleteResultSchema = z.union([
  z.object({ ok: z.literal(true), path: nonEmptyString }).strict(),
  nibiSavedWorkflowFailureSchema,
]);
export type NibiWorkflowsDeleteResult = z.infer<typeof nibiWorkflowsDeleteResultSchema>;

export const NIBI_WORKFLOWS_RUNS_MAX_LIMIT = 50;
export const nibiWorkflowsRunsParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    /** 只要这个名字的 run（`dwf_run.name` 字面等值）；缺省即本项目全部 run。 */
    name: nonEmptyString.optional(),
    limit: z.number().int().min(1).max(NIBI_WORKFLOWS_RUNS_MAX_LIMIT),
    // 缺省 `project`：只查 `dwf_run.cwd === workspacePath` 的 run。`global` 时**不**按 cwd 过滤，
    // 跨所有项目取该名字的运行历史（全局工作流在任何项目里跑，历史因此跨 cwd）；结果行带 `cwd`
    // 供 GUI 标项目。`workspace` 语义同 list（全局档只当载体）。
    scope: nibiSavedWorkflowScopeSchema.optional(),
  })
  .strict();
export type NibiWorkflowsRunsParams = z.infer<typeof nibiWorkflowsRunsParamsSchema>;
// 三终态词汇：errored = 脚本之错，stopped = 被停下（可恢复）。
export const nibiSavedWorkflowRunStatusSchema = z.enum([
  "pending",
  "running",
  "completed",
  "errored",
  "stopped",
]);
export type NibiSavedWorkflowRunStatus = z.infer<typeof nibiSavedWorkflowRunStatusSchema>;
export const nibiSavedWorkflowRunStopReasonSchema = z.enum([
  "user",
  "model",
  "provider",
  "interrupted",
  "superseded",
]);
export const nibiSavedWorkflowRunSchema = z
  .object({
    runId: nonEmptyString,
    name: z.string().optional(),
    status: nibiSavedWorkflowRunStatusSchema,
    // `status === "stopped"` 才在场。
    stopReason: nibiSavedWorkflowRunStopReasonSchema.optional(),
    createdAt: z.number(),
    updatedAt: z.number(),
    spentTokens: z.number(),
    /** 发起它的会话与 CreateWorkflow 工具调用：有这两个才能从中枢打开实例详情。老行可缺。 */
    parentSessionId: z.string().optional(),
    toolCallId: z.string().optional(),
    args: z.record(z.string(), z.unknown()).optional(),
    // 实际运行的项目目录（`dwf_run.cwd`）。全局档的 `workflows/runs` 跨 cwd 查询，GUI 用它给
    // 每行标项目；项目档变体里它恒等于 workspacePath，GUI 可忽略。老行可缺。
    cwd: z.string().optional(),
    // 这次运行发布的**用户面产物**：中枢的运行历史行在
    // 状态词之后画一串 kind chips，详情页头部的「最近产物」条取最近一次 completed run 的这一份。
    // ⚠ 术语：这里的 artifact 是脚本经 `artifact.*` 发布给用户看的产出，不是脚本的顶层返回值。
    // 只带 chip 画得下的字段（≤ 8 件，取最新版的元数据）；字节与条目经 v4 查询按需读。
    // optional，照上面 `cwd` 的先例：老 CLI 不发，少一个键是退化不是错误。
    artifacts: z
      .array(
        z
          .object({
            id: nonEmptyString,
            kind: z.enum(["file", "markdown", "chart", "table", "metrics", "board"]),
            title: z.string().optional(),
            version: z.number(),
            contentType: z.string().optional(),
          })
          .strict(),
      )
      .max(8)
      .optional(),
  })
  .strict();
export type NibiSavedWorkflowRun = z.infer<typeof nibiSavedWorkflowRunSchema>;
export const nibiWorkflowsRunsResultSchema = z
  .object({
    runs: z.array(nibiSavedWorkflowRunSchema),
    /** 为真时才在场：还有更多 run 没进这一页（多取一条判定，不是 length === limit）。 */
    truncated: z.literal(true).optional(),
  })
  .strict();
export type NibiWorkflowsRunsResult = z.infer<typeof nibiWorkflowsRunsResultSchema>;

// workflows/move：把本机全局根的同名文件搬到 `workspace` 项目根。**只此一向**：项目→全局不是搬文件而是模型的概括（「提升为
// 全局」在该项目开新会话、经 SaveWorkflow 另存），所以没有 `to` 参数。同机同用户，rename 优先、EXDEV
// 回落 copy+unlink；逐字节搬，不改内容（frontmatter 不存 scope）；`move` 不覆盖——目标已存在即拒绝
// （覆盖是 SaveWorkflow 经确认窗才有的动作，不变式 7）。`workspace` 既是载体运行时也是目标项目。
export const nibiWorkflowsMoveParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    name: nonEmptyString,
  })
  .strict();
export type NibiWorkflowsMoveParams = z.infer<typeof nibiWorkflowsMoveParamsSchema>;
export const nibiWorkflowsMoveResultSchema = z.union([
  z
    .object({
      ok: z.literal(true),
      /** 源落点路径（全局根，搬走前）。 */
      from: nonEmptyString,
      /** 目标落点路径（项目根，搬到处）。 */
      to: nonEmptyString,
    })
    .strict(),
  z
    .object({
      ok: z.literal(false),
      // target_exists：目标档已有同名（move 不覆盖）；not_found：源档没有这个名字；
      // read_error / write_error：搬运时的 I/O 失败；invalid_name：名字先验没过。
      reason: z.enum(["invalid_name", "not_found", "target_exists", "read_error", "write_error"]),
      path: z.string().optional(),
      detail: z.string().optional(),
    })
    .strict(),
]);
export type NibiWorkflowsMoveResult = z.infer<typeof nibiWorkflowsMoveResultSchema>;

// ── 从一次 run 保存工作流（docs/dynamic-workflow/transcript-and-notifications.md「Saving the
// run, and running it again」）──
// 完成卡的「直接保存」走这条：**不收脚本，只收 runId**——要写的那份正文是这次 run 实际执行的
// 脚本，agent 从 journal 记录（`scriptText`）里读。脚本不经 GUI 走一圈有两个后果值得写下来：
// 修订过的 run 存下的是**结算它的**那一份，而工具行入参被快照裁成预览的老对话也照样存得出
// 同样的字节。名字合法性、覆盖、遮��与类型检查全部复用 SaveWorkflow 的同一套实现（不变式 3）。
/** 另一档已有同名定义（遮蔽事实）；与 contracts 的 SavedWorkflowShadowing 逐字对齐。 */
export const nibiSavedWorkflowShadowingSchema = z.enum(["hides_global", "hidden_by_project"]);
export type NibiSavedWorkflowShadowing = z.infer<typeof nibiSavedWorkflowShadowingSchema>;

export const nibiWorkflowsSaveParamsSchema = z
  .object({
    // 两用：既是载体运行时，也是这次 run 的项目——journal 在它那里，项目根也在它那里。
    // 全局档同样带它（与 list/get 的「全局只当载体」不同）：脚本必须从这个 agent 的 journal 读。
    workspace: nibiWorkspaceRefSchema,
    runId: nonEmptyString,
    name: nonEmptyString,
    meta: nibiSavedWorkflowMetaSchema,
    // 缺省 `project`。
    scope: nibiSavedWorkflowScopeSchema.optional(),
    // 只有 GUI 已经把覆盖警告摆给用户看过时才为 true；缺省即「目标已存在就拒绝」——
    // 覆盖是用户的决定，不是一次保存的副作用（与 `workflows/move` 不覆盖同一条纪律）。
    overwrite: z.boolean().optional(),
  })
  .strict();
export type NibiWorkflowsSaveParams = z.infer<typeof nibiWorkflowsSaveParamsSchema>;
export const nibiWorkflowsSaveResultSchema = z.union([
  z
    .object({
      ok: z.literal(true),
      name: nonEmptyString,
      scope: nibiSavedWorkflowScopeSchema,
      path: nonEmptyString,
      /** 写的那一刻重新判定，不回抄入参里的 `overwrite`（与 SaveWorkflow 的 `overwritten` 同源）。 */
      overwritten: z.boolean(),
      shadowing: nibiSavedWorkflowShadowingSchema.optional(),
    })
    .strict(),
  z
    .object({
      ok: z.literal(false),
      // run_not_found：journal 里没有这条 run；script_missing：老记录没存脚本原文；
      // target_exists：目标已存在而调用方没说覆盖；compile_failed：类型检查没过，一个字节都没写。
      reason: z.enum([
        "invalid_name",
        "run_not_found",
        "script_missing",
        "target_exists",
        "compile_failed",
        "write_error",
      ]),
      path: z.string().optional(),
      detail: z.string().optional(),
    })
    .strict(),
]);
export type NibiWorkflowsSaveResult = z.infer<typeof nibiWorkflowsSaveResultSchema>;

// ── 一次 run 对应哪个已保存工作流 ──
// 完成卡的「已保存」芯片与「再次运行」都问这一个问题，而答案**推导得来、不记在卡上**：重开
// 会话、换一个窗口保存、在对话里保存，都走同一条判定。判定住在 agent 一侧，因为两份事实
// （run 的 journal 记录与磁盘上的定义）都在那里；返回解析好的 entry，用户后来删掉的那一份
// 因此会自动不再算数。
/** 转写自对话的候选：模型用 `SaveWorkflow` 存过、并在入参里认领了这次 run。 */
export const nibiWorkflowsForRunCandidateSchema = z
  .object({ name: nonEmptyString, scope: nibiSavedWorkflowScopeSchema.optional() })
  .strict();
export type NibiWorkflowsForRunCandidate = z.infer<typeof nibiWorkflowsForRunCandidateSchema>;
/** 候选上界：一次 run 在一段对话里被存过的次数远小于它。 */
export const NIBI_WORKFLOWS_FOR_RUN_MAX_CANDIDATES = 8;
export const nibiWorkflowsForRunParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    runId: nonEmptyString,
    candidates: z
      .array(nibiWorkflowsForRunCandidateSchema)
      .max(NIBI_WORKFLOWS_FOR_RUN_MAX_CANDIDATES)
      .optional(),
  })
  .strict();
export type NibiWorkflowsForRunParams = z.infer<typeof nibiWorkflowsForRunParamsSchema>;
export const nibiWorkflowsForRunResultSchema = z
  .object({
    /** 命中的定义；缺席即这次 run 还没有对应的已保存工作流。 */
    entry: nibiSavedWorkflowEntrySchema.optional(),
    /** 命中的是哪一条规则（诊断与测试用；UI 只看 entry 在不在）。 */
    match: z.enum(["candidate", "script", "name"]).optional(),
    /** 这次 run 跑时用的实参（journal 原样），供「再次运行」预填实参窗。 */
    runArgs: z.record(z.string(), z.unknown()).optional(),
  })
  .strict();
export type NibiWorkflowsForRunResult = z.infer<typeof nibiWorkflowsForRunResultSchema>;

// 推荐 Prompt 的可信插件解析：UI 不拆解 stableId，也不从旧目录快照推断可安装性。
export const nibiPluginSuggestedReferenceStatusSchema = z.enum([
  "ready",
  "disabled",
  "missing",
  "conflict",
  "unavailable",
]);
export type NibiPluginSuggestedReferenceStatus = z.infer<
  typeof nibiPluginSuggestedReferenceStatusSchema
>;
export const nibiPluginOperationStateSchema = z.enum([
  "checking",
  "refreshing",
  "installing",
  "enabling",
  "cancelling",
  "cancelled",
  "complete",
  "failed",
]);
export type NibiPluginOperationState = z.infer<typeof nibiPluginOperationStateSchema>;
export const nibiPluginOperationProgressNotificationSchema = z
  .object({
    operationId: nonEmptyString,
    state: z.literal("refreshing"),
  })
  .strict();
export type NibiPluginOperationProgressNotification = z.infer<
  typeof nibiPluginOperationProgressNotificationSchema
>;
export const nibiPluginsResolveSuggestedReferenceParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    stableId: nonEmptyString,
    operationId: nonEmptyString,
    clientMode: nibiDeliveryKindSchema,
    deliveryKind: nibiDeliveryKindSchema,
  })
  .strict();
export type NibiPluginsResolveSuggestedReferenceParams = z.infer<
  typeof nibiPluginsResolveSuggestedReferenceParamsSchema
>;
export const nibiPluginsSetEnabledParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    pluginId: nonEmptyString,
    enabled: z.boolean(),
    operationId: nonEmptyString.optional(),
    scope: nibiPluginScopeSchema.optional(),
  })
  .strict();
export const nibiPluginsSetEnabledResultSchema = z
  .object({
    plugin: nibiPluginInfoSchema,
    enabled: z.boolean(),
  })
  .strict();
export type NibiPluginsSetEnabledResult = z.infer<typeof nibiPluginsSetEnabledResultSchema>;

export const nibiPluginsConsentParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    pluginId: nonEmptyString,
    granted: z.boolean(),
  })
  .strict();
export const nibiPluginsConsentResultSchema = z
  .object({
    pluginId: nonEmptyString,
    granted: z.boolean(),
    permissions: z.array(z.string()),
    capabilities: nibiPluginCapabilitiesSchema.optional(),
    version: nonEmptyString,
  })
  .strict();
export type NibiPluginsConsentResult = z.infer<typeof nibiPluginsConsentResultSchema>;

// 工作区目录插件信任（plugins/workspaceTrust）：信任时 CLI 在文件锁内重读项目配置与
// 插件声明，摘要必须与设置页看到的一致，否则拒绝——避免「批准 A、执行 B」。
// trusted:false 撤销该插件根的全部记录，不要求摘要一致。
const workspacePluginSha256DigestSchema = z.string().regex(/^[a-f0-9]{64}$/u);
export const nibiPluginsWorkspaceTrustParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    pluginRoot: nonEmptyString,
    declarationDigest: workspacePluginSha256DigestSchema,
    trusted: z.boolean(),
  })
  .strict();
export type NibiPluginsWorkspaceTrustParams = z.infer<
  typeof nibiPluginsWorkspaceTrustParamsSchema
>;
export const nibiPluginsWorkspaceTrustReasonCodeSchema = z.enum([
  "workspace_plugin_declaration_changed",
  "workspace_plugin_trust_unavailable",
]);
export type NibiPluginsWorkspaceTrustReasonCode = z.infer<
  typeof nibiPluginsWorkspaceTrustReasonCodeSchema
>;
export const nibiPluginsWorkspaceTrustResultSchema = z
  .object({
    accepted: z.boolean(),
    reasonCode: nibiPluginsWorkspaceTrustReasonCodeSchema.optional(),
  })
  .strict();
export type NibiPluginsWorkspaceTrustResult = z.infer<
  typeof nibiPluginsWorkspaceTrustResultSchema
>;

// 商店信息（Store Listing）：目录条目携带的展示性元数据（显示名/icon/分类/作者/链接/hero/
// 示例提示词），全部可选，UI 缺失时按降级矩阵处理（字母头像/隐藏区块/省略信息行）。
// i18n 采用 `<字段>I18n` map，locale 解析复用 shared 的 plugin-display-name helper。
export const nibiPluginStoreListingSchema = z
  .object({
    displayName: z.string().optional(),
    displayNameI18n: z.record(z.string(), z.string()).optional(),
    descriptionI18n: z.record(z.string(), z.string()).optional(),
    icon: z.string().optional(),
    category: z.string().optional(),
    publisherType: z.enum(["official", "community"]).optional(),
    /**
     * 展示分段用的发布者类别：nibi（NIBI 官方）/ platform（上游大平台）→ 公开，
     * community（个人/社区）→ 社区。与 publisherType 的维护归属语义分开。
     */
    publisherClass: z.enum(["nibi", "platform", "community"]).optional(),
    /** 产品/适配器的主要维护方；只用于详情展示，不参与信任判断。 */
    maintainedBy: z.enum(["nibi", "upstream"]).optional(),
    author: z.string().optional(),
    authorUrl: z.string().optional(),
    homepage: z.string().optional(),
    privacyPolicy: z.string().optional(),
    termsOfService: z.string().optional(),
    heroImage: z.string().optional(),
    examplePrompts: z.array(z.string()).optional(),
    examplePromptsI18n: z.record(z.string(), z.array(z.string())).optional(),
    /**
     * 需要付费套餐才好用的插件：市场目录条目声明 `requiresPaidPlan: true`，
     * UI 在标题右侧展示提示图标。描述的是「使用条件」而非「插件是收费商品」——
     * 不参与安装门禁与计费，命名也不绑定具体套餐商品名。
     */
    requiresPaidPlan: z.boolean().optional(),
  })
  .strict();
export type NibiPluginStoreListing = z.infer<typeof nibiPluginStoreListingSchema>;

export const nibiPluginsResolveSuggestedReferenceResultSchema = z
  .object({
    stableId: nonEmptyString,
    status: nibiPluginSuggestedReferenceStatusSchema,
    marketplace: nonEmptyString.optional(),
    pluginName: nonEmptyString.optional(),
    sourceTrust: z.literal("official").optional(),
    // 官方 Marketplace listing 的可选展示投影；不参与身份、安装或权限判断。
    icon: z.string().optional(),
    listing: nibiPluginStoreListingSchema.optional(),
    diagnostics: z.array(nibiPluginDiagnosticSchema),
  })
  .strict()
  .superRefine((value, context) => {
    if (value.status !== "ready" && value.status !== "disabled" && value.status !== "missing") {
      return;
    }
    if (!value.marketplace || !value.pluginName || value.sourceTrust !== "official") {
      context.addIssue({
        code: "custom",
        message: "actionable suggested Plugin results require trusted install identity",
      });
    }
  });
export type NibiPluginsResolveSuggestedReferenceResult = z.infer<
  typeof nibiPluginsResolveSuggestedReferenceResultSchema
>;

export const nibiPluginMarketplaceSummarySchema = z
  .object({
    id: nonEmptyString,
    name: nonEmptyString,
    source: jsonObjectSchema,
    description: z.string().optional(),
    lastUpdated: z.string().optional(),
    pluginCount: z.number().int().nonnegative(),
    isOfficial: z.boolean().optional(),
    // 目录顶层 featured 策展名单（商店「公开」分段 Featured 区）。
    featured: z.array(z.string()).optional(),
    refreshFailure: z
      .object({
        code: z.string(),
        failedAt: z.string(),
        message: z.string(),
      })
      .strict()
      .optional(),
  })
  .strict();
export type NibiPluginMarketplaceSummary = z.infer<typeof nibiPluginMarketplaceSummarySchema>;

export const nibiAvailablePluginSummarySchema = z
  .object({
    id: nonEmptyString,
    name: nonEmptyString,
    marketplace: nonEmptyString,
    description: z.string().optional(),
    version: z.string().optional(),
    installed: z.boolean(),
    componentTypes: z.array(z.string()).optional(),
    /** 会员专享插件（安装/更新由宿主的 license 门禁校验）。 */
    paid: z.boolean().optional(),
    listing: nibiPluginStoreListingSchema.optional(),
  })
  .strict();
export type NibiAvailablePluginSummary = z.infer<typeof nibiAvailablePluginSummarySchema>;

export const nibiInstalledPluginSummarySchema = z
  .object({
    id: nonEmptyString,
    name: nonEmptyString,
    marketplace: nonEmptyString,
    description: z.string().optional(),
    version: z.string().optional(),
    enabled: z.boolean(),
    scope: nibiPluginScopeSchema,
    installPath: z.string().optional(),
    installedAt: z.string().optional(),
    componentTypes: z.array(z.string()).optional(),
    hookDetails: z.array(nibiPluginHookDetailSchema).optional(),
    updateStatus: z.enum(["none", "update-available", "version-changed"]).optional(),
    latestVersion: z.string().optional(),
    listing: nibiPluginStoreListingSchema.optional(),
  })
  .strict();
export type NibiInstalledPluginSummary = z.infer<typeof nibiInstalledPluginSummarySchema>;

export const nibiPluginsOverviewParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    configScope: nibiPluginScopeSchema.optional(),
  })
  .strict();
export const nibiPluginsOverviewResultSchema = z
  .object({
    marketplaces: z.array(nibiPluginMarketplaceSummarySchema),
    availablePlugins: z.array(nibiAvailablePluginSummarySchema),
    installedPlugins: z.array(nibiInstalledPluginSummarySchema),
    restorableBuiltins: z.array(nibiAvailablePluginSummarySchema),
    diagnostics: z.array(nibiPluginDiagnosticSchema),
    capability: z
      .object({
        supported: z.boolean(),
        reason: z.string().optional(),
      })
      .strict(),
  })
  .strict();
export type NibiPluginsOverviewResult = z.infer<typeof nibiPluginsOverviewResultSchema>;

// Additive bootstrap: list + overview 一次返回。旧 Host 没有该方法，renderer 按
// method-not-found 回退到两次旧 RPC；params 与 overview 完全同形。
export const nibiPluginsBootstrapParamsSchema = nibiPluginsOverviewParamsSchema;
export const nibiPluginsBootstrapResultSchema = z
  .object({
    list: nibiPluginsListResultSchema,
    overview: nibiPluginsOverviewResultSchema,
  })
  .strict();
export type NibiPluginsBootstrapResult = z.infer<typeof nibiPluginsBootstrapResultSchema>;

export const nibiPluginsMarketplaceAddParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    source: nonEmptyString,
    dryRun: z.boolean().optional(),
    operationId: nonEmptyString.optional(),
  })
  .strict();
export const nibiPluginsMarketplaceRemoveParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    marketplace: nonEmptyString,
  })
  .strict();
export const nibiPluginsMarketplaceUpdateParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    marketplace: nonEmptyString.optional(),
    operationId: nonEmptyString.optional(),
  })
  .strict();
export const nibiPluginsMarketplaceMutationResultSchema = z
  .object({
    marketplace: nibiPluginMarketplaceSummarySchema.optional(),
    marketplaces: z.array(nibiPluginMarketplaceSummarySchema).optional(),
    diagnostics: z.array(nibiPluginDiagnosticSchema).optional(),
  })
  .strict();
export type NibiPluginsMarketplaceMutationResult = z.infer<
  typeof nibiPluginsMarketplaceMutationResultSchema
>;

export const nibiPluginsInstallParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    pluginName: nonEmptyString,
    marketplace: nonEmptyString,
    scope: nibiPluginScopeSchema.optional(),
    dryRun: z.boolean().optional(),
    operationId: nonEmptyString.optional(),
  })
  .strict();
export const nibiPluginsCancelOperationParamsSchema = z
  .object({
    operationId: nonEmptyString,
  })
  .strict();
export type NibiPluginsCancelOperationParams = z.infer<
  typeof nibiPluginsCancelOperationParamsSchema
>;

export const nibiPluginsCancelOperationResultSchema = z
  .object({
    operationId: nonEmptyString,
    cancelled: z.boolean(),
  })
  .strict();
export type NibiPluginsCancelOperationResult = z.infer<
  typeof nibiPluginsCancelOperationResultSchema
>;
export const nibiPluginsUninstallParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    pluginId: nonEmptyString.optional(),
    pluginName: nonEmptyString.optional(),
    marketplace: nonEmptyString.optional(),
    removeCache: z.boolean().optional(),
  })
  .strict();
export const nibiPluginsInstallResultSchema = z
  .object({
    installedPlugins: z.array(nibiInstalledPluginSummarySchema),
    dependencyClosure: z.array(z.string()),
    diagnostics: z.array(nibiPluginDiagnosticSchema),
  })
  .strict();
export type NibiPluginsInstallResult = z.infer<typeof nibiPluginsInstallResultSchema>;

export const nibiPluginsUninstallResultSchema = z
  .object({
    removedPlugin: nibiInstalledPluginSummarySchema.optional(),
    diagnostics: z.array(nibiPluginDiagnosticSchema),
  })
  .strict();
export type NibiPluginsUninstallResult = z.infer<typeof nibiPluginsUninstallResultSchema>;

export const nibiPluginsUpdateParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    pluginId: nonEmptyString.optional(),
    marketplace: nonEmptyString.optional(),
  })
  .strict();
export const nibiPluginsRestoreBuiltinParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    pluginId: nonEmptyString,
  })
  .strict();
export const nibiPluginsRestoreBuiltinResultSchema = z
  .object({
    pluginId: nonEmptyString,
    diagnostics: z.array(nibiPluginDiagnosticSchema),
  })
  .strict();
export type NibiPluginsRestoreBuiltinResult = z.infer<typeof nibiPluginsRestoreBuiltinResultSchema>;

export const nibiPluginsConfigureParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    pluginId: nonEmptyString,
    options: jsonObjectSchema,
    clearOptionKeys: z.array(nonEmptyString).optional(),
    scope: nibiPluginScopeSchema.optional(),
    dryRun: z.boolean().optional(),
  })
  .strict();
export const nibiPluginsConfigureResultSchema = z
  .object({
    pluginId: nonEmptyString,
    diagnostics: z.array(nibiPluginDiagnosticSchema),
  })
  .strict();
export type NibiPluginsConfigureResult = z.infer<typeof nibiPluginsConfigureResultSchema>;

export const nibiPluginsResetConfigParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    pluginId: nonEmptyString,
    scope: nibiPluginScopeSchema.optional(),
  })
  .strict();
export type NibiPluginsResetConfigParams = z.infer<typeof nibiPluginsResetConfigParamsSchema>;

export const nibiPluginsValidateParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    pluginName: nonEmptyString.optional(),
    marketplace: nonEmptyString.optional(),
    source: nonEmptyString.optional(),
  })
  .strict();
export const nibiPluginsValidateResultSchema = z
  .object({
    ok: z.boolean(),
    diagnostics: z.array(nibiPluginDiagnosticSchema),
    compatibility: z
      .object({
        runnable: z.array(z.string()),
        diagnosticOnly: z.array(z.string()),
        unsupported: z.array(z.string()),
      })
      .strict(),
  })
  .strict();
export type NibiPluginsValidateResult = z.infer<typeof nibiPluginsValidateResultSchema>;

// plugins/describe：按需枚举单个插件的组件「名称 + 描述」。
// 已安装插件读本地缓存目录；未安装候选按需解析/临时 clone 源后枚举再清理。
export const nibiPluginDescribeDeclarationSchema = z
  .object({
    permissions: nibiPluginPermissionProfileSchema,
    capabilities: nibiPluginCapabilitiesSchema,
    // 扩展代码入口只暴露存在性；路径保留在本地清单，不进协议。
    hasCodeRuntime: z.boolean(),
    trust: nibiPluginTrustLevelSchema,
  })
  .strict();
export type NibiPluginDescribeDeclaration = z.infer<typeof nibiPluginDescribeDeclarationSchema>;

// plugins/audit：插件权限/能力审计的「最近 N 条」只读视图。
// 审计文件本身在本地（plugin-audit.ndjson），这里只暴露用户可读的摘要字段：
// 不含本机路径、不含会话内容、不含参数值。
export const nibiPluginsAuditParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    pluginId: nonEmptyString.optional(),
    limit: z.number().int().positive().max(100).optional(),
  })
  .strict();
export type NibiPluginsAuditParams = z.infer<typeof nibiPluginsAuditParamsSchema>;

export const nibiPluginAuditEventSchema = z
  .object({
    at: z.string(),
    type: z.string(),
    pluginId: nonEmptyString,
    capability: z.string().optional(),
    version: z.string().optional(),
    permissions: z.array(z.string()).optional(),
  })
  .strict();
export type NibiPluginAuditEvent = z.infer<typeof nibiPluginAuditEventSchema>;

export const nibiPluginsAuditResultSchema = z
  .object({ events: z.array(nibiPluginAuditEventSchema) })
  .strict();
export type NibiPluginsAuditResult = z.infer<typeof nibiPluginsAuditResultSchema>;

export const nibiPluginsDescribeParamsSchema = z
  .object({
    workspace: nibiWorkspaceRefSchema,
    pluginName: nonEmptyString,
    marketplace: nonEmptyString,
  })
  .strict();
export const nibiPluginsDescribeResultSchema = z
  .object({
    components: z.array(nibiPluginComponentGroupSchema),
    diagnostics: z.array(nibiPluginDiagnosticSchema).optional(),
    // 插件包内 plugin.json 的展示性回退字段；未安装候选详情页信息区在商店 listing 缺失时兜底。
    metadata: z
      .object({
        author: z.string().optional(),
        authorUrl: z.string().optional(),
        homepage: z.string().optional(),
        version: z.string().optional(),
      })
      .strict()
      .optional(),
    // 安装前由插件包清单推导的声明；来源不可解析时缺省，UI 不渲染占位。
    declaration: nibiPluginDescribeDeclarationSchema.optional(),
  })
  .strict();
export type NibiPluginsDescribeResult = z.infer<typeof nibiPluginsDescribeResultSchema>;

export const nibiAutomationScheduleRuleSchema = z
  .object({
    unit: z.enum(["minute", "hourly", "daily", "weekly", "monthly", "yearly"]),
    interval: z.number().int().positive(),
    hour: z.number().int().min(0).max(23),
    minute: z.number().int().min(0).max(59),
    anchorAt: z.number().int(),
    weekdays: z.array(z.number().int().min(0).max(6)).optional(),
    monthDays: z.array(z.number().int().min(1).max(31)).optional(),
    /** yearly 用：1-12 人类月份。缺省回退 anchorAt 的月份（兼容未写该字段的旧记录）。 */
    months: z.array(z.number().int().min(1).max(12)).optional(),
    monthlyMode: z.enum(["date", "weekday"]).optional(),
  })
  .strict();
export type NibiAutomationScheduleRuleProtocol = z.infer<typeof nibiAutomationScheduleRuleSchema>;

/** 会话侧长间隔周期 carrier 的 unit 枚举（与 scheduleRule.unit 同集）。 */
export const nibiAutomationIntervalUnitSchema = z.enum([
  "minute",
  "hourly",
  "daily",
  "weekly",
  "monthly",
  "yearly",
]);

export const nibiAutomationProtocolSchema = z
  .object({
    automationId: nonEmptyString,
    title: z.string(),
    cronExpr: nonEmptyString,
    prompt: nonEmptyString,
    modelSelection: modelSelectionSchema.optional(),
    mode: nibiTaskModeSchema.optional(),
    targetTaskId: nonEmptyString.optional(),
    enabled: z.boolean(),
    lifecycleStatus: z.enum(["active", "completed", "failed", "paused"]),
    nextRunAt: timestampMsSchema.optional(),
    lastRunAt: timestampMsSchema.optional(),
    runCount: z.number().int().nonnegative(),
    recurring: z.boolean(),
    maxRuns: z.number().int().positive().optional(),
    // 自定义重复规则；缺省时调度回退到解析 cronExpr。会话卡片必须读到本字段才能展示
    // cron 无法表达的真实间隔（如每50小时、每40天，兼容 cronExpr 只是 0 * * * *）。
    scheduleRule: nibiAutomationScheduleRuleSchema.optional(),
  })
  .strict();
export type NibiAutomationProtocol = z.infer<typeof nibiAutomationProtocolSchema>;

export const nibiAutomationCreateParamsSchema = z
  .object({
    title: z.string().optional(),
    cronExpr: nonEmptyString,
    relativeDelayMinutes: z.number().int().positive().max(525_600).optional(),
    prompt: nonEmptyString,
    modelSelection: modelSelectionSchema.optional(),
    mode: nibiTaskModeSchema.optional(),
    targetTaskId: nonEmptyString.optional(),
    botDeliveryTarget: nibiAutomationBotDeliveryTargetSchema.optional(),
    recurring: z.boolean().optional(),
    maxRuns: z.number().int().positive().optional(),
    // 会话侧自定义重复 carrier：每 N 分钟/小时/天/周/月/年均通过此字段归一化为权威 scheduleRule，
    // cronExpr 仅作合法兼容展示。
    intervalUnit: nibiAutomationIntervalUnitSchema.optional(),
    interval: z.number().int().min(1).max(200).optional(),
  })
  .strict()
  // intervalUnit 与 interval 必须配对提交（只传一个无法确定真实间隔）。
  .refine((input) => (input.intervalUnit === undefined) === (input.interval === undefined), {
    message: "intervalUnit and interval must be set together",
    path: ["interval"],
  })
  // 周期 carrier 与一次性相对延迟语义冲突，禁止同传。
  .refine((input) => input.intervalUnit === undefined || input.relativeDelayMinutes === undefined, {
    message: "intervalUnit cannot combine with a relative delayMinutes",
    path: ["intervalUnit"],
  })
  .refine((input) => input.intervalUnit === undefined || input.recurring !== false, {
    message: "intervalUnit is a recurring carrier and cannot combine with recurring=false",
    path: ["recurring"],
  })
  .refine((input) => input.intervalUnit === undefined || input.maxRuns === undefined, {
    message: "intervalUnit is a recurring carrier and cannot combine with maxRuns",
    path: ["maxRuns"],
  });
export type NibiAutomationCreateProtocolParams = z.infer<typeof nibiAutomationCreateParamsSchema>;

export const nibiAutomationCreateResultSchema = z
  .object({ automation: nibiAutomationProtocolSchema })
  .strict();
export type NibiAutomationCreateProtocolResult = z.infer<typeof nibiAutomationCreateResultSchema>;

// App 控制反向请求：可信事实与 Host 已解析的输入分开；结果用 `{ok}` 信封，
// 让 4 个动作的成功/失败在同一个 schema 下传输（内核对两种分支都做严格检查）。
export const nibiAppControlParamsSchema = z
  .object({
    callerSessionId: nonEmptyString,
    callId: nonEmptyString,
    turnId: nonEmptyString.optional(),
    workspacePath: nonEmptyString,
    workspaceIdentity: nonEmptyString.optional(),
    input: z.unknown(),
  })
  .strict();
export type NibiAppControlParams = z.infer<typeof nibiAppControlParamsSchema>;

export const nibiAppControlErrorCodeSchema = z.enum([
  "invalid_input",
  "invalid_output",
  "forbidden",
  "unavailable",
  "conflict",
  "cancelled",
]);
export type NibiAppControlErrorCode = z.infer<typeof nibiAppControlErrorCodeSchema>;

export const nibiAppControlReplySchema = z.union([
  z.object({ ok: z.literal(true), result: z.unknown() }).strict(),
  z
    .object({
      ok: z.literal(false),
      error: z.object({ code: nibiAppControlErrorCodeSchema, message: nonEmptyString }).strict(),
    })
    .strict(),
]);
export type NibiAppControlReply = z.infer<typeof nibiAppControlReplySchema>;

export const nibiAutomationUpdateParamsSchema = z
  .object({
    automationId: nonEmptyString,
    title: nonEmptyString.optional(),
    cronExpr: nonEmptyString.optional(),
    prompt: nonEmptyString.optional(),
    recurring: z.boolean().optional(),
    maxRuns: z.number().int().positive().nullable().optional(),
    // 会话侧自定义重复 carrier（同 create 侧语义）。
    intervalUnit: nibiAutomationIntervalUnitSchema.optional(),
    interval: z.number().int().min(1).max(200).optional(),
  })
  .strict()
  .refine(
    (input) =>
      input.title !== undefined ||
      input.cronExpr !== undefined ||
      input.prompt !== undefined ||
      input.recurring !== undefined ||
      input.maxRuns !== undefined ||
      input.intervalUnit !== undefined,
    { message: "automation update requires at least one field" },
  )
  .refine((input) => input.maxRuns !== null || input.recurring === true, {
    message: "clearing maxRuns requires recurring=true",
    path: ["maxRuns"],
  })
  .refine((input) => input.recurring !== true || typeof input.maxRuns !== "number", {
    message: "recurring=true cannot be combined with a numeric maxRuns",
    path: ["maxRuns"],
  })
  // intervalUnit 与 interval 必须配对提交（同 create 侧语义）。
  .refine((input) => (input.intervalUnit === undefined) === (input.interval === undefined), {
    message: "intervalUnit and interval must be set together",
    path: ["interval"],
  })
  .refine((input) => input.intervalUnit === undefined || input.recurring !== false, {
    message: "intervalUnit is a recurring carrier and cannot combine with recurring=false",
    path: ["recurring"],
  })
  .refine(
    (input) =>
      input.intervalUnit === undefined ||
      input.maxRuns === undefined ||
      (input.maxRuns === null && input.recurring === true),
    {
      message:
        "intervalUnit is a recurring carrier and only allows maxRuns=null with recurring=true",
      path: ["maxRuns"],
    },
  );
export type NibiAutomationUpdateProtocolParams = z.infer<typeof nibiAutomationUpdateParamsSchema>;
export const nibiAutomationUpdateResultSchema = z
  .object({ automation: nibiAutomationProtocolSchema })
  .strict();
export type NibiAutomationUpdateProtocolResult = z.infer<typeof nibiAutomationUpdateResultSchema>;

export const nibiAutomationListParamsSchema = z.object({}).strict();
export type NibiAutomationListProtocolParams = z.infer<typeof nibiAutomationListParamsSchema>;
export const nibiAutomationListResultSchema = z
  .object({ automations: z.array(nibiAutomationProtocolSchema) })
  .strict();
export type NibiAutomationListProtocolResult = z.infer<typeof nibiAutomationListResultSchema>;

export const nibiAutomationCheckTaskBindingParamsSchema = z
  .object({ targetTaskId: nonEmptyString })
  .strict();
export type NibiAutomationCheckTaskBindingProtocolParams = z.infer<
  typeof nibiAutomationCheckTaskBindingParamsSchema
>;
export const nibiAutomationCheckTaskBindingResultSchema = z.object({ bound: z.boolean() }).strict();
export type NibiAutomationCheckTaskBindingProtocolResult = z.infer<
  typeof nibiAutomationCheckTaskBindingResultSchema
>;

export const nibiAutomationDeleteParamsSchema = z.object({ automationId: nonEmptyString }).strict();
export type NibiAutomationDeleteProtocolParams = z.infer<typeof nibiAutomationDeleteParamsSchema>;
export const nibiAutomationDeleteResultSchema = z.object({ deleted: z.boolean() }).strict();
export type NibiAutomationDeleteProtocolResult = z.infer<typeof nibiAutomationDeleteResultSchema>;

// Session 运行实例生命周期；不同于 session/stop（停止生成）。
export const sessionLifecycleParamsSchema = z.object({ sessionId: z.string().min(1) }).strict();
export const sessionLifecycleActivationParamsSchema = sessionLifecycleParamsSchema.extend({
  workspace: nibiWorkspaceRefSchema.optional(),
});
export const sessionLifecycleStateSchema = z.enum([
  "unloaded",
  "starting",
  "ready",
  "stopping",
  "faulted",
]);
export const sessionLifecycleOperationSchema = z.enum(["ensureReady", "stop", "restart"]);
export const sessionLifecycleFailureSchema = z
  .object({
    operation: sessionLifecycleOperationSchema,
    code: z.string(),
    message: z.string(),
  })
  .strict();
export const sessionLifecycleSnapshotSchema = z
  .object({
    sessionId: z.string().min(1),
    state: sessionLifecycleStateSchema,
    generation: z.number().int().nonnegative().default(0),
    revision: z.number().int().nonnegative().default(0),
    lastError: sessionLifecycleFailureSchema.nullable(),
  })
  .strict();
export const sessionLifecycleResultSchema = z.object({ completed: z.literal(true) }).strict();
export type SessionLifecycleState = z.infer<typeof sessionLifecycleStateSchema>;
export type SessionLifecycleOperation = z.infer<typeof sessionLifecycleOperationSchema>;
export type SessionLifecycleFailure = z.infer<typeof sessionLifecycleFailureSchema>;
export type SessionLifecycleSnapshot = z.infer<typeof sessionLifecycleSnapshotSchema>;

export const nibiProtocolMethods = {
  sessionLifecycleChanged: "session/lifecycle/changed",
  sessionLifecycleGetState: "session/lifecycle/getState",
  sessionLifecycleEnsureReady: "session/lifecycle/ensureReady",
  sessionLifecycleStop: "session/lifecycle/stop",
  sessionLifecycleRestart: "session/lifecycle/restart",
  runtimeCapabilities: "runtime/capabilities",
  computerUseOperationEvent: "computer-use/operation-event",
  sessionCreate: "session/create",
  sessionResume: "session/resume",
  sessionList: "session/list",
  sessionSubagents: "session/subagents",
  sessionRequestRuntimePreferences: "session/requestRuntimePreferences",
  subagentsReadRuntimeConfig: "subagents/readRuntimeConfig",
  sessionRead: "session/read",
  sessionMessages: "session/messages",
  sessionEvents: "session/events",
  sessionDebug: "session/debug",
  sessionSubscribe: "session/subscribe",
  // @deprecated（部分）：send 主路径已收敛 v4 sendText；仅剩 adapter 附件
  // 回退分支消费（v4 attachmentRef 上传/寄存命令面未建模），待附件命令面落地后移除。
  sessionSend: "session/send",
  // @deprecated：host 客户端方法已删（stop 已收敛 v4 stop 命令）。
  // wire case 留兼容（transport bypass 名单仍引用），随旧词整体删除时一并移除。
  sessionStop: "session/stop",
  // @deprecated：host 客户端方法已删（已收敛 v4 cancelBackgroundWork 命令）。
  // wire case 留兼容，随旧词整体删除时一并移除。
  sessionCancelBackgroundTask: "session/cancelBackgroundTask",
  // @deprecated：host 客户端方法已删（v4 forkAssistant 原生 handler 经
  // forkSessionAtMessage 钩子直调 server-operations.forkSession op）。wire case 与
  // fork params/result schema 保留＝op 存活面；fork record 归 v4 原生重写。
  sessionFork: "session/fork",
  sessionCompact: "session/compact",
  sessionGoal: "session/goal",
  sessionClose: "session/close",
  /** 受管 worktree 删除前卸载目录内的驻留会话（仅本地桌面 Host 编排调用）。 */
  sessionReleaseUnderDirectory: "session/releaseUnderDirectory",
  // setModel 仍被 nibiSessionService 的 desktop 旧链路消费；replayable
  // switchModelConfig 已直接由目标 Environment Registry 解析 Selection。
  sessionSetModel: "session/setModel",
  // replayable facade 的思考深度/模式已收敛 v4 switchModelConfig/
  // switchCollaborationMode；剩余消费 = nibiSessionService（desktop 旧链路，随
  // 桌面 v4 UI 收口清零）与 setMode 的 auto 值残留（v4 值域刻意排除 auto）。
  sessionSetThoughtLevel: "session/setThoughtLevel",
  sessionSetMode: "session/setMode",
  // Agent（Rust 内核）→ Host 的反向请求：收集输入附件时读取回复语言（Host 级值，不按 workspace 路由）。
  sessionReadReplyLanguage: "session/readReplyLanguage",
  workspaceReadPresentation: "workspace/readPresentation",
  workspaceHookTrustGrant: "workspace/hooks/trustGrant",
  // 进程级 Account Provider Config 与 workspace 运行目录分离。
  providerUpdateAccountConfig: "provider/updateAccountConfig",
  providerRefreshRegistry: "provider/refreshRegistry",
  workspaceUpdateInteractionPreferences: "workspace/updateInteractionPreferences",
  workspaceUpdateModelIoPreferences: "workspace/updateModelIoPreferences",
  // 动态工作流灰度门禁：host 在 agent 就绪时同步。
  workspaceUpdateDynamicWorkflowPolicy: "workspace/updateDynamicWorkflowPolicy",
  // LLM 执行面在 CLI，直连不可行；消费仅 services 内部
  // （commit message），待 v4 workspace 查询/命令面覆盖后移除。
  workspaceGenerateText: "workspace/generateText",
  workspaceCancelGenerateText: "workspace/cancelGenerateText",
  providerTestModelConnectivity: "provider/testModelConnectivity",
  mcpList: "mcp/list",
  mcpReadResource: "mcp/readResource",
  mcpUiOpenInstance: "mcp/uiOpenInstance",
  mcpUiCloseInstance: "mcp/uiCloseInstance",
  mcpUiValidateInstance: "mcp/uiValidateInstance",
  mcpUiSampling: "mcp/uiSampling",
  mcpUiCancelSampling: "mcp/uiCancelSampling",
  mcpUiCallTool: "mcp/uiCallTool",
  mcpUiCancelCall: "mcp/uiCancelCall",
  mcpUiReadResource: "mcp/uiReadResource",
  mcpUiListResources: "mcp/uiListResources",
  mcpUiListResourceTemplates: "mcp/uiListResourceTemplates",
  mcpUiSubscribeResource: "mcp/uiSubscribeResource",
  mcpUiUnsubscribeResource: "mcp/uiUnsubscribeResource",
  // App-Provided Tools：页面工具登记 / 注销，与模型调用的认领 / 回传（信箱投递走 v4 live 增量）。
  mcpUiRegisterAppTools: "mcp/uiRegisterAppTools",
  mcpUiUnregisterAppTools: "mcp/uiUnregisterAppTools",
  mcpUiClaimAppToolCall: "mcp/uiClaimAppToolCall",
  mcpUiResolveAppToolCall: "mcp/uiResolveAppToolCall",
  pluginsList: "plugins/list",
  pluginsReferenceCatalog: "plugins/referenceCatalog",
  pluginsListUiSurfaces: "plugins/listUiSurfaces",
  pluginsReferenceCatalogWithCategory: "plugins/referenceCatalogWithCategory",
  skillsReferenceCatalog: "skills/referenceCatalog",
  // 已保存工作流的 GUI 中枢：workspace 级、无会话。
  workflowsList: "workflows/list",
  workflowsGet: "workflows/get",
  workflowsUpdateMeta: "workflows/updateMeta",
  workflowsDelete: "workflows/delete",
  workflowsRuns: "workflows/runs",
  // 在项目档 / 全局档之间移动同名文件。
  workflowsMove: "workflows/move",
  // 完成卡的「直接保存」与「已保存」判定（docs/dynamic-workflow/transcript-and-notifications.md）：
  // 前者按 runId 从 journal 取脚本落盘，后者回答「这次 run 对应哪个已保存工作流」。
  workflowsSave: "workflows/save",
  workflowsForRun: "workflows/forRun",
  pluginsResolveSuggestedReference: "plugins/resolveSuggestedReference",
  pluginsSetEnabled: "plugins/setEnabled",
  pluginsConsent: "plugins/consent",
  // 工作区目录插件信任：设置页逐个「信任/撤销」写入用户域存储（信任后新会话生效）。
  pluginsWorkspaceTrust: "plugins/workspaceTrust",
  pluginsOverview: "plugins/overview",
  pluginsMarketplaceAdd: "plugins/marketplace/add",
  pluginsMarketplaceRemove: "plugins/marketplace/remove",
  pluginsMarketplaceUpdate: "plugins/marketplace/update",
  pluginsInstall: "plugins/install",
  pluginsCancelOperation: "plugins/cancelOperation",
  pluginsUninstall: "plugins/uninstall",
  pluginsUpdate: "plugins/update",
  pluginsRestoreBuiltin: "plugins/restoreBuiltin",
  pluginsConfigure: "plugins/configure",
  pluginsResetConfig: "plugins/resetConfig",
  pluginsValidate: "plugins/validate",
  pluginsDescribe: "plugins/describe",
  pluginsAudit: "plugins/audit",
  automationCreate: "automation/create",
  // App-exclusive 会话控制：agent（Node/Rust 内核）→ Host 的反向请求。
  appControlListProjects: "appControl/listProjects",
  appControlOpenSession: "appControl/openSession",
  appControlSetSessionArchived: "appControl/setSessionArchived",
  appControlSetSessionPinned: "appControl/setSessionPinned",
  appControlSessionArchived: "appControl/sessionArchived",
  appControlCancel: "appControl/cancel",
  topicResourceRead: "topic/resource/read",
  channelReply: "bot/channel/reply",
  topicResourceCancel: "topic/resource/cancel",
  automationUpdate: "automation/update",
  automationCheckTaskBinding: "automation/checkTaskBinding",
  automationList: "automation/list",
  automationDelete: "automation/delete",
  // @deprecated：host 消费已清零（nibiAgentService 改走 v4/usage/stats）。
  // 仅剩 CLI server 的 wire 兼容 case；随旧词整体删除时一并移除。
  usageStats: "usage/stats",
  // NIBI Protocol 对 agent 只暴露 session-first 方法；task 是 UI 投影概念，不能泄露进协议方法名。
  // @deprecated：host 已改走 v4/conversation/usage；后续与 usage/stats 一并移除。
  sessionUsage: "session/usage",
  // 资源管理器：CLI 回报其 MCP 子进程 pid 与插件归属（纯内存，无 I/O），采样在 Host 侧完成。
  processChildProcesses: "process/childProcesses",
  processNetworkCapture: "process/networkCapture",
  interactionRequestPermission: "interaction/requestPermission",
  interactionRequestUserInput: "interaction/requestUserInput",
  interactionRequestProviderRuntimeHeaders: "interaction/requestProviderRuntimeHeaders",
  // browser-use 反向请求由 agent 发起，host 转给 main 中的 CDP executor。
  interactionBrowserList: "interaction/browserList",
  interactionBrowserExecute: "interaction/browserExecute",
} as const;

export type NibiProtocolMethod = (typeof nibiProtocolMethods)[keyof typeof nibiProtocolMethods];

export const nibiProtocolEmptyResultSchema = z.object({}).strict();

// 最新 V4 主链已不再依赖旧版全量方法表；这里仅保留仍被兼容测试和 browser broker
// 消费的最小契约集合，避免重新引入已移除的 legacy 方法。
export const nibiProtocolSessionMethodContracts = {
  [nibiProtocolMethods.mcpUiOpenInstance]: {
    params: nibiMcpUiOpenInstanceParamsSchema,
    result: nibiMcpUiOpenInstanceResultSchema,
  },
  [nibiProtocolMethods.mcpUiCloseInstance]: {
    params: nibiMcpUiCloseInstanceParamsSchema,
    result: nibiMcpUiCloseInstanceResultSchema,
  },
  [nibiProtocolMethods.mcpUiValidateInstance]: {
    params: nibiMcpUiCloseInstanceParamsSchema,
    result: nibiMcpUiResourceSubscriptionResultSchema,
  },
  [nibiProtocolMethods.workspaceHookTrustGrant]: {
    params: nibiWorkspaceHookTrustGrantParamsSchema,
    result: nibiWorkspaceHookTrustGrantResultSchema,
  },
  [nibiProtocolMethods.mcpList]: {
    params: nibiMcpListParamsSchema,
    result: nibiMcpListResultSchema,
  },
  [nibiProtocolMethods.mcpReadResource]: {
    params: nibiMcpReadResourceParamsSchema,
    result: nibiMcpReadResourceResultSchema,
  },
  [nibiProtocolMethods.mcpUiSampling]: {
    params: nibiMcpUiSamplingParamsSchema,
    result: nibiMcpUiSamplingResultSchema,
  },
  [nibiProtocolMethods.mcpUiCancelSampling]: {
    params: nibiMcpUiCancelSamplingParamsSchema,
    result: nibiMcpUiCancelCallResultSchema,
  },
  [nibiProtocolMethods.mcpUiCallTool]: {
    params: nibiMcpUiCallToolParamsSchema,
    result: nibiMcpUiCallToolResultSchema,
  },
  [nibiProtocolMethods.mcpUiCancelCall]: {
    params: nibiMcpUiCancelCallParamsSchema,
    result: nibiMcpUiCancelCallResultSchema,
  },
  [nibiProtocolMethods.mcpUiReadResource]: {
    params: nibiMcpUiReadResourceParamsSchema,
    result: nibiMcpUiReadResourceResultSchema,
  },
  [nibiProtocolMethods.mcpUiListResources]: {
    params: nibiMcpUiListResourcesParamsSchema,
    result: nibiMcpUiListResourcesResultSchema,
  },
  [nibiProtocolMethods.mcpUiListResourceTemplates]: {
    params: nibiMcpUiListResourcesParamsSchema,
    result: nibiMcpUiListResourceTemplatesResultSchema,
  },
  [nibiProtocolMethods.mcpUiSubscribeResource]: {
    params: nibiMcpUiResourceSubscriptionParamsSchema,
    result: nibiMcpUiResourceSubscriptionResultSchema,
  },
  [nibiProtocolMethods.mcpUiUnsubscribeResource]: {
    params: nibiMcpUiResourceSubscriptionParamsSchema,
    result: nibiMcpUiResourceSubscriptionResultSchema,
  },
  [nibiProtocolMethods.mcpUiRegisterAppTools]: {
    params: nibiMcpUiRegisterAppToolsParamsSchema,
    result: nibiMcpUiRegisterAppToolsResultSchema,
  },
  [nibiProtocolMethods.mcpUiUnregisterAppTools]: {
    params: nibiMcpUiUnregisterAppToolsParamsSchema,
    result: nibiMcpUiUnregisterAppToolsResultSchema,
  },
  [nibiProtocolMethods.mcpUiClaimAppToolCall]: {
    params: nibiMcpUiClaimAppToolCallParamsSchema,
    result: nibiMcpUiAppToolAcceptedResultSchema,
  },
  [nibiProtocolMethods.mcpUiResolveAppToolCall]: {
    params: nibiMcpUiResolveAppToolCallParamsSchema,
    result: nibiMcpUiAppToolAcceptedResultSchema,
  },
  [nibiProtocolMethods.interactionBrowserList]: {
    params: nibiBrowserListParamsSchema,
    result: nibiBrowserListResultSchema,
  },
  [nibiProtocolMethods.interactionBrowserExecute]: {
    params: nibiBrowserExecuteParamsSchema,
    result: nibiBrowserExecuteResultSchema,
  },
} as const satisfies Partial<
  Record<NibiProtocolMethod, { params: z.ZodTypeAny; result: z.ZodTypeAny }>
>;

export type NibiProtocolSessionMethodContract =
  (typeof nibiProtocolSessionMethodContracts)[keyof typeof nibiProtocolSessionMethodContracts];

// 启动入口的独立存储命令与严格结果 schema，和 CLI 共用一份契约。
export const STORAGE_MIGRATION_COMMAND = "storage-migrate";
export const storageMigrationReportSchema = z
  .object({
    version: z.literal(1),
    kind: z.literal("storage-migrated"),
    applied: z.array(z.string()),
    backupPath: z.string().optional(),
    backupSkipped: z.boolean(),
  })
  .strict();

/** 仅存储准备子进程的私有控制帧，原始路径不进入业务事件或遥测。 */
export const nibiStoragePreparationFrameSchema = z.discriminatedUnion("method", [
  z
    .object({
      method: z.literal("startup/storagePath"),
      params: z.object({ path: z.string().min(1).max(32768) }).strict(),
    })
    .strict(),
  z
    .object({ method: z.literal("startup/storagePrepared"), params: z.object({}).strict() })
    .strict(),
  z
    .object({ method: z.literal("startup/storageState"), params: nibiStorageStartupStateSchema })
    .strict(),
]);
export const nibiStoragePathReadySchema = z
  .object({ method: z.literal("startup/storagePathReady"), reuse: z.boolean().optional() })
  .strict();

// 桌面本地 TTFT 的严格事实合同；检查点不能替代实际内容帧。
export { localTtftFactsSchema } from "../localTtft.js";
// 群来源由可信 Host 注入，V4 命令与持久化输入使用相同运行时校验。
export {
  botIdentitySchema,
  botTopicInputMessageSchema,
  botGroupInputSourceSchema,
  type BotGroupInputSource,
} from "../bots.js";
export {
  botTopicContextSchema,
  botTopicMessageSchema,
  type BotTopicHistoryBatch,
  type BotTopicMessage,
} from "../bots.js";
