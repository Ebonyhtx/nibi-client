// ============================================================
// Bash Tool Handler
// ============================================================

import { matchDangerousCommand } from "./guarded/command.js";
import { analyzeCmdCommand } from "./guarded/cmd.js";
import { analyzeBashCommand, directAdbWord } from "./bash-command-parser.js";
import {
  BashInputSchema,
  BashInputJsonSchema,
  BashOutputJsonSchema,
  BashOutputSchema,
  CoreErrorType,
  SessionEventType,
  createCoreError,
  traceContextToLogContext,
  type BashInput,
  type BashOutput,
  type BackgroundExecutionStartResult,
  type CommandCategory,
  type CommandExecutionSpanWriter,
  type CommandShellKind,
  type ExecutionEvent,
  type ExecutionResult,
  type ExecutionRequest,
  type ExecutionRunOptions,
  type ExecutionShellSelection,
  type TraceContext,
} from "@nibi/contracts";
import {
  shouldInjectEmbeddedSearchBashPrelude,
  supportsEmbeddedSearchShellSelection,
} from "../../embedded-search/shell.js";
import type {
  ToolEntry,
  ToolExecutionContext,
  ToolHandler,
  ToolRuntimePermissionCapability,
  ToolRuntimePermissionCapabilityContext,
} from "../types.js";
import { resolveToolWorkingDirectory } from "../path-policy.js";
import { decideBashCwdPolicy } from "./bash-cwd-policy.js";
export {
  getBashActivityDescription,
  getBashAutoClassifierInput,
  getBashDescription,
  getBashToolUseSummary,
  getBashUserFacingName,
} from "./bash-metadata.js";
import { readStringProperty } from "./bash-metadata.js";
import { formatBashModelContent, formatPersistedBashModelContent } from "./bash-model-content.js";

/** session shell selection 尚未初始化时 guarded matcher 采用的文法；与 readonly 判定的假设一致。 */
const GUARDED_DEFAULT_DIALECT: ExecutionShellSelection["dialect"] = "posix";
import { createBashProviderDescription } from "./bash-prompt.js";
import {
  createBashBackgroundPerformanceTelemetry,
  createEmptyBashPerformanceTelemetry,
  toBashOutput,
  type BashProgressTiming,
} from "./bash-output.js";
import {
  attachToolExecutionTelemetry,
  classifyCommand,
  classifySafeCommandIdentity,
} from "./tool-perf.js";
import { applyBashReadFileStateEffects } from "./bash-read-file-state.js";
import {
  prepareBashPermissionMatcherForCommand,
  isBashReadOnlyCommand,
  isRuntimeReadOnlyBashCommand,
  type BashPermissionMatcher,
} from "./bash-semantics.js";
import type { BashReadonlyRuntimeContext } from "./bash-git-runtime-safety.js";
import { isBashAutoBackgroundEligible } from "./bash-background-policy.js";
import { supportsBashBackgroundLifecycle } from "./bash-background-lifecycle.js";
import { resolveBashPermissionRulePolicy } from "./bash-command-permission-policy.js";
import {
  DEFAULT_BASH_TIMEOUT_POLICY,
  resolveBashTimeoutMs,
  type BashTimeoutPolicy,
} from "../bash-timeout-policy.js";

const MAX_INLINE_OUTPUT_BYTES = 30_000;
const MAX_RUNTIME_PERSISTED_OUTPUT_BYTES = 5 * 1024 * 1024 * 1024;
const BASH_PROVIDER_DESCRIPTION = createBashProviderDescription({
  defaultTimeoutMs: DEFAULT_BASH_TIMEOUT_POLICY.defaultTimeoutMs,
  maxTimeoutMs: DEFAULT_BASH_TIMEOUT_POLICY.maxTimeoutMs,
});

export function getBashPrompt(
  timeoutPolicy: BashTimeoutPolicy = DEFAULT_BASH_TIMEOUT_POLICY,
): string {
  return createBashProviderDescription({
    defaultTimeoutMs: timeoutPolicy.defaultTimeoutMs,
    maxTimeoutMs: timeoutPolicy.maxTimeoutMs,
  });
}

export function isBashInputReadOnly(
  input: unknown,
  context?: ToolRuntimePermissionCapabilityContext,
): boolean {
  const command = readStringProperty(input, "command");
  return command ? isBashReadOnlyCommand(command, bashReadonlyRuntimeContext(context)) : false;
}

export function isBashInputConcurrencySafe(
  input: unknown,
  context?: ToolRuntimePermissionCapabilityContext,
): boolean {
  return isBashInputReadOnly(input, context);
}

export function checkBashInputPermissions(
  input: unknown,
  context?: ToolRuntimePermissionCapabilityContext,
): { behavior: "allow" } | undefined {
  return resolveBashPermissionCapability(input, context) ? { behavior: "allow" } : undefined;
}

export function prepareBashPermissionMatcher(
  input: unknown,
  context?: ToolRuntimePermissionCapabilityContext,
): BashPermissionMatcher | undefined {
  const command = readStringProperty(input, "command");
  return command === undefined
    ? undefined
    : prepareBashPermissionMatcherForCommand(command, bashReadonlyRuntimeContext(context));
}

/**
 * 只读/前缀判定与执行必须使用同一 shell 文法。selection 缺失仍按 POSIX 处理（基础设施
 * 尚未初始化不等于 CMD）；只有显式 cmd/legacy-shell 才让 Bash AST 让位给 exact 规则。
 */
function bashReadonlyRuntimeContext(
  context?: ToolRuntimePermissionCapabilityContext,
): BashReadonlyRuntimeContext | undefined {
  if (!context) return undefined;
  return {
    dialect: context.bashShellSelection?.dialect ?? GUARDED_DEFAULT_DIALECT,
    workingDirectory: context.workingDirectory,
    workspaceRoot: context.workspaceRoot,
  };
}

export function resolveBashPermissionCapability(
  input: unknown,
  context?: ToolRuntimePermissionCapabilityContext,
): ToolRuntimePermissionCapability | undefined {
  const command = readStringProperty(input, "command");
  if (command && context?.mode === "guarded") {
    // selection 缺失是基础设施状态而非语法边界；与下方 isRuntimeReadOnlyBashCommand 一致按 POSIX
    // 文法匹配，避免 guarded 在 selection 尚未初始化时静默退回 YOLO。显式 legacy-shell 仍 unsupported。
    const match = matchDangerousCommand(
      command,
      context.bashShellSelection?.dialect ?? GUARDED_DEFAULT_DIALECT,
    );
    if (match.status === "matched") return { userApprovalRule: match.ruleId };
  }
  if (!command || !isRuntimeReadOnlyBashCommand(command, bashReadonlyRuntimeContext(context)))
    return undefined;
  return {
    destructive: false,
    needsApproval: false,
    readOnly: true,
    riskLevel: "low" as const,
    sideEffectScope: "none" as const,
    permission: {
      needsApproval: false,
      riskLevel: "low" as const,
      sideEffectScope: "none" as const,
    },
  };
}

export const bashHandler: ToolHandler = (input, context) =>
  executeBashHandler(input, context, DEFAULT_BASH_TIMEOUT_POLICY);

function createBashHandler(timeoutPolicy: BashTimeoutPolicy): ToolHandler {
  return (input, context) => executeBashHandler(input, context, timeoutPolicy);
}

async function executeBashHandler(
  input: unknown,
  context: ToolExecutionContext,
  timeoutPolicy: BashTimeoutPolicy,
): Promise<BashOutput> {
  const parsed = BashInputSchema.parse(input) as BashInput;
  const executionPort = context.executionPort;

  if (!executionPort) {
    throw createCoreError(
      CoreErrorType.ConfigurationError,
      "ExecutionPort is not configured for Bash tool",
      {
        context: {
          toolCallId: context.toolCallId,
          toolName: "Bash",
        },
        recoverable: false,
      },
    );
  }

  if (parsed.command.trim().length === 0) {
    const commandTelemetry = startBashCommandTelemetry(parsed, context);
    commandTelemetry?.finishCompleted();
    return emptyBashOutput(parsed);
  }

  const request = createExecutionRequest(parsed, context, timeoutPolicy);
  if (request.command.mode === "shell") {
    // adb 直接执行的准入（上游 04-bash.md「Direct adb execution admission」）：识别命令词 →
    // 解析校验（工作区外才放行）→ 词替换钉死绝对路径。检查与执行同一目标；审批绕不过
    // workspace 拒绝，前后台与自动后台共用此准备。
    request.command.command = await prepareAdbCommand(parsed.command, context, request.cwd!);
  }
  const progressTiming: BashProgressTiming = {};
  const commandTelemetry = startBashCommandTelemetry(parsed, context);
  let startedPid: number | undefined;
  const runOptions = createExecutionRunOptions(context, progressTiming, commandTelemetry, (pid) => {
    startedPid = pid;
  });
  // 闲时后台归属由 Runtime 生命周期保留，Bash 复用普通显式/超时后台路径。
  const eligibleForAutoBackground = isBashAutoBackgroundEligible(parsed);
  const backgroundLifecyclePort = supportsBashBackgroundLifecycle(executionPort)
    ? executionPort
    : undefined;

  if (parsed.run_in_background && !backgroundLifecyclePort) {
    throw createCoreError(
      CoreErrorType.ConfigurationError,
      "ExecutionPort does not support the Bash background lifecycle",
      {
        context: {
          toolCallId: context.toolCallId,
          toolName: "Bash",
        },
        recoverable: false,
      },
    );
  }

  const runCommand = async () =>
    parsed.run_in_background && backgroundLifecyclePort
      ? backgroundLifecyclePort.runBashWithBackgroundLifecycle(
          request,
          { mode: "explicit" },
          runOptions,
        )
      : eligibleForAutoBackground && backgroundLifecyclePort
        ? backgroundLifecyclePort.runBashWithBackgroundLifecycle(
            request,
            { mode: "auto_on_timeout" },
            runOptions,
          )
        : {
            kind: "foreground" as const,
            result: await executionPort.run(request, runOptions),
          };
  const runResult = commandTelemetry
    ? await commandTelemetry.run(async () => {
        const observed = await runCommand();
        if (observed.kind === "backgrounded") {
          commandTelemetry.finishBackgrounded();
        } else {
          finishBashCommandTelemetry(commandTelemetry, observed.result);
        }
        return observed;
      })
    : await runCommand();

  logBashProcessEnded(context, runResult, startedPid);

  if (runResult.kind === "backgrounded") {
    return toBackgroundedBashOutput(runResult.task, parsed);
  }

  const result = runResult.result;
  const cwdDecision = decideBashCwdPolicy({
    status: result.status,
    exitCode: result.exitCode,
    resolvedCwd: result.resolvedCwd,
    workspaceRoot: context.workspaceRoot,
    runtimeScope: context.runtimeScope,
  });
  if (cwdDecision.nextWorkingDirectory) {
    // 主线程 Bash 成功后会保留项目内 cwd；
    // 离开项目边界时 reset 回原始工作区，并把 reset 文案放进 Bash stderr。
    await context.setWorkingDirectory?.(cwdDecision.nextWorkingDirectory);
  }
  const output = await toBashOutput(result, parsed, context, {
    progressTiming,
    stderrSuffix: cwdDecision.stderrSuffix,
  });
  await applyBashReadFileStateEffects({
    command: parsed.command,
    context,
    output,
    result,
  });
  return output;
}

function emptyBashOutput(input: BashInput): BashOutput {
  return attachToolExecutionTelemetry(
    {
      stdout: "",
      stderr: "",
      interrupted: false,
      isImage: false,
      noOutputExpected: false,
      status: "completed",
      dangerouslyDisableSandbox: input.dangerouslyDisableSandbox,
    },
    createEmptyBashPerformanceTelemetry(input),
  );
}

function toBackgroundedBashOutput(
  task: BackgroundExecutionStartResult,
  input: BashInput,
): BashOutput {
  return attachToolExecutionTelemetry(
    {
      stdout: "",
      stderr: "",
      interrupted: false,
      status: "backgrounded",
      backgroundTaskId: task.taskId,
      rawOutputPath: task.outputPath,
      persistedOutputPath: task.outputPath,
      stdoutPersistedOutputPath: task.stdoutPersistedOutputPath,
      stderrPersistedOutputPath: task.stderrPersistedOutputPath,
      dangerouslyDisableSandbox: input.dangerouslyDisableSandbox,
    },
    createBashBackgroundPerformanceTelemetry(input),
  );
}

function createExecutionRunOptions(
  context: ToolExecutionContext,
  progressTiming?: BashProgressTiming,
  telemetry?: CommandExecutionSpanWriter,
  onStarted?: (pid: number | undefined) => void,
): ExecutionRunOptions {
  return {
    signal: context.abortSignal,
    onEvent: async (event) => {
      if (event.type === "started") {
        onStarted?.(event.pid);
        // 与 Rust 侧同名：pid + toolCallId。Bash 的进度事件已带这两个字段，进程日志沿用
        // 同一身份，便于把 spawn/exit 与 tool call 关联起来。
        context.logger?.info("Bash process started", {
          ...bashProcessLogContext(context),
          event: "bash.process.started",
          pid: event.pid,
          startedAt: event.timestamp.toISOString(),
        });
        return;
      }
      if (event.type !== "progress") return;
      if (
        progressTiming &&
        progressTiming.firstOutputMs === undefined &&
        event.stdoutBytes + event.stderrBytes > 0
      ) {
        progressTiming.firstOutputMs = Math.max(0, Math.round(event.elapsedMs));
        telemetry?.markFirstOutput();
      }
      await emitProgressEvent(event, context);
    },
  };
}

function logBashProcessEnded(
  context: ToolExecutionContext,
  runResult:
    | { kind: "foreground"; result: ExecutionResult }
    | { kind: "backgrounded"; task: BackgroundExecutionStartResult },
  startedPid: number | undefined,
): void {
  if (runResult.kind === "backgrounded") {
    context.logger?.info("Bash process backgrounded", {
      ...bashProcessLogContext(context),
      event: "bash.process.backgrounded",
      pid: runResult.task.pid ?? startedPid,
      taskId: runResult.task.taskId,
    });
    return;
  }
  const result = runResult.result;
  context.logger?.info("Bash process completed", {
    ...bashProcessLogContext(context),
    cancelled: result.cancelled,
    durationMs: result.durationMs,
    event: "bash.process.completed",
    exitCode: result.exitCode,
    pid: result.pid ?? startedPid,
    signal: result.signal,
    status: bashProcessLogStatus(result.status),
    timedOut: result.timedOut,
  });
}

/** LogContext.status 的封闭枚举比 ExecutionStatus 窄；timed_out/spawn_error 归入 failed。 */
function bashProcessLogStatus(
  status: ExecutionResult["status"],
): "cancelled" | "completed" | "failed" {
  if (status === "completed") return "completed";
  if (status === "cancelled") return "cancelled";
  return "failed";
}

function bashProcessLogContext(context: ToolExecutionContext): Record<string, unknown> {
  const trace = context.traceContext
    ? traceContextToLogContext(context.traceContext)
    : { sessionId: context.sessionId, traceId: context.traceId };
  return {
    ...trace,
    module: "core.tool.handlers.bash",
    sessionId: context.sessionId,
    toolCallId: context.toolCallId,
    toolName: "Bash",
    turnId: context.turnId,
  };
}

function startBashCommandTelemetry(
  input: BashInput,
  context: ToolExecutionContext,
): CommandExecutionSpanWriter | undefined {
  const identity = classifySafeCommandIdentity(input.command);
  return context.telemetry?.startCommand({
    category: commandCategory(input.command),
    commandCount: identity.count ?? 0,
    safeName: identity.name ?? "other",
    sandboxed: input.dangerouslyDisableSandbox !== true,
    shellKind: commandShellKind(context.bashShellSelection),
  });
}

function finishBashCommandTelemetry(
  telemetry: CommandExecutionSpanWriter | undefined,
  result: ExecutionResult,
): void {
  if (!telemetry) return;
  if (result.exitCode !== undefined) telemetry.setExitCode(result.exitCode);
  if (result.signal) telemetry.setSignal(result.signal);
  telemetry.setOutputBytes(result.stdout.bytes + result.stderr.bytes);
  telemetry.setTimedOut(result.timedOut);

  if (result.timedOut) {
    telemetry.markTerminationRequested("timeout");
    telemetry.finishFailed("timeout", "timeout", result.error);
  } else if (result.cancelled) {
    telemetry.markTerminationRequested("cancelled");
    telemetry.finishCancelled("abort_signal");
  } else if (result.status === "spawn_error") {
    telemetry.finishFailed("spawn", "configuration", result.error);
  } else if (result.status === "failed" && result.error) {
    // 非零退出码是命令事实（例如 grep 未匹配），不等同于执行框架失败。
    // 只有 Adapter 明确提供结构化 failure 时才污染 command failure rate。
    telemetry.finishFailed("execute", "internal", result.error);
  } else {
    telemetry.finishCompleted();
  }
}

function commandCategory(command: string): CommandCategory {
  switch (classifyCommand(command)) {
    case "git":
      return "git";
    case "package":
      return "package_manager";
    case "build":
      return "build";
    case "test":
      return "test";
    case "network":
      return "network";
    default:
      return "shell";
  }
}

function commandShellKind(
  selection: ToolExecutionContext["bashShellSelection"],
): CommandShellKind | undefined {
  const displayName = selection?.display.name.toLowerCase();
  if (displayName?.includes("powershell")) return "powershell";
  if (displayName?.includes("zsh")) return "zsh";
  if (displayName?.includes("bash")) return "bash";
  if (selection?.dialect === "cmd") return "cmd";
  if (selection?.dialect === "posix") return "sh";
  return selection ? "other" : undefined;
}

async function emitProgressEvent(
  event: Extract<ExecutionEvent, { type: "progress" }>,
  context: ToolExecutionContext,
): Promise<void> {
  if (!context.emitEvent) return;

  await context.emitEvent({
    id: crypto.randomUUID() as any,
    sessionId: context.sessionId,
    turnId: context.turnId,
    type: SessionEventType.ToolCallProgress,
    timestamp: event.timestamp,
    traceId: context.traceId,
    sequenceNumber: 0,
    payload: {
      toolCallId: context.toolCallId,
      toolName: "Bash",
      elapsedMs: event.elapsedMs,
      pid: event.pid,
      stdoutBytes: event.stdoutBytes,
      stderrBytes: event.stderrBytes,
      outputBytes: event.stdoutBytes + event.stderrBytes,
      outputPreview: event.outputPreview,
      stdoutTail: event.stdoutTail,
      stderrTail: event.stderrTail,
    },
  });
}

/**
 * adb 直接执行的准入（上游 04-bash.md「Direct adb execution admission」）。用选定方言的解析器找出
 * 「命令词位置」的 adb（legacy-shell 只按 POSIX 识别，Windows 不再产出；**不**再额外用 CMD 解析器
 * 分析同一命令——CMD 不认 POSIX 单引号和 heredoc，会把文本里的 adb 当命令改写）。每个词异步解析：
 * 工作区路径拒绝（`workspace-adb-blocked`）、找不到拒绝（`adb-not-found`）、合法 SDK 词替换为已校验的
 * canonical 绝对路径。所有识别出的 invocation 全部检查完才放行，复合命令不存在先跑前段。
 */
async function prepareAdbCommand(
  command: string,
  context: ToolExecutionContext,
  cwd: string,
): Promise<string> {
  const dialect = context.bashShellSelection?.dialect ?? GUARDED_DEFAULT_DIALECT;
  const cmd = dialect === "cmd";
  const windows = cmd || dialect === "git-bash";
  const invocations = cmd
    ? analyzeCmdCommand(command).commands
    : analyzeBashCommand(command).commands.map((invocation) => invocation.words);
  const replacements = new Map<number, { end: number; text: string }>();
  for (const words of invocations) {
    const word = directAdbWord(words, windows, cmd, command);
    if (!word || replacements.has(word.start)) continue;
    const resolve = context.executionPort?.resolveAdbExecutable;
    if (!resolve)
      throw createCoreError(
        CoreErrorType.ConfigurationError,
        "Execution adapter cannot resolve adb safely",
      );
    const result = await resolve.call(context.executionPort, {
      file: word.value,
      cwd,
      workspaceRoot: context.workspaceRoot,
    });
    if (result.status !== "resolved")
      throw createCoreError(
        result.status === "workspace" ? CoreErrorType.PermissionDenied : CoreErrorType.ConfigurationError,
        result.status === "workspace"
          ? "Workspace-controlled adb execution is blocked. Use an installed SDK outside the workspace."
          : "adb was not found outside the workspace. Configure Android SDK/PATH or use an installed SDK absolute path.",
        {
          context: {
            reason: result.status === "workspace" ? "workspace-adb-blocked" : "adb-not-found",
          },
          recoverable: true,
        },
      );
    // 原禁令按名称误伤合法 SDK；校验后固定到真实绝对路径，避免 Shell 再查找时执行项目里的 adb。
    if (cmd && /[%!"\r\n]/.test(result.path)) {
      throw createCoreError(
        CoreErrorType.ConfigurationError,
        "adb path cannot be safely quoted for CMD",
      );
    }
    const path = dialect === "git-bash" ? result.path.replaceAll("\\", "/") : result.path;
    const text = cmd ? `"${path}"` : `'${path.replaceAll("'", "'\\''")}'`;
    replacements.set(word.start, { end: word.end, text });
  }
  for (const [start, item] of [...replacements].sort(([a], [b]) => b - a)) {
    command = command.slice(0, start) + item.text + command.slice(item.end);
  }
  return command;
}

function createExecutionRequest(
  input: BashInput,
  context: ToolExecutionContext,
  timeoutPolicy: BashTimeoutPolicy,
): ExecutionRequest {
  const shellSelection = context.bashShellSelection;
  const bashPrelude =
    shouldInjectEmbeddedSearchBashPrelude() &&
    context.embeddedSearch?.enabled === true &&
    context.embeddedSearch.backend &&
    supportsEmbeddedSearchShellSelection(shellSelection)
      ? {
          kind: "embedded-search" as const,
          backend: context.embeddedSearch.backend,
          ...(context.embeddedSearch.findAndGrepEnabled === false
            ? { findAndGrepEnabled: false }
            : {}),
        }
      : undefined;
  return {
    command: {
      mode: "shell",
      command: input.command,
      shellProfile: "posix-bash",
      ...(shellSelection ? { shellOverride: shellSelection } : {}),
    },
    cwd: resolveToolWorkingDirectory(undefined, {
      operation: "execute",
      workingDirectory: context.workingDirectory,
      workspaceRoot: context.workspaceRoot,
    }),
    ...(bashPrelude ? { bashPrelude } : {}),
    captureCwdAfterSuccess: input.run_in_background ? undefined : true,
    timeoutMs: resolveBashTimeoutMs(input.timeout, timeoutPolicy),
    outputLimit: {
      maxInlineBytes: MAX_INLINE_OUTPUT_BYTES,
      maxBufferBytes: MAX_INLINE_OUTPUT_BYTES,
      maxPersistedBytes: MAX_RUNTIME_PERSISTED_OUTPUT_BYTES,
      persistOutput: input.run_in_background ? "always" : "on_truncate",
    },
    sandbox: {
      enabled: !input.dangerouslyDisableSandbox,
      dangerouslyDisableSandbox: input.dangerouslyDisableSandbox,
    },
    trace: {
      traceId: context.traceId,
      spanId: context.spanId,
      parentSpanId: context.parentSpanId,
      sessionId: context.sessionId,
      turnId: context.turnId,
      attributes: {
        toolCallId: context.toolCallId,
        toolName: "Bash",
      },
    } as unknown as TraceContext,
  };
}

export const bashToolEntry: ToolEntry = {
  capability: "Execute platform shell commands through the execution adapter",
  metadata: {
    name: "Bash",
    description: BASH_PROVIDER_DESCRIPTION,
    readOnly: false,
    destructive: false,
    concurrentSafe: false,
    timeoutMs: DEFAULT_BASH_TIMEOUT_POLICY.defaultTimeoutMs,
    maxOutputBytes: 10_000_000,
    sideEffectScope: "system",
    riskLevel: "high",
    needsApproval: true,
  },
  formatModelContent: formatBashModelContent,
  formatPersistedModelContent: formatPersistedBashModelContent,
  handler: bashHandler,
  resolveTimeoutBudgetMs: createBashTimeoutBudgetResolver(DEFAULT_BASH_TIMEOUT_POLICY),
  resolvePermissionCapability: resolveBashPermissionCapability,
  resolvePermissionRulePolicy: resolveBashPermissionRulePolicy,
  inputSchema: BashInputJsonSchema,
  outputSchema: BashOutputJsonSchema,
  runtimeInputSchema: BashInputSchema,
  runtimeOutputSchema: BashOutputSchema,
  permission: {
    permission: "bash",
    reason: "Bash can run subprocesses and may affect workspace, git, network, or system state",
    riskLevel: "high",
    sideEffectScope: "system",
    needsApproval: true,
    patternSources: ["command"],
    alwaysAllowPatternSources: ["command"],
    denyPriority: "beforeAsk",
  },
  resultBudget: {
    maxInlineBytes: MAX_INLINE_OUTPUT_BYTES,
    maxModelBytes: 30_000,
    strategy: "artifact",
    preview: {
      maxBytes: 30_000,
      direction: "tail",
    },
    artifact: {
      enabled: true,
      retention: "session",
    },
  },
  timeout: {
    defaultMs: DEFAULT_BASH_TIMEOUT_POLICY.defaultTimeoutMs,
    maxMs: DEFAULT_BASH_TIMEOUT_POLICY.maxTimeoutMs,
    allowCallOverride: true,
    cleanupGraceMs: 6_000,
  },
  cancellation: {
    supported: true,
    cleanup: "bestEffort",
    userVisibleMessage: "Bash was cancelled and the child process was asked to stop",
  },
  trace: {
    required: true,
    propagateToAdapters: true,
    recordInput: "summary",
    recordOutput: "summary",
  },
};

export function createBashToolEntry(
  options: {
    bashTimeoutPolicy?: BashTimeoutPolicy;
    embeddedSearchEnabled?: boolean;
  } = {},
): ToolEntry {
  const timeoutPolicy = options.bashTimeoutPolicy ?? DEFAULT_BASH_TIMEOUT_POLICY;
  return {
    ...bashToolEntry,
    handler: createBashHandler(timeoutPolicy),
    inputSchema: createBashInputJsonSchema(timeoutPolicy),
    resolveTimeoutBudgetMs: createBashTimeoutBudgetResolver(timeoutPolicy),
    metadata: {
      ...bashToolEntry.metadata,
      description: createBashProviderDescription({
        defaultTimeoutMs: timeoutPolicy.defaultTimeoutMs,
        embeddedSearchEnabled: options.embeddedSearchEnabled,
        maxTimeoutMs: timeoutPolicy.maxTimeoutMs,
      }),
      timeoutMs: timeoutPolicy.defaultTimeoutMs,
    },
    timeout: {
      defaultMs: timeoutPolicy.defaultTimeoutMs,
      maxMs: timeoutPolicy.maxTimeoutMs,
      allowCallOverride: true,
      cleanupGraceMs: 6_000,
    },
  };
}

function createBashTimeoutBudgetResolver(
  timeoutPolicy: BashTimeoutPolicy,
): NonNullable<ToolEntry["resolveTimeoutBudgetMs"]> {
  return (input) => {
    const parsed = BashInputSchema.safeParse(input);
    // 旧 watchdog 直接读取 raw timeout，导致 0 被压成 1ms，且字符串数字绕过
    // Bash policy。这里和 handler 共用 timeout || default / max 解析后再加 cleanup grace。
    return resolveBashTimeoutMs(parsed.success ? parsed.data.timeout : undefined, timeoutPolicy);
  };
}

function createBashInputJsonSchema(timeoutPolicy: BashTimeoutPolicy): Record<string, unknown> {
  const schema = BashInputJsonSchema as Record<string, unknown>;
  const properties = schema.properties as Record<string, unknown> | undefined;
  const timeoutProperty = properties?.timeout as Record<string, unknown> | undefined;
  if (!properties || !timeoutProperty) return schema;

  return {
    ...schema,
    properties: {
      ...properties,
      timeout: {
        ...timeoutProperty,
        description: `Optional timeout in milliseconds (max ${timeoutPolicy.maxTimeoutMs})`,
      },
    },
  };
}
