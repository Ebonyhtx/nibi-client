import { localRuntimeNetworkCapture } from "#src/nibi-agent/localRuntimeNetworkCapture.js";
import { resolveNibiAgentSpawnCwd } from "#src/nibi-agent/nibiAgentSpawnCwd.js";
import type {
  NibiAgentRuntimeExitedEvent,
  NibiAgentStorageStartupSnapshot,
} from "#src/nibi-agent/nibiAgent.js";
/* eslint-disable max-lines -- nibiAgentProcessManager 集中维护 agent 子进程启动、复用、超时回收和 runtime identity，拆分会扩大进程生命周期状态同步面 */
import { spawn } from "node:child_process";
import type { ChildProcessWithoutNullStreams } from "node:child_process";
import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { Emitter } from "@nibi/rpc";
import { GEN_UI_OUTPUT_DIRECTORY, GEN_UI_OUTPUT_ROOT_ENV } from "@nibi/shared/node";
import { getAppConfigDir } from "../paths.js";
import {
  parseNibiProcessDiagnostic,
  NIBI_AGENT_LIFECYCLE_LOG_MARKER,
  NIBI_PROCESS_DIAGNOSTIC_NAME_MAX_CHARS,
  NIBI_PROCESS_DIAGNOSTIC_MESSAGE_MAX_CHARS,
  NIBI_PROCESS_DIAGNOSTIC_STACK_MAX_CHARS,
} from "@nibi/shared/process-diagnostic";
import {
  classifyExit,
  parseStderrDiagnostics,
  sanitizeDiagnosticText,
  type CrashCategory,
  type DiagnosticClass,
} from "@nibi/shared/crash-diagnostics";
import {
  NIBI_AGENT_RUNTIME,
  NIBI_AGENT_PROVIDER,
  NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV,
  NIBI_RUNTIME_ENV_KEY,
  resolveWorkspaceKey,
  resolveNibiRuntimeEnv,
  sanitizeNibiRuntimeEnv,
} from "@nibi/shared";
import {
  findNibiAgentRuntimeBinary,
  findNibiAgentRuntimeNodeBundle,
} from "../runtime-tools/providerRuntimeResolver.js";
import { isEffectiveDevelopmentNodeEnv } from "#src/runtime-tools/nodeEnv.js";
import { createServiceLogger } from "#src/logger/serviceLogger.js";
import { NibiProtocolClient } from "./nibiProtocolClient.js";
import { NibiStdioTransport } from "./nibiStdioTransport.js";
import { readNibiStdioTapDevState } from "./nibiStdioTapDevConfig.js";
import type { NibiAgentPresentationSurface } from "./nibiAgentPresentationSurface.js";
import { shouldSpawnInDetachedProcessGroup } from "../process/processTreeTerminator.js";
import {
  trySpawnWindowsRuntimeHost,
  type WindowsRuntimeHost,
} from "../windows-runtime-host/index.js";
import type { RuntimeProcessLifecycleReporter } from "../process/runtimeProcessLifecycle.js";
import { buildAgentWorkspaceIdentityEnv } from "../runtime-tools/agentProxyEnv.js";

export interface NibiAgentCommand {
  /** 本地配套 CLI bundle 的存储专用 Worker 入口；远端/自定义命令不推断能力。 */
  storagePreparationEntry?: string;
  /** 存储准备走原生子进程（Rust 内核：原生 binary 不能进 Worker 线程）；与 entry 互斥。 */
  storagePreparationProcess?: boolean;
  /** 本次部署的 Agent 支持迁移前的启动通知；旧自定义命令保持原协议。 */
  supportsStorageStartup?: boolean;
  command: string;
  args?: string[];
  cwd?: string;
  env?: Record<string, string>;
}

export interface NibiAgentCommandResolverContext {
  presentationSurface?: NibiAgentPresentationSurface;
  workspacePath: string;
  workspaceIdentity?: string;
  workspaceKey: string;
}

export type NibiAgentCommandResolver = (
  context: NibiAgentCommandResolverContext,
) => Promise<NibiAgentCommand | null> | NibiAgentCommand | null;

export interface NibiAgentProcessManagerOptions {
  commandResolver?: NibiAgentCommandResolver;
  presentationSurface?: NibiAgentPresentationSurface;
  requestTimeoutMs?: number;
  processLifecycleReporter?: RuntimeProcessLifecycleReporter;
  /**
   * 进程泳道标识。同一 workspace 的不同泳道各走独立 manager 实例；lane 会写入
   * runtimeIdentity 与 spawn/exit 日志，便于排障区分。
   * 缺省为 chat 主泳道，不追加任何标记。
   */
  lane?: string;
  /**
   * 空闲回收阈值：连接上没有请求在飞持续超过该时长，就主动回收整棵进程树，
   * 下次 getClient 透明重新拉起。只给 mcp-status 这类“按需探测、进程内挂着 MCP 子进程”
   * 的控制面 lane 使用；chat / plugin 缺省不回收。
   */
  idleTimeoutMs?: number;
  /**
   * 仅当默认进程 cwd 等于目标 workspace 且该目录不可用时使用。
   * 业务 workspacePath/workspaceKey 不随 cwd 兜底改变。
   */
  spawnFallbackCwd?: string;
  /**
   * 每次 spawn agent 子进程前解析的额外环境变量（在 process.env 之后、workspace 变量之前合入）。
   * 用于把设置页的代理等配置注入子进程；按 spawn 时读取，天然「下次启动生效」。
   *
   * context 携带本次 spawn 的 workspace 标识三元组（workspacePath/workspaceIdentity/workspaceKey）。
   * Helper lifecycle 不再回收或重启已有 Agent。
   *
   * 值允许 `undefined`：Windows 上 PATH 有大小写变体时，Host 需要显式覆盖继承的 `Path`，
   * Node spawn 会跳过 undefined 值，等价于从子进程环境里删掉该键。
   */
  resolveSpawnEnv?: (context: {
    workspacePath: string;
    workspaceIdentity?: string;
    workspaceKey: string;
  }) => Promise<Record<string, string | undefined>> | Record<string, string | undefined>;
  /**
   * 可选的外部 spawn admission hook。CUA 默认装配不再注入 Helper recovery gate，
   * 避免 Helper lifecycle 阻塞或间接重启 Agent；保留该通用 hook 供其他产品策略使用。
   */
  waitForSpawnAdmission?: (context: {
    workspacePath: string;
    workspaceIdentity?: string;
    workspaceKey: string;
    signal?: AbortSignal;
  }) => Promise<void> | void;
}

interface ManagedNibiAgentProcess {
  client: NibiProtocolClient;
  child: ChildProcessWithoutNullStreams;
  /** Windows Job helper 启动时，CLI 根 PID；helper PID 不是 runtime 身份。 */
  runtimePid?: number;
  windowsRuntime?: WindowsRuntimeHost;
  cleanupPromise?: Promise<void>;
  exitDiagnosticsCompleted: Promise<void>;
  exited: boolean;
  firstCleanupReason?: AgentProcessCleanupReason;
  idleTimer?: ReturnType<typeof setTimeout>;
  readyAt?: number;
  readyReported: boolean;
  runtimeIdentity: NibiAgentRuntimeIdentity;
  runtimeInstanceId: string;
  spawned: boolean;
  startedAt: number;
  terminationIntent?: AgentProcessTerminationIntent;
  workspace: {
    workspacePath: string;
    workspaceIdentity?: string;
  };
}

type AgentProcessCleanupReason =
  | "idle-timeout"
  | "idle-timeout-retry"
  | "manager-dispose"
  | "manager-dispose-retry"
  | "protocol-close"
  | "request-timeout"
  | "workspace-dispose"
  | "workspace-dispose-retry";

interface AgentProcessTerminationIntent {
  kind: "expected" | "watchdog_recycle";
  reason: Exclude<AgentProcessCleanupReason, "protocol-close">;
  requestedAt: number;
}

const E2E_COVERAGE_PRELOAD_SOURCE = `
const { takeCoverage } = require("node:v8");
const { writeFileSync } = require("node:fs");
const { resolve } = require("node:path");
const coverageDirectory = process.env.NODE_V8_COVERAGE;
let coverageFlushStarted = false;
for (const signal of process.platform === "win32"
  ? ["SIGINT", "SIGTERM"]
  : ["SIGINT", "SIGTERM", "SIGHUP"]) {
  const flushCoverage = () => {
    if (coverageFlushStarted) return;
    coverageFlushStarted = true;
    if (coverageDirectory) {
      writeFileSync(
        resolve(coverageDirectory, \`coverage-signal-\${process.pid}.marker\`),
        signal,
      );
    }
    try {
      takeCoverage();
    } catch (error) {
      if (coverageDirectory) {
        writeFileSync(
          resolve(coverageDirectory, \`coverage-signal-error-\${process.pid}.txt\`),
          error instanceof Error ? error.stack || error.message : String(error),
        );
      }
    }
    if (process.listenerCount(signal) !== 1) return;
    setTimeout(() => {
      process.exit(signal === "SIGINT" ? 130 : signal === "SIGTERM" ? 143 : 129);
    }, 1000);
  };
  process.prependListener(signal, flushCoverage);
}
if (coverageDirectory) {
  writeFileSync(resolve(coverageDirectory, \`coverage-ready-\${process.pid}.marker\`), "");
}
`;

export function buildE2EAgentCoverageEnv(
  env: NodeJS.ProcessEnv = process.env,
): Record<string, string> {
  const artifactDir = env.NIBI_E2E_ARTIFACT_DIR?.trim();
  if (env.NIBI_E2E_COVERAGE !== "1" || !artifactDir) {
    return {};
  }
  const directory = resolve(artifactDir, "coverage", "raw", "cli");
  mkdirSync(directory, { recursive: true });
  const preloadPath = resolve(directory, "nibi-e2e-coverage-preload.cjs");
  // CLI bundle 未压缩时解析耗时可能超过 E2E 的早退窗口，普通 shutdown
  // handler 尚未注册就收到 SIGTERM。用 NODE_OPTIONS preload 在解析 bundle 前接管落盘。
  writeFileSync(preloadPath, E2E_COVERAGE_PRELOAD_SOURCE, "utf8");
  const requireOption = `--require=${JSON.stringify(preloadPath)}`;
  return {
    NODE_OPTIONS: [env.NODE_OPTIONS?.trim(), requireOption].filter(Boolean).join(" "),
    NODE_V8_COVERAGE: directory,
  };
}

/**
 * （CLI 重连重订边界）：同一 workspace 的 agent 进程被重建（超时回收/崩溃后
 * 首个 getClient 重新拉起）。v4 订阅（sessions-index/workspace-config/conversation）
 * 都活在 CLI 进程内存里，进程换代即失效——订阅方收到本事件后必须重发 subscribe。
 */
export interface NibiAgentRuntimeRestartedEvent {
  workspaceKey: string;
  runtimeIdentity: NibiAgentRuntimeIdentity;
}

export interface NibiAgentRuntimeLifecycleEvent {
  workspacePath: string;
  workspaceIdentity?: string;
  workspaceKey: string;
  runtimeIdentity: NibiAgentRuntimeIdentity;
  state: "available" | "unavailable";
}

export interface NibiAgentRuntimeIdentity {
  generation: number;
  identity: string;
  processId?: number;
  workspaceKey: string;
  /** 进程泳道标识；chat 主泳道缺省为空。 */
  lane?: string;
}

interface NibiAgentSpawnPreflight {
  command: string;
  args: string[];
  requestedCwd: string;
  cwd: string;
  cwdSource: "command" | "workspace" | "workspace-fallback";
  commandPathKind: "absolute" | "path-search";
  commandExists: boolean | null;
  cwdExists: boolean;
}

const serviceLog = createServiceLogger("nibi-agent");

const log = (...args: unknown[]) => serviceLog.info(undefined, ...args);
const warnLog = (...args: unknown[]) => serviceLog.warn(undefined, ...args);
const errorLog = (...args: unknown[]) => serviceLog.error(undefined, ...args);

const AGENT_STDERR_TAIL_MAX_LINES = 20;
const AGENT_STDERR_LINE_MAX_CHARS = 1_000;

function redactAgentDiagnostic(value: string): string {
  // 只做 token 脱敏，路径由 Desktop Main 按 workspace 语义统一处理；
  // 规则本身收敛到 shared，避免 Host 与 Desktop 各维护一份 token regex。
  return sanitizeDiagnosticText(value, {
    maxLength: Number.POSITIVE_INFINITY,
    redactPaths: false,
  });
}

const debugLog = (...args: unknown[]) => {
  if (!isEffectiveDevelopmentNodeEnv()) {
    return;
  }
  serviceLog.debug(undefined, ...args);
};

function createAgentStderrTail(): {
  append(line: string): void;
  snapshot(): { lineCount: number; tail: string[] };
} {
  const tail: string[] = [];
  let lineCount = 0;

  return {
    append(line) {
      lineCount += 1;
      const redacted = redactAgentDiagnostic(line);
      const bounded =
        redacted.length > AGENT_STDERR_LINE_MAX_CHARS
          ? `${redacted.slice(0, AGENT_STDERR_LINE_MAX_CHARS)}…[truncated]`
          : redacted;
      tail.push(bounded);
      if (tail.length > AGENT_STDERR_TAIL_MAX_LINES) {
        tail.shift();
      }
    },
    snapshot() {
      return { lineCount, tail: [...tail] };
    },
  };
}

function parseArgsJson(raw: string | undefined): string[] | undefined {
  const trimmed = raw?.trim();
  if (!trimmed) {
    return undefined;
  }
  const parsed = JSON.parse(trimmed) as unknown;
  if (!Array.isArray(parsed) || parsed.some((item) => typeof item !== "string")) {
    throw new Error("NIBI_AGENT_SERVER_ARGS_JSON must be a JSON string array");
  }
  return parsed;
}

function findUpward(relativePath: string): string | null {
  let current = process.cwd();
  while (true) {
    const candidate = join(current, relativePath);
    if (existsSync(candidate)) {
      return candidate;
    }
    const parent = dirname(current);
    if (parent === current) {
      return null;
    }
    current = parent;
  }
}

async function buildNibiAgentSpawnPreflight(
  command: NibiAgentCommand,
  workspacePath: string,
  spawnFallbackCwd?: string,
): Promise<NibiAgentSpawnPreflight> {
  const commandPathKind = isAbsolute(command.command) ? "absolute" : "path-search";
  const requestedCwd = command.cwd ?? workspacePath;
  const {
    cwd,
    usedFallback: shouldUseWorkspaceFallback,
    cwdExists,
  } = await resolveNibiAgentSpawnCwd({ requestedCwd, workspacePath, spawnFallbackCwd });
  return {
    command: command.command,
    args: command.args ?? [],
    requestedCwd,
    cwd,
    cwdSource: shouldUseWorkspaceFallback
      ? "workspace-fallback"
      : command.cwd === undefined
        ? "workspace"
        : "command",
    commandPathKind,
    // Node spawn 的 ENOENT 既可能来自 command 缺失，也可能来自 cwd 缺失。
    // 生产日志在 spawn 前同时记录两者可见性，避免把工作区路径丢失误判成自动更新丢 binary。
    commandExists: commandPathKind === "absolute" ? existsSync(command.command) : null,
    cwdExists,
  };
}

function resolveBundledWorkspaceNibiAgentCommand(
  context: NibiAgentCommandResolverContext,
): NibiAgentCommand | null {
  const distEntrypoint = findUpward("apps/nibi-cli/packages/cli/dist/nibi.cjs");
  if (distEntrypoint) {
    const useBytecode =
      process.versions.electron && process.env.NIBI_DESKTOP_AGENT_BYTECODE === "1";
    const entrypoint = useBytecode
      ? join(dirname(distEntrypoint), "nibi.bytecode.cjs")
      : distEntrypoint;
    // 此同步 command resolver 沿用既有 existsSync 契约；显式试验不能静默回退成 JS。
    if (useBytecode && !existsSync(entrypoint)) {
      throw new Error("桌面 Agent 字节码入口缺失，请运行 pnpm build:desktop-agent:bytecode");
    }
    return {
      command: process.execPath,
      args: [entrypoint, "app-server", "--stdio"],
      // Worker 与 Electron Node 子进程的 V8 snapshot 可不同；临时存储准备继续用 JS。
      storagePreparationEntry: distEntrypoint,
      cwd: context.workspacePath,
      // 桌面端 host 运行在 Electron utility process 中，process.execPath 指向 Electron Helper。
      // 这里显式启用 Node 运行模式，避免内置 nibi-agent 被当成 Electron/Chromium 子进程启动并卡在 GPU 初始化。
      env: { ELECTRON_RUN_AS_NODE: "1" },
    };
  }

  const sourceEntrypoint = findUpward("apps/nibi-cli/packages/cli/src/main.ts");
  const tsxEntrypoint = findUpward("node_modules/.bin/tsx");
  if (!sourceEntrypoint || !tsxEntrypoint) {
    return null;
  }
  return {
    command: tsxEntrypoint,
    args: [sourceEntrypoint, "app-server", "--stdio"],
    cwd: context.workspacePath,
  };
}

function resolveDeployedNibiAgentBinaryCommand(
  context: NibiAgentCommandResolverContext,
): NibiAgentCommand | null {
  // 旧 resolver 只识别 NIBI_AGENT_SERVER_COMMAND env 和 monorepo 源码树。
  // SSH 远端把 nibi-server.cjs 单文件部署到 ~/.nibi/server/，宿主进程的 cwd 不在仓库内、
  // env 也不会被 ssh exec 继承，即使 nibi-agent 已经部署到 ~/.nibi/server/agents/nibi/，
  // resolver 也找不到，第一次 getClient 就抛 "Nibi agent server command is not configured"。
  // 这里复用 findNibiAgentRuntimeBinary 的候选链（含 GLM_BINARY_PATH env、
  // packagedResourcesPath、~/.nibi/server/agents/nibi、bundled-agents 等），
  // 把远端已部署的原生 binary 当成最终兜底；桌面本地 agent 已不再进入这条链路。
  const binaryPath = findNibiAgentRuntimeBinary();
  if (!binaryPath) {
    return null;
  }
  return {
    command: binaryPath,
    args: NIBI_AGENT_RUNTIME.spawnArgs,
    cwd: context.workspacePath,
  };
}

/**
 * Rust app-server 的位次：显式 env（开发/测试/自定义部署）→ 打包 `resources/rust-kernel` →
 * 仓库 `kernel/target`（debug 优先，其次 release）。
 *
 * 桌面本地 agent 只接受 Rust：这里找不到 binary 时由 `resolveDefaultNibiAgentCommand` fail-closed，
 * 不再回落到 Node 链路。远端 Source Server / server-cli 的 `nibi.cjs` 链路不经过本函数。
 *
 * 文件名与 Cargo 的 `[[bin]]`、打包位次一致：`nibi-rs[.exe]`。
 */
function findRustAgentBinary(): string | null {
  const explicit = process.env.NIBI_RUST_AGENT_SERVER_COMMAND?.trim();
  if (explicit) {
    return explicit;
  }
  const executable = process.platform === "win32" ? "nibi-rs.exe" : "nibi-rs";
  const resourcesPath = (process as NodeJS.Process & { resourcesPath?: string }).resourcesPath;
  if (resourcesPath) {
    const packaged = join(resourcesPath, "rust-kernel", executable);
    if (existsSync(packaged)) {
      return packaged;
    }
  }
  for (const profile of ["debug", "release"]) {
    const found = findUpward(join("kernel", "target", profile, executable));
    if (found) {
      return found;
    }
  }
  return null;
}

/**
 * 随包内置技能包（`bundled-skills/skills`）：Node 内核由 bootstrap 自己找；Rust app-server 没有这条
 * 入口，Host 把同一个目录经 `NIBI_BUNDLED_SKILLS_DIR` 交给内核（`/workflow` 依赖里面的
 * `dynamic-workflows` skill）。打包后取 resources 下的同一份资产；开发态沿仓库向上找。
 */
function findBundledSkillsDir(): string | null {
  const resourcesPath = (process as NodeJS.Process & { resourcesPath?: string }).resourcesPath;
  if (resourcesPath) {
    const packaged = join(resourcesPath, NIBI_AGENT_RUNTIME.bundledResourceDir, "packages", "bundled-skills", "skills");
    if (existsSync(packaged)) {
      return packaged;
    }
  }
  return findUpward(join("apps", "nibi-cli", "packages", "bundled-skills", "skills"));
}

/**
 * Rust 内核的 DWF 侧车（路线 C）：桌面与开发都用 Electron 自带 Node 跑同一个 `nibi.cjs` 的隐藏
 * 子命令（分发拍板 B：不额外打包 Node 二进制）。找不到 Electron runtime 或 bundle 时整个 env
 * 缺席，Rust 的三条 DWF 命令保持 `fault.command.capabilityUnsupported`。
 */
function resolveRustDwfSidecarCommand(): Record<string, unknown> | null {
  if (!process.versions.electron) {
    return null;
  }
  const bundlePath = findNibiAgentRuntimeNodeBundle();
  if (!bundlePath) {
    return null;
  }
  return {
    command: process.execPath,
    args: [bundlePath, "__nibi-dwf-engine"],
    env: { ELECTRON_RUN_AS_NODE: "1" },
  };
}

function resolveRustNibiAgentCommand(
  context: NibiAgentCommandResolverContext,
): NibiAgentCommand | null {
  const binary = findRustAgentBinary();
  if (!binary) {
    return null;
  }
  const sidecar = resolveRustDwfSidecarCommand();
  const bundledSkills = findBundledSkillsDir();
  const env: Record<string, string> = {
    ...(sidecar === null ? {} : { NIBI_DWF_ENGINE_CMD: JSON.stringify(sidecar) }),
    ...(bundledSkills === null ? {} : { NIBI_BUNDLED_SKILLS_DIR: bundledSkills }),
  };
  return {
    command: binary,
    args: ["app-server", "--stdio"],
    cwd: context.workspacePath,
    // Rust app-server 已有 `--prepare-storage`（NDJSON 握手 + startup/storageState 帧，双内核
    // 对拍 21 字段）；原生 binary 进不了 Worker 线程，存储准备走子进程分支。
    supportsStorageStartup: true,
    storagePreparationProcess: true,
    ...(Object.keys(env).length === 0 ? {} : { env }),
  };
}

function buildMissingRustAgentBinaryError(): Error {
  const executable = process.platform === "win32" ? "nibi-rs.exe" : "nibi-rs";
  return new Error(
    [
      "NIBI desktop agent requires the Rust kernel, but no nibi-rs binary was found.",
      `Checked NIBI_RUST_AGENT_SERVER_COMMAND (when set), <resources>/rust-kernel/${executable},`,
      `and kernel/target/{debug,release}/${executable} (walking up from ${process.cwd()}).`,
      "Build it with `cargo build --locked -p nibi-kernel-cli --bin nibi-rs` (add --release for a release build),",
      "or stage it under resources/rust-kernel.",
      "The desktop local agent has no Node fallback; NIBI_AGENT_SERVER_COMMAND remains available only",
      "as an explicit override for custom deployments.",
    ].join(" "),
  );
}

export function resolveDefaultNibiAgentCommand(
  context: NibiAgentCommandResolverContext,
): NibiAgentCommand | null {
  // 显式 env 覆盖优先：这是调用方主动配置的命令（远端/自定义部署），不是静默回退。
  const command = process.env.NIBI_AGENT_SERVER_COMMAND?.trim();
  if (command) {
    return applyPresentationSurfaceToCommand(
      {
        command,
        args: parseArgsJson(process.env.NIBI_AGENT_SERVER_ARGS_JSON) ?? ["app-server", "--stdio"],
        cwd: process.env.NIBI_AGENT_SERVER_CWD?.trim() || context.workspacePath,
      },
      context.presentationSurface,
    );
  }

  // 桌面本地 agent 的唯一内核是 Rust；显式 NIBI_RUST_AGENT_SERVER_COMMAND 也在这一支里。
  const rust = resolveRustNibiAgentCommand(context);
  if (rust) {
    return applyPresentationSurfaceToCommand(rust, context.presentationSurface);
  }

  // 桌面 Host 跑在 Electron utility process 里。缺 Rust binary 时直接抛错，绝不回落到 Node 链路：
  // 否则“没构建过内核”的开发机/精简包会静默退回 Node，掩盖打包和发布缺件。
  if (process.versions.electron) {
    throw buildMissingRustAgentBinaryError();
  }

  // 非 Electron 的远端 Source Server / server-cli 继续走自己的 nibi.cjs / 已部署 binary 链路，
  // 不属于桌面本地 agent 的退役范围。顺序：monorepo dev 源码/dist → 已部署 native binary（SSH 兜底）。
  const bundled = resolveBundledWorkspaceNibiAgentCommand(context);
  return applyPresentationSurfaceToCommand(
    bundled
      ? { ...bundled, supportsStorageStartup: true }
      : resolveDeployedNibiAgentBinaryCommand(context),
    context.presentationSurface,
  );
}

function applyPresentationSurfaceToCommand(
  command: NibiAgentCommand | null,
  presentationSurface: NibiAgentCommandResolverContext["presentationSurface"],
): NibiAgentCommand | null {
  if (!command || presentationSurface !== "desktop") {
    return command;
  }

  const commandArgs = command.args ?? [];
  const args: string[] = [];
  for (let index = 0; index < commandArgs.length; index += 1) {
    const arg = commandArgs[index]!;
    if (arg === "--surface") {
      const nextArg = commandArgs[index + 1];
      // Bug 原因：旧逻辑无条件消费下一个 token，孤立的 --surface 会把后续
      // --stdio 等 option 一并吞掉，导致自定义 Agent 命令失去协议启动参数。
      // 只有明确的非 option value 才属于 --surface；其他 option 继续走原参数链路。
      if (nextArg !== undefined && !nextArg.startsWith("-")) {
        index += 1;
      }
      continue;
    }
    if (arg.startsWith("--surface=")) {
      continue;
    }
    args.push(arg);
  }

  return {
    ...command,
    args: [...args, "--surface", "desktop"],
  };
}

export function wrapNibiAgentCommandWithStdioTapDevProxy(
  command: NibiAgentCommand,
  workspaceKey: string,
): NibiAgentCommand {
  const tapState = readNibiStdioTapDevState();
  if (!tapState.enabled) {
    return command;
  }

  const tapScript = findUpward("scripts/dev/nibi-stdio-tap.mjs");
  if (!tapScript) {
    debugLog("NIBI stdio tap proxy enabled but script not found");
    return command;
  }

  // 开发态 raw stdio 帧数据量和消息流同级，不能打进普通 info 日志。
  // 这里只在显式开关打开时用旁路 proxy 写盘，生产构建和默认开发路径都不受影响。
  return {
    supportsStorageStartup: command.supportsStorageStartup,
    // dev 旁路代理透传 stdio：存储准备的子进程分支同样经它转发（参数原样下传）。
    storagePreparationProcess: command.storagePreparationProcess,
    command: process.execPath,
    args: [
      tapScript,
      "--workspace-key",
      workspaceKey,
      "--log-dir",
      tapState.logDir,
      "--",
      command.command,
      ...(command.args ?? []),
    ],
    cwd: command.cwd,
    env: {
      ...command.env,
      ELECTRON_RUN_AS_NODE: "1",
    },
  };
}

export class NibiAgentProcessManager {
  private readonly processesByWorkspaceKey = new Map<string, ManagedNibiAgentProcess>();
  private readonly ownedProcesses = new Set<ManagedNibiAgentProcess>();
  private readonly startingByWorkspaceKey = new Map<string, Promise<NibiProtocolClient>>();
  private readonly restartGenerationByWorkspaceKey = new Map<string, number>();
  private readonly runtimeGenerationByWorkspaceKey = new Map<string, number>();
  private readonly availableRuntimeIdentityByWorkspaceKey = new Map<string, string>();
  private readonly startAdmissionAbortControllersByWorkspaceKey = new Map<
    string,
    Set<AbortController>
  >();
  private readonly storageStartupEmitter = new Emitter<{
    workspaceKey: string;
    snapshot: NibiAgentStorageStartupSnapshot;
  }>();
  readonly onStorageStartupChanged = this.storageStartupEmitter.event;

  getStorageStartupState(params: {
    workspacePath: string;
    workspaceIdentity?: string;
  }): NibiAgentStorageStartupSnapshot | null {
    const managed = this.processesByWorkspaceKey.get(resolveWorkspaceKey(params));
    return managed
      ? {
          generation: managed.runtimeIdentity.generation,
          state: managed.client.storageStartup.snapshot ?? null,
        }
      : null;
  }

  private readonly commandResolver: NibiAgentCommandResolver;
  private readonly presentationSurface: NibiAgentProcessManagerOptions["presentationSurface"];
  private readonly requestTimeoutMs: number | undefined;
  private readonly processLifecycleReporter: RuntimeProcessLifecycleReporter | undefined;
  private readonly resolveSpawnEnv: NibiAgentProcessManagerOptions["resolveSpawnEnv"];
  private readonly waitForSpawnAdmission: NibiAgentProcessManagerOptions["waitForSpawnAdmission"];
  private readonly spawnFallbackCwd: string | undefined;
  private readonly lane: string | undefined;
  private readonly idleTimeoutMs: number | undefined;
  private readonly runtimeRestartedEmitter = new Emitter<NibiAgentRuntimeRestartedEvent>();
  private readonly runtimeLifecycleEmitter = new Emitter<NibiAgentRuntimeLifecycleEvent>();
  private readonly runtimeExitedEmitter = new Emitter<NibiAgentRuntimeExitedEvent>();
  private disposeAllInFlight: Promise<void> | undefined;
  private disposed = false;

  /** 进程换代通知（generation>1 时触发）；v4 订阅方据此重订，见 NibiAgentRuntimeRestartedEvent。 */
  readonly onRuntimeRestarted = this.runtimeRestartedEmitter.event;
  /** 进程真实 spawn 后 available，当前 protocol client 关闭后 unavailable。 */
  readonly onRuntimeLifecycle = this.runtimeLifecycleEmitter.event;
  /** 主泳道 runtime 意外退出；只在 terminationKind=unexpected 时发布。 */
  readonly onRuntimeExited = this.runtimeExitedEmitter.event;

  constructor(options?: NibiAgentProcessManagerOptions) {
    this.commandResolver = options?.commandResolver ?? resolveDefaultNibiAgentCommand;
    this.presentationSurface = options?.presentationSurface;
    this.requestTimeoutMs = options?.requestTimeoutMs;
    this.processLifecycleReporter = options?.processLifecycleReporter;
    this.resolveSpawnEnv = options?.resolveSpawnEnv;
    this.waitForSpawnAdmission = options?.waitForSpawnAdmission;
    this.spawnFallbackCwd = options?.spawnFallbackCwd;
    this.lane = options?.lane?.trim() || undefined;
    this.idleTimeoutMs =
      options?.idleTimeoutMs && options.idleTimeoutMs > 0 ? options.idleTimeoutMs : undefined;
  }

  private reportProcessLifecycle(
    callback: (reporter: RuntimeProcessLifecycleReporter) => void,
  ): void {
    const reporter = this.processLifecycleReporter;
    if (!reporter) {
      return;
    }

    try {
      callback(reporter);
    } catch (error) {
      // 进程生命周期上报是旁路观测，临时失败不得阻断 agent 启动或回收。
      warnLog("NIBI agent process lifecycle reporter failed", error);
    }
  }

  private clearIdleTimer(managed: ManagedNibiAgentProcess): void {
    if (managed.idleTimer) {
      clearTimeout(managed.idleTimer);
      delete managed.idleTimer;
    }
  }

  /**
   * 空闲回收：每次在飞请求归零就重置计时；到点时若仍无请求在飞且该进程仍是当前活跃实例，
   * 主动回收整棵进程树（含挂在其下的 MCP 子进程）。归因为 expected/idle-timeout，
   * 不会被监控当作崩溃。到点时有新请求在飞则什么都不做，等下一次归零重新计时。
   */
  private scheduleIdleReclaim(workspaceKey: string, managed: ManagedNibiAgentProcess): void {
    if (!this.idleTimeoutMs || this.disposed || managed.exited) {
      return;
    }
    this.clearIdleTimer(managed);
    const timer = setTimeout(() => {
      delete managed.idleTimer;
      if (this.disposed || managed.exited) {
        return;
      }
      if (this.processesByWorkspaceKey.get(workspaceKey) !== managed) {
        return;
      }
      // 自定义 Agent 的旧启动请求可能先结清，再继续数据库准备；无在飞 RPC 不代表迁移空闲。
      if (
        managed.client.pendingOperationRequestCount > 0 ||
        managed.client.storageStartup.isWaiting
      ) {
        return;
      }
      log("NIBI agent process idle timeout; reclaiming", {
        workspaceKey,
        pid: (managed.runtimePid ?? managed.child.pid),
        runtimeIdentity: managed.runtimeIdentity.identity,
        idleTimeoutMs: this.idleTimeoutMs,
      });
      this.processesByWorkspaceKey.delete(workspaceKey);
      this.reportRuntimeUnavailable(managed);
      void this.cleanupManagedProcessWithRetry(
        managed,
        "idle-timeout",
        "idle-timeout-retry",
        "idle timeout",
      ).catch(() => undefined);
    }, this.idleTimeoutMs);
    // 空闲计时器不能把 host 进程钉在事件循环里。
    timer.unref?.();
    managed.idleTimer = timer;
  }

  private recordTerminationIntent(
    managed: ManagedNibiAgentProcess,
    reason: AgentProcessCleanupReason,
  ): void {
    if (managed.firstCleanupReason) {
      return;
    }
    managed.firstCleanupReason = reason;
    if (reason === "protocol-close") {
      return;
    }
    // protocol close 可能是 Agent 崩溃的结果，只有 Host 主动发起的回收
    // 才能建立退出意图。首次 cleanup 原因是根因事实，后续 app quit 等幂等回收不能
    // 把已经发生的异常 protocol close 改写成 expected。
    managed.terminationIntent = {
      kind: reason === "request-timeout" ? "watchdog_recycle" : "expected",
      reason,
      requestedAt: Date.now(),
    };
  }

  private reportRuntimeUnavailable(managed: ManagedNibiAgentProcess): void {
    const workspaceKey = managed.runtimeIdentity.workspaceKey;
    if (
      this.availableRuntimeIdentityByWorkspaceKey.get(workspaceKey) !==
      managed.runtimeIdentity.identity
    ) {
      return;
    }
    this.availableRuntimeIdentityByWorkspaceKey.delete(workspaceKey);
    this.runtimeLifecycleEmitter.fire({
      workspacePath: managed.workspace.workspacePath,
      ...(managed.workspace.workspaceIdentity
        ? { workspaceIdentity: managed.workspace.workspaceIdentity }
        : {}),
      workspaceKey,
      runtimeIdentity: managed.runtimeIdentity,
      state: "unavailable",
    });
  }

  /**
   * 意外退出事件只带分类与脱敏后的主诊断摘要；原始 stderr 留在 Host 日志，
   * renderer 只负责展示原因，不反向推断会话状态。
   */
  private reportRuntimeExited(
    managed: ManagedNibiAgentProcess,
    exit: {
      code: number | null;
      signal: NodeJS.Signals | null;
      endedAt: number;
      category: CrashCategory;
      diagnosticClass?: DiagnosticClass;
      errorCode?: string;
      diagnosticSummary?: string;
    },
  ): void {
    this.runtimeExitedEmitter.fire({
      workspacePath: managed.workspace.workspacePath,
      ...(managed.workspace.workspaceIdentity
        ? { workspaceIdentity: managed.workspace.workspaceIdentity }
        : {}),
      workspaceKey: managed.runtimeIdentity.workspaceKey,
      runtimeIdentity: managed.runtimeIdentity,
      exitCode: exit.code,
      signal: exit.signal,
      category: exit.category,
      ...(exit.diagnosticClass ? { diagnosticClass: exit.diagnosticClass } : {}),
      ...(exit.errorCode ? { errorCode: exit.errorCode } : {}),
      ...(exit.diagnosticSummary ? { diagnosticSummary: exit.diagnosticSummary } : {}),
      exitedAt: exit.endedAt,
    });
  }

  private reportRuntimeReady(managed: ManagedNibiAgentProcess): void {
    if (
      !managed.spawned ||
      managed.exited ||
      managed.readyReported ||
      managed.readyAt == null ||
      typeof (managed.runtimePid ?? managed.child.pid) !== "number"
    ) {
      return;
    }
    managed.readyReported = true;
    this.reportProcessLifecycle((reporter) =>
      reporter.onReady?.({
        pid: (managed.runtimePid ?? managed.child.pid)!,
        provider: NIBI_AGENT_PROVIDER,
        ...(this.lane ? { lane: this.lane } : {}),
        workspacePath: managed.workspace.workspacePath,
        readyAt: managed.readyAt!,
        startupDurationMs: Math.max(0, managed.readyAt! - managed.startedAt),
        runtimeGeneration: managed.runtimeIdentity.generation,
        runtimeInstanceId: managed.runtimeInstanceId,
      }),
    );
  }

  private cleanupManagedProcess(
    managed: ManagedNibiAgentProcess,
    reason: AgentProcessCleanupReason,
    options: { reportError?: boolean } = {},
  ): Promise<void> {
    this.recordTerminationIntent(managed, reason);
    this.clearIdleTimer(managed);
    if (managed.cleanupPromise) {
      return managed.cleanupPromise;
    }

    // protocol close 只会使 client 不再可复用，不代表它对应的
    // OS 进程已退出。将回收 Promise 绑在 managed process 上，timeout、restart 和
    // app quit 可以共用同一次幂等回收，Host 也不会丢失已退休进程的所有权。
    let cleanupCompleted = false;
    const cleanupPromise = managed.client
      .disposeAndWait()
      .then(async () => {
        // 进程树回收可能先于异步 exit 监听器返回；必须等 stderr/退出事件完成，
        // 否则 Host 会提前释放所有权，关闭调用方看不到最后一条诊断。
        await managed.exitDiagnosticsCompleted;
        cleanupCompleted = true;
        log("NIBI agent process cleanup completed", {
          workspaceKey: managed.runtimeIdentity.workspaceKey,
          pid: (managed.runtimePid ?? managed.child.pid),
          runtimeIdentity: managed.runtimeIdentity.identity,
          reason,
        });
      })
      .finally(() => {
        if (managed.cleanupPromise === cleanupPromise) {
          delete managed.cleanupPromise;
        }
        if (cleanupCompleted) {
          this.ownedProcesses.delete(managed);
        }
      });
    managed.cleanupPromise = cleanupPromise;
    // Bug 原因：dispose 与重试编排竞态时，rejection 可能先于调用方 await 挂靠被判为
    // unhandledRejection（vitest 计为运行级失败，生产等价于未处理拒绝）。catch 必须在
    // 创建点无条件挂靠：reportError:false（重试路径）时静默吞掉，统一上报由
    // cleanupManagedProcessWithRetry 的 await/catch 完成，告警语义不变。
    void cleanupPromise.catch((error) => {
      if (options.reportError === false) {
        return;
      }
      errorLog("NIBI agent process cleanup failed", {
        workspaceKey: managed.runtimeIdentity.workspaceKey,
        pid: (managed.runtimePid ?? managed.child.pid),
        runtimeIdentity: managed.runtimeIdentity.identity,
        reason,
        error,
      });
    });
    return cleanupPromise;
  }

  private async cleanupManagedProcessForShutdown(managed: ManagedNibiAgentProcess): Promise<void> {
    await this.cleanupManagedProcessWithRetry(
      managed,
      "manager-dispose",
      "manager-dispose-retry",
      "manager dispose",
    );
  }

  private async cleanupManagedProcessWithRetry(
    managed: ManagedNibiAgentProcess,
    reason: AgentProcessCleanupReason,
    retryReason: AgentProcessCleanupReason,
    retryScope: string,
  ): Promise<void> {
    try {
      // 首次 cleanup 的进程树/exit 观察可能只是中间态；在 retry 成功时，
      // 首次 rejection 不应提前升级为生产 error 告警。最终失败仍由本方法统一上报一次。
      await this.cleanupManagedProcess(managed, reason, { reportError: false });
    } catch (firstError) {
      // Windows 进程表查询/exit 事件可能短暂落后，首次 cleanup 会误报 root
      // 残留。restart/app quit 都不能把这种中间态暴露给调用方，需重试一次并复用
      // transport 内部快照；真实残留会在第二次 cleanup 继续抛出。
      const cleanupError = firstError as NodeJS.ErrnoException;
      warnLog(`NIBI agent process cleanup retrying during ${retryScope}`, {
        workspaceKey: managed.runtimeIdentity.workspaceKey,
        pid: (managed.runtimePid ?? managed.child.pid),
        runtimeIdentity: managed.runtimeIdentity.identity,
        cleanupStage: reason,
        errorName: firstError instanceof Error ? firstError.name || "Error" : "UnknownError",
        ...(typeof cleanupError.code === "string" ? { errorCode: cleanupError.code } : {}),
        error: firstError,
      });
      try {
        await this.cleanupManagedProcess(managed, retryReason, { reportError: false });
      } catch (finalError) {
        errorLog("NIBI agent process cleanup failed", {
          workspaceKey: managed.runtimeIdentity.workspaceKey,
          pid: (managed.runtimePid ?? managed.child.pid),
          runtimeIdentity: managed.runtimeIdentity.identity,
          reason: retryReason,
          retryScope,
          error: finalError,
        });
        throw finalError;
      }
    }
  }

  async getClient(params: {
    workspacePath: string;
    workspaceIdentity?: string;
  }): Promise<NibiProtocolClient> {
    if (this.disposed) {
      throw new Error("NIBI agent process manager is disposed.");
    }
    const workspaceKey = resolveWorkspaceKey(params);
    const existing = this.processesByWorkspaceKey.get(workspaceKey);
    if (existing && !existing.child.killed) {
      return existing.client;
    }

    const starting = this.startingByWorkspaceKey.get(workspaceKey);
    if (starting) {
      const waitStartedAt = Date.now();
      log("NIBI agent process start already in progress", {
        workspaceKey,
      });
      const client = await starting;
      log("NIBI agent process start wait completed", {
        workspaceKey,
        durationMs: Date.now() - waitStartedAt,
      });
      return client;
    }

    // agent 启动前置后，host warmup 和 UI 首次 readWorkspacePresentation/sendPrompt
    // 可能同时进入 getClient。这里按 workspaceKey 收敛启动中的 promise，避免同一工作区重复 spawn。
    const startGeneration = this.restartGenerationByWorkspaceKey.get(workspaceKey) ?? 0;
    const admissionAbortController = new AbortController();
    let controllers = this.startAdmissionAbortControllersByWorkspaceKey.get(workspaceKey);
    if (!controllers) {
      controllers = new Set<AbortController>();
      this.startAdmissionAbortControllersByWorkspaceKey.set(workspaceKey, controllers);
    }
    controllers.add(admissionAbortController);
    const startPromise = this.startClient(
      params,
      workspaceKey,
      startGeneration,
      admissionAbortController.signal,
    );
    this.startingByWorkspaceKey.set(workspaceKey, startPromise);
    try {
      return await startPromise;
    } finally {
      controllers.delete(admissionAbortController);
      if (controllers.size === 0) {
        this.startAdmissionAbortControllersByWorkspaceKey.delete(workspaceKey);
      }
      if (this.startingByWorkspaceKey.get(workspaceKey) === startPromise) {
        this.startingByWorkspaceKey.delete(workspaceKey);
      }
    }
  }

  /**
   * 只读取已经登记的 runtime client；被动 observer 使用本入口避免 getClient 的隐式 spawn。
   */
  getExistingClient(params: {
    workspacePath: string;
    workspaceIdentity?: string;
  }): NibiProtocolClient | undefined {
    const managed = this.processesByWorkspaceKey.get(resolveWorkspaceKey(params));
    return managed && !managed.child.killed ? managed.client : undefined;
  }

  /** 资源管理器：当前仍存活的受管 runtime（pid + workspace + client） */
  listManagedProcesses(): Array<{
    pid: number;
    workspacePath: string;
    workspaceIdentity?: string;
    lane?: string;
    client: NibiProtocolClient;
  }> {
    const result: Array<{
      pid: number;
      workspacePath: string;
      workspaceIdentity?: string;
      lane?: string;
      client: NibiProtocolClient;
    }> = [];
    for (const managed of this.processesByWorkspaceKey.values()) {
      if (managed.exited || managed.child.killed || typeof (managed.runtimePid ?? managed.child.pid) !== "number") continue;
      result.push({
        pid: (managed.runtimePid ?? managed.child.pid)!,
        workspacePath: managed.workspace.workspacePath,
        ...(managed.workspace.workspaceIdentity
          ? { workspaceIdentity: managed.workspace.workspaceIdentity }
          : {}),
        ...(this.lane ? { lane: this.lane } : {}),
        client: managed.client,
      });
    }
    return result;
  }

  /** Agent service 首次通过 provider/model 门禁后调用；同一 runtime 只上报一次。 */
  markReady(
    params: { workspacePath: string; workspaceIdentity?: string },
    client: NibiProtocolClient,
  ): void {
    const managed = this.processesByWorkspaceKey.get(resolveWorkspaceKey(params));
    if (!managed || managed.client !== client || managed.readyAt != null || managed.exited) {
      return;
    }
    managed.readyAt = Date.now();
    // getClient 可能早于 ChildProcess 的异步 spawn 事件返回，也可能在 await 期间
    // 被新 runtime 替换。只给返回该 entry 的进程标 ready，并由 spawn 回调保证 start → ready 顺序。
    this.reportRuntimeReady(managed);
  }

  private async startClient(
    params: {
      workspacePath: string;
      workspaceIdentity?: string;
    },
    workspaceKey: string,
    startGeneration: number,
    admissionSignal: AbortSignal,
  ): Promise<NibiProtocolClient> {
    const startStartedAt = Date.now();
    const resolveCommandStartedAt = Date.now();
    const command = await this.commandResolver({
      ...params,
      ...(this.presentationSurface ? { presentationSurface: this.presentationSurface } : {}),
      workspaceKey,
    });
    const resolveCommandDurationMs = Date.now() - resolveCommandStartedAt;
    if (!command) {
      throw new Error(
        "NIBI agent server command is not configured. Set NIBI_AGENT_SERVER_COMMAND before integration.",
      );
    }
    if (admissionSignal.aborted) {
      throw admissionSignal.reason ?? new Error("NIBI agent process start was cancelled.");
    }
    const effectiveCommand = wrapNibiAgentCommandWithStdioTapDevProxy(command, workspaceKey);
    log("NIBI agent command resolved", {
      workspaceKey,
      command: command.command,
      effectiveCommand: effectiveCommand.command,
      resolveCommandDurationMs,
    });

    // Helper recovery 可能在 command resolve 期间开始；先等待一次，确保 env 解析使用
    // recovery 后的 broker 凭据，而不是把旧状态带到 spawn 边界。
    await this.waitForSpawnAdmission?.({ ...params, workspaceKey, signal: admissionSignal });

    // 设置页代理等运行时 env 在 process.env 之后合入（覆盖继承的同名 shell 变量），
    // 但仍让 command.env（部署特定）保持最高优先级。
    const spawnEnv = (await this.resolveSpawnEnv?.({ ...params, workspaceKey })) ?? {};
    if (this.disposed) {
      // app 正在关闭时，启动中的 warmup 可能刚完成 command/env resolve。
      // 这时继续 spawn 会绕过 disposeAllAndWait 的快照，重新制造一个无人托管的 agent 进程。
      throw new Error("NIBI agent process manager is disposed.");
    }
    if ((this.restartGenerationByWorkspaceKey.get(workspaceKey) ?? 0) !== startGeneration) {
      // 切模型会重启单个 workspace。旧启动请求如果在重启后才恢复，
      // 不能继续 spawn 并写回进程池，否则新配置会被旧 agent 覆盖。
      throw new Error("NIBI agent process start was cancelled.");
    }
    // cwd 探测也让出事件循环，必须放在最终 admission 与销毁/代际检查之前。
    const spawnPreflight = await buildNibiAgentSpawnPreflight(
      effectiveCommand,
      params.workspacePath,
      this.spawnFallbackCwd,
    );
    admissionSignal.throwIfAborted();
    // env resolve 本身是异步的，恢复屏障可能在这段时间重新关闭；必须在 spawn 前
    // 再等待并复查代际，不能只依赖第一次 admission。
    await this.waitForSpawnAdmission?.({ ...params, workspaceKey, signal: admissionSignal });
    if (this.disposed) {
      throw new Error("NIBI agent process manager is disposed.");
    }
    if ((this.restartGenerationByWorkspaceKey.get(workspaceKey) ?? 0) !== startGeneration) {
      throw new Error("NIBI agent process start was cancelled.");
    }
    // app 以本地开发方式启动时，让 agent 子进程也带上 NIBI_RUNTIME_ENV=development；
    // 不再传 NODE_ENV，避免用户 shell/runtime 变量影响 Nibi 运行模式或泄漏到 Bash 工具。
    const runtimeEnv = resolveNibiRuntimeEnv(process.env);
    log("NIBI agent spawn preflight", {
      workspaceKey,
      spawnPreflight,
    });
    const spawnRequestedAt = Date.now();
    const childEnv = {
      ...sanitizeNibiRuntimeEnv(process.env),
      [NIBI_RUNTIME_ENV_KEY]: runtimeEnv,
      ...spawnEnv,
      ...effectiveCommand.env,
      // 预装工具入口由执行端 Host 决定，不能继承 shell 或部署命令中的桌面提示到远端：
      // 只采用 Host spawnEnv 里的哨兵值（未注入时显式清成 undefined）；注入时 PATH 也
      // 钉回 Host 组装好的顺序（<bin> 最前），部署命令 env 改不了它的位置。
      [NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV]:
        spawnEnv[NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV],
      ...(spawnEnv[NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV] ? { PATH: spawnEnv.PATH } : {}),
      // 生成文件根目录由执行端 Host 唯一决定，保证 Agent 写入与 Host 读取授权一致。
      [GEN_UI_OUTPUT_ROOT_ENV]: join(getAppConfigDir(), GEN_UI_OUTPUT_DIRECTORY),
      // 身份/隔离语义使用 workspaceIdentity；cwd 继续使用 workspacePath。
      ...buildAgentWorkspaceIdentityEnv(params.workspaceIdentity),
      ...buildE2EAgentCoverageEnv(),
    };
    // Windows 优先用原生 Job helper：CLI 以 suspended 创建并直接归组，Host 崩溃时
    // KILL_ON_JOB_CLOSE 结束整棵树。helper 缺失或启动失败时显式记录并退回 taskkill。
    const windowsRuntime =
      (await trySpawnWindowsRuntimeHost({
        command: effectiveCommand.command,
        args: spawnPreflight.args,
        cwd: spawnPreflight.cwd,
        env: childEnv,
        signal: admissionSignal,
        log: {
          info: (message, detail) => log(message, detail),
          warn: (message, detail) => warnLog(message, detail),
        },
      })) ?? undefined;
    const child =
      windowsRuntime?.child ??
      spawn(effectiveCommand.command, spawnPreflight.args, {
        cwd: spawnPreflight.cwd,
        // agent 可能再派生实际 runtime/MCP 子进程。POSIX 下让 wrapper 进入独立进程组，
        // 关闭时才能按进程树整体回收；Windows 无 helper 时保持非 detached，交给 taskkill /T。
        detached: shouldSpawnInDetachedProcessGroup(),
        env: childEnv,
        stdio: ["pipe", "pipe", "pipe"],
      });
    let runtimePid = windowsRuntime ? undefined : child.pid;
    log("NIBI agent process launch path", {
      workspaceKey,
      path: windowsRuntime ? "windows-job-helper" : "process-tree-terminator",
      runtimeHostPid: windowsRuntime?.child.pid,
    });
    const startedAt = Date.now();
    const stderrTail = createAgentStderrTail();
    const transport = new NibiStdioTransport(child, {
      windowsRuntime,
      onStderrLine: (line) => {
        // runtime host 的退出诊断行（main.cpp ExitDiagnostic）：helper 与 CLI 共用 stderr，不能透传
        // JSON 正文；校验后记一条结构化日志，身份只取创建时的 runtime，避开迟到事件与未初始化的代际字段。
        const nativeMarker = "[nibi-runtime-host:exit] ";
        if (windowsRuntime && line.startsWith(nativeMarker) && line.length <= 1024) {
          try {
            const value: unknown = JSON.parse(line.slice(nativeMarker.length));
            if (value && typeof value === "object" && !Array.isArray(value)) {
              const fields = value as Record<string, unknown>;
              const numeric = ["hostPid", "helperPid", "runtimePid", "win32Error"];
              const boolean = ["running", "rootExited", "forced", "jobEmpty"];
              if (
                numeric.every(
                  (key) =>
                    typeof fields[key] === "number" &&
                    Number.isInteger(fields[key]) &&
                    fields[key] >= 0 &&
                    fields[key] <= 0xffffffff,
                ) &&
                boolean.every((key) => typeof fields[key] === "boolean") &&
                [
                  "none",
                  "control_lost",
                  "parent_exited",
                  "root_exited",
                  "start_cancelled",
                  "start_timeout",
                  "close_grace_elapsed",
                ].includes(fields.reason as string) &&
                [
                  "none",
                  "arguments",
                  "parent_handle",
                  "control_pipe",
                  "control_owner",
                  "create_job",
                  "configure_job",
                  "stdio_handles",
                  "handle_list",
                  "inherit_list",
                  "job_attribute",
                  "create_cli",
                  "verify_job",
                  "resume_cli",
                  "root_exit_status",
                  "terminate_job",
                  "query_job",
                  "control_write",
                  "control_peek",
                  "control_read",
                  "control_frame",
                  "open_previous_job",
                  "previous_job_membership",
                ].includes(fields.stage as string)
              ) {
                serviceLog.info(undefined, "Windows runtime host native exit", {
                  hostPid: process.pid,
                  helperPid: child.pid,
                  runtimePid: windowsRuntime.runtimePid,
                  nativeHostPid: fields.hostPid,
                  nativeHelperPid: fields.helperPid,
                  nativeRuntimePid: fields.runtimePid,
                  reason: fields.reason,
                  stage: fields.stage,
                  win32Error: fields.win32Error,
                  running: fields.running,
                  rootExited: fields.rootExited,
                  forced: fields.forced,
                  jobEmpty: fields.jobEmpty,
                });
              }
            }
          } catch {
            // 诊断解析或日志失败不得中断原 stderr/tail 路径。
          }
          // 这是 helper 的宿主诊断行，不是 agent 输出：无论校验是否通过都不进 stderr 尾部
          // （否则会虚增 lineCount、污染诊断分类；2026-11-30 由 windows-only 测试抓出）。
          return;
        }
        const diagnostic = parseNibiProcessDiagnostic(line);
        if (diagnostic && typeof runtimePid === "number") {
          // 根因：只保存 exit tail 会漏掉存活 runtime 的异常；此旁路不依赖 debug 开关。
          // 身份绑定创建时的 child，不能查当前 workspace，避免重启后的迟到事件串进程。
          this.reportProcessLifecycle((reporter) =>
            reporter.onException?.({
              pid: runtimePid!,
              provider: NIBI_AGENT_PROVIDER,
              ...(this.lane ? { lane: this.lane } : {}),
              workspacePath: params.workspacePath,
              runtimeGeneration,
              runtimeInstanceId,
              diagnostic: {
                ...diagnostic,
                // 脱敏占位符可能比原文长，必须再次限长，避免 IPC schema 拒绝合法异常。
                name: redactAgentDiagnostic(diagnostic.name).slice(
                  0,
                  NIBI_PROCESS_DIAGNOSTIC_NAME_MAX_CHARS,
                ),
                message: redactAgentDiagnostic(diagnostic.message).slice(
                  0,
                  NIBI_PROCESS_DIAGNOSTIC_MESSAGE_MAX_CHARS,
                ),
                ...(diagnostic.stack !== undefined
                  ? {
                      stack: redactAgentDiagnostic(diagnostic.stack).slice(
                        0,
                        NIBI_PROCESS_DIAGNOSTIC_STACK_MAX_CHARS,
                      ),
                    }
                  : {}),
              },
            }),
          );
          return;
        }
        stderrTail.append(line);
        debugLog(line);
      },
      ownedProcessStartedAtMs: spawnRequestedAt,
      // POSIX 下 child 由本 manager 以 detached=true 启动，pid 同时就是 Host
      // 拥有的独立 PGID；异常 root exit 后 cleanup 仍可按组回收同组后代。
      ...(process.platform !== "win32" && runtimePid ? { ownedProcessGroupId: runtimePid } : {}),
    });
    const client = new NibiProtocolClient(transport, {
      requireStorageStartup: effectiveCommand.supportsStorageStartup,
      requestTimeoutMs: this.requestTimeoutMs,
    });
    const registerNetworkCapture = () => {
      if (typeof runtimePid !== "number") return;
      const unregisterNetworkCapture = localRuntimeNetworkCapture.register(client, runtimePid);
      child.once("close", unregisterNetworkCapture);
    };
    if (!windowsRuntime) registerNetworkCapture();
    // Agent 进程重启后，Host 仍需要 runtime identity 区分新旧订阅和运行命令。
    // Provider Registry 由新 Worker 从所属 Environment 的 Config 重建，不再由 UI 重新下发。
    const runtimeGeneration = (this.runtimeGenerationByWorkspaceKey.get(workspaceKey) ?? 0) + 1;
    this.runtimeGenerationByWorkspaceKey.set(workspaceKey, runtimeGeneration);
    // 生命周期事件关联只需要本次 runtime 的不透明身份，不能复用包含 workspaceKey 的协议 identity。
    const runtimeInstanceId = `agent-${randomUUID()}`;
    const runtimeIdentity: NibiAgentRuntimeIdentity = {
      generation: runtimeGeneration,
      identity: this.lane
        ? `${workspaceKey}:${runtimeGeneration}:${runtimePid ?? "unknown"}:${this.lane}`
        : `${workspaceKey}:${runtimeGeneration}:${runtimePid ?? "unknown"}`,
      ...(typeof runtimePid === "number" ? { processId: runtimePid } : {}),
      ...(this.lane ? { lane: this.lane } : {}),
      workspaceKey,
    };
    const exitDiagnostics = Promise.withResolvers<void>();
    const managed: ManagedNibiAgentProcess = {
      child,
      ...(windowsRuntime ? { windowsRuntime } : {}),
      client,
      exited: false,
      exitDiagnosticsCompleted: exitDiagnostics.promise,
      readyReported: false,
      runtimeIdentity,
      runtimeInstanceId,
      spawned: false,
      startedAt,
      workspace: {
        workspacePath: params.workspacePath,
        ...(params.workspaceIdentity ? { workspaceIdentity: params.workspaceIdentity } : {}),
      },
    };
    this.processesByWorkspaceKey.set(workspaceKey, managed);
    this.ownedProcesses.add(managed);
    const publishStorage = () => {
      if (this.processesByWorkspaceKey.get(workspaceKey) !== managed) return;
      if (client.storageStartup.isWaiting) this.clearIdleTimer(managed);
      else if (
        client.storageStartup.snapshot?.phase === "ready" &&
        client.pendingOperationRequestCount === 0
      ) {
        this.scheduleIdleReclaim(workspaceKey, managed);
      }
      this.storageStartupEmitter.fire({
        workspaceKey,
        snapshot: { generation: runtimeGeneration, state: client.storageStartup.snapshot ?? null },
      });
    };
    client.storageStartup.onDidChange(publishStorage);
    publishStorage();
    if (this.idleTimeoutMs) {
      client.onPendingRequestsDrained(() => this.scheduleIdleReclaim(workspaceKey, managed));
    }
    const onSpawn = () => {
      managed.spawned = true;
      // Node spawn() 会先返回 ChildProcess，再异步报告 cwd/command ENOENT。
      // 旧代码在确认 spawn 成功前就发布 runtimeRestarted，订阅方随即重连并再次触发
      // 启动，最终形成失败启动 -> 假重启 -> 重连的自激风暴。只有 spawn 事件才表示
      // 新 CLI 运行时真实存在，可以安全通知 v4 订阅方重订。
      if (runtimeGeneration > 1 && this.processesByWorkspaceKey.get(workspaceKey) === managed) {
        this.runtimeRestartedEmitter.fire({ workspaceKey, runtimeIdentity });
      }
      if (this.processesByWorkspaceKey.get(workspaceKey) === managed) {
        this.availableRuntimeIdentityByWorkspaceKey.set(workspaceKey, runtimeIdentity.identity);
        this.runtimeLifecycleEmitter.fire({
          workspacePath: params.workspacePath,
          ...(params.workspaceIdentity ? { workspaceIdentity: params.workspaceIdentity } : {}),
          workspaceKey,
          runtimeIdentity,
          state: "available",
        });
      }
      if (typeof runtimePid === "number") {
        this.reportProcessLifecycle((reporter) =>
          reporter.onSpawn({
            pid: runtimePid!,
            provider: NIBI_AGENT_PROVIDER,
            ...(this.lane ? { lane: this.lane } : {}),
            workspacePath: params.workspacePath,
            command: effectiveCommand.command,
            args: effectiveCommand.args ?? [],
            startedAt,
            runtimeGeneration,
            runtimeInstanceId,
          }),
        );
      }
      this.reportRuntimeReady(managed);
      log("NIBI agent process started", {
        workspaceKey,
        command: effectiveCommand.command,
        cwd: spawnPreflight.cwd,
        pid: runtimePid,
        runtimeHostPid: windowsRuntime?.child.pid,
        durationMs: Date.now() - startStartedAt,
      });
    };
    if (!windowsRuntime) child.once("spawn", onSpawn);
    child.once("error", (error) => {
      errorLog(
        `NIBI agent process error${this.processLifecycleReporter?.onError ? ` ${NIBI_AGENT_LIFECYCLE_LOG_MARKER}` : ""}`,
        {
          workspaceKey,
          pid: runtimePid,
          runtimeHostPid: windowsRuntime?.child.pid,
          runtimeIdentity: runtimeIdentity.identity,
          errorName: error.name,
          errorMessage: error.message,
          errorStack: error.stack,
          spawnPreflight,
        },
      );
      const errno = error as NodeJS.ErrnoException;
      this.reportProcessLifecycle((reporter) =>
        reporter.onError?.({
          pid: typeof runtimePid === "number" ? runtimePid : null,
          provider: NIBI_AGENT_PROVIDER,
          ...(this.lane ? { lane: this.lane } : {}),
          workspacePath: params.workspacePath,
          command: effectiveCommand.command,
          args: effectiveCommand.args ?? [],
          errorName: error.name || "Error",
          ...(typeof errno.code === "string" ? { errorCode: errno.code } : {}),
          errorMessage: error.message,
          ...(error.stack ? { errorStack: error.stack } : {}),
          runtimeGeneration,
          runtimeInstanceId,
          occurredAt: Date.now(),
        }),
      );
      if (runtimePid == null) {
        exitDiagnostics.resolve();
        this.ownedProcesses.delete(managed);
      }
    });
    const onExit = async (code: number | null, signal: NodeJS.Signals | null) => {
      try {
        managed.exited = true;
        this.clearIdleTimer(managed);
        const endedAt = Date.now();
        const terminationKind = managed.terminationIntent?.kind ?? "unexpected";
        // 协议解析/stream 故障会先触发 protocol-close，再由 Host 用 SIGTERM
        // 回收仍存活的进程。若只透传主动 termination intent，desktop 只能看到最终信号，
        // 无法区分协议故障与受控退出；保留首次 cleanup 原因作为结构化根因。
        const terminationReason = managed.terminationIntent?.reason ?? managed.firstCleanupReason;
        // 协议已立即失效，但 exit 先于 stderr EOF；保留旧 runtime 闭包身份收齐最后诊断。
        await transport.waitForStderrDrain();
        const stderr = stderrTail.snapshot();
        const exitContext = {
          workspaceKey,
          pid: runtimePid,
          runtimeHostPid: windowsRuntime?.child.pid,
          runtimeIdentity: runtimeIdentity.identity,
          code,
          signal,
          terminationKind,
          terminationReason,
        };
        // 之前日志只有新的 "process started"，缺少旧 pid 的退出轨迹。
        // agent native crash 后 UI 只会看到 protocol close/Session is not active，无法判断是崩溃还是主动重启。
        log("NIBI agent process exited", exitContext);
        const stderrDiagnostics =
          terminationKind === "unexpected" ? parseStderrDiagnostics(stderr.tail) : undefined;
        const exitCategory =
          terminationKind === "unexpected"
            ? classifyExit({
                exitCode: code,
                signal,
                reason: terminationReason,
                expected: false,
                runtimeReady: managed.readyAt != null,
                diagnosticText: stderr.tail.join("\n"),
              })
            : undefined;
        if (terminationKind === "unexpected" && stderrDiagnostics && exitCategory) {
          // Agent 顶层异常只写 stderr 并以非零 code 退出；stderr 过去仅走开发态
          // debug，生产日志只剩 code=1，无法还原异常。不能只按非零 code 判断：signal crash
          // 和长期运行的 Agent 自行 exit 0 同样是非预期退出。
          // 已有独立生命周期事件，显式标记包装日志，避免 Electron 将其再计为 JS 异常。
          // 原始 tail 之外再给出 shared 解析后的类型化诊断，生产日志可直接看到
          // oom/sqlite/errno、错误码与去重次数，不再依赖 Desktop 二次解析。
          errorLog(
            `Nibi agent process exited unexpectedly${this.processLifecycleReporter ? ` ${NIBI_AGENT_LIFECYCLE_LOG_MARKER}` : ""}`,
            {
              ...exitContext,
              stderr,
              stderrDiagnostics: {
                category: exitCategory,
                lineCount: stderrDiagnostics.lineCount,
                truncated: stderrDiagnostics.truncated,
                primary: stderrDiagnostics.primary,
                diagnostics: stderrDiagnostics.diagnostics,
              },
            },
          );
        }
        if (terminationKind === "unexpected" && stderrDiagnostics && exitCategory) {
          const primary = stderrDiagnostics.primary;
          const diagnosticSummary = primary
            ? sanitizeDiagnosticText(primary.message, {
                workspacePath: params.workspacePath,
                maxLength: 500,
              })
            : undefined;
          this.reportRuntimeExited(managed, {
            code,
            signal,
            endedAt,
            category: exitCategory,
            ...(stderrDiagnostics.diagnosticClass
              ? { diagnosticClass: stderrDiagnostics.diagnosticClass }
              : {}),
            ...(primary?.code ? { errorCode: primary.code } : {}),
            ...(diagnosticSummary ? { diagnosticSummary } : {}),
          });
        }
        if (typeof runtimePid === "number") {
          this.reportProcessLifecycle((reporter) =>
            reporter.onExit({
              pid: runtimePid!,
              provider: NIBI_AGENT_PROVIDER,
              ...(this.lane ? { lane: this.lane } : {}),
              workspacePath: params.workspacePath,
              exitCode: code,
              signal,
              endedAt,
              terminationKind,
              runtimeReady: managed.readyAt != null,
              ...(terminationReason ? { terminationReason } : {}),
              runtimeGeneration,
              runtimeInstanceId,
              uptimeMs: Math.max(0, endedAt - startedAt),
              stderrLineCount: stderr.lineCount,
              ...(terminationKind === "unexpected" && stderr.tail.length > 0
                ? { stderrTail: stderr.tail }
                : {}),
            }),
          );
        }
      } finally {
        exitDiagnostics.resolve();
      }
    };
    if (windowsRuntime) windowsRuntime.onRootExit(onExit);
    else child.once("exit", onExit);
    client.onRequestTimeout((event) => {
      if (this.processesByWorkspaceKey.get(workspaceKey) !== managed) {
        return;
      }
      if (event.method === "workspace/cancelGenerateText") {
        warnLog(
          "NIBI agent cancel notification timed out; keeping client (best-effort control plane)",
          {
            workspaceKey,
            method: event.method,
            requestId: event.requestId,
            timeoutMs: event.timeoutMs,
            pid: runtimePid,
          },
        );
        return;
      }
      warnLog("NIBI agent request timed out; disposing stale protocol client", {
        workspaceKey,
        method: event.method,
        requestId: event.requestId,
        timeoutMs: event.timeoutMs,
        pid: runtimePid,
      });
      this.processesByWorkspaceKey.delete(workspaceKey);
      this.reportRuntimeUnavailable(managed);
      // timeout 说明协议请求/响应链路已经不可信。旧实现只 reject 当前请求，
      // 但 child 仍未 exit，后续同 workspace 会继续复用坏 client 并反复超时。
      // 这里主动回收进程树，让下一次 getClient 重新拉起干净的 app-server。
      void this.cleanupManagedProcessWithRetry(
        managed,
        "request-timeout",
        "request-timeout",
        "request timeout",
      ).catch(() => undefined);
    });
    client.onClose(() => {
      const wasActiveClient = this.processesByWorkspaceKey.get(workspaceKey) === managed;
      log("NIBI agent protocol client closed", {
        workspaceKey,
        pid: runtimePid,
        runtimeIdentity: runtimeIdentity.identity,
        wasActiveClient,
      });
      if (wasActiveClient) {
        this.processesByWorkspaceKey.delete(workspaceKey);
      }
      this.reportRuntimeUnavailable(managed);
      if (this.ownedProcesses.has(managed)) {
        // 根 child 的 exit 不等于同组 MCP 后代已退出。即使 protocol close
        // 来自根进程退出，也必须按原进程组完成幂等回收后才能释放 Host 所有权。
        void this.cleanupManagedProcessWithRetry(
          managed,
          "protocol-close",
          "protocol-close",
          "protocol close",
        ).catch(() => undefined);
      }
    });
    if (windowsRuntime) {
      const assertAdmission = () => {
        admissionSignal.throwIfAborted();
        if (
          this.disposed ||
          (this.restartGenerationByWorkspaceKey.get(workspaceKey) ?? 0) !== startGeneration
        ) {
          throw new Error("NIBI agent process start was cancelled.");
        }
      };
      try {
        // ready 是异步边界，恢复 CLI 前重新核对原 admission，旧启动不能跨代复活。
        assertAdmission();
        runtimePid = await windowsRuntime.ready();
        managed.runtimePid = runtimePid;
        runtimeIdentity.processId = runtimePid;
        runtimeIdentity.identity = this.lane
          ? `${workspaceKey}:${runtimeGeneration}:${runtimePid}:${this.lane}`
          : `${workspaceKey}:${runtimeGeneration}:${runtimePid}`;
        assertAdmission();
        registerNetworkCapture();
        await windowsRuntime.start();
        onSpawn();
      } catch (error) {
        if (this.processesByWorkspaceKey.get(workspaceKey) === managed)
          this.processesByWorkspaceKey.delete(workspaceKey);
        await this.cleanupManagedProcessWithRetry(
          managed,
          "protocol-close",
          "protocol-close",
          "start cancellation",
        ).catch(() => undefined);
        throw error;
      }
    }
    return client;
  }

  async getRuntimeIdentity(params: {
    workspacePath: string;
    workspaceIdentity?: string;
  }): Promise<NibiAgentRuntimeIdentity> {
    const workspaceKey = resolveWorkspaceKey(params);
    const managed = this.processesByWorkspaceKey.get(workspaceKey);
    // runtime identity 是查询接口，旧实现却复用了启动型 getClient，
    // 导致 provider 保存等被动探测按 workspace 数量隐式 spawn Agent CLI。
    if (!managed || managed.exited || managed.child.killed) {
      throw new Error("NIBI agent runtime identity is unavailable.");
    }
    return managed.runtimeIdentity;
  }

  async canStart(params: {
    workspacePath: string;
    workspaceIdentity?: string;
  }): Promise<{ available: boolean; workspaceKey: string; reason?: string }> {
    const workspaceKey = resolveWorkspaceKey(params);
    try {
      const command = await this.commandResolver({
        ...params,
        ...(this.presentationSurface ? { presentationSurface: this.presentationSurface } : {}),
        workspaceKey,
      });
      return command
        ? { available: true, workspaceKey }
        : {
            available: false,
            workspaceKey,
            reason: "NIBI_AGENT_SERVER_COMMAND is not configured",
          };
    } catch (error) {
      return {
        available: false,
        workspaceKey,
        reason: error instanceof Error ? error.message : String(error),
      };
    }
  }

  async disposeWorkspace(params: {
    workspacePath: string;
    workspaceIdentity?: string;
  }): Promise<void> {
    const workspaceKey = resolveWorkspaceKey(params);
    this.restartGenerationByWorkspaceKey.set(
      workspaceKey,
      (this.restartGenerationByWorkspaceKey.get(workspaceKey) ?? 0) + 1,
    );
    this.abortPendingStarts(workspaceKey);
    const managed = this.processesByWorkspaceKey.get(workspaceKey);
    this.processesByWorkspaceKey.delete(workspaceKey);
    // dispose 不能把尚未完成的 start promise 从追踪表中删掉。删除会让
    // recovery/UI 的下一次 getClient 再开一条 spawn，旧 promise 随后又可能越过异步
    // resolve 回写进程池，形成同一 workspace 的 spawn/dispose 风暴。代际检查会让旧
    // promise 在真正 spawn 前失败，finally 再按 promise identity 清理 map。
    if (managed) {
      // restartWorkspaceProcess 只应回收当前 workspace 的 agent。
      // 不能复用 disposeAll，否则会把整个 manager 标记为已关闭，后续首发/预热无法重新拉起。
      this.reportRuntimeUnavailable(managed);
      await this.cleanupManagedProcessWithRetry(
        managed,
        "workspace-dispose",
        "workspace-dispose-retry",
        "workspace dispose",
      );
    }
  }

  private abortPendingStarts(
    workspaceKey: string,
    reason = new Error("NIBI agent process start was cancelled."),
  ): void {
    const controllers = this.startAdmissionAbortControllersByWorkspaceKey.get(workspaceKey);
    if (!controllers) {
      return;
    }
    for (const controller of controllers) {
      controller.abort(reason);
    }
  }

  private abortAllPendingStarts(
    reason = new Error("NIBI agent process manager is disposed."),
  ): void {
    for (const workspaceKey of this.startAdmissionAbortControllersByWorkspaceKey.keys()) {
      this.abortPendingStarts(workspaceKey, reason);
    }
  }

  disposeAll(): void {
    this.disposed = true;
    this.storageStartupEmitter.dispose();
    this.abortAllPendingStarts();
    for (const managed of this.ownedProcesses) {
      this.recordTerminationIntent(managed, "manager-dispose");
      this.reportRuntimeUnavailable(managed);
      managed.client.dispose();
    }
    this.processesByWorkspaceKey.clear();
    this.startingByWorkspaceKey.clear();
  }

  async disposeAllAndWait(): Promise<void> {
    if (this.disposeAllInFlight) {
      return this.disposeAllInFlight;
    }
    this.disposed = true;
    this.storageStartupEmitter.dispose();
    this.abortAllPendingStarts();

    const managedProcesses = [...this.ownedProcesses];
    for (const managed of managedProcesses) {
      this.reportRuntimeUnavailable(managed);
    }
    this.processesByWorkspaceKey.clear();
    this.startingByWorkspaceKey.clear();

    // app/host 退出时旧逻辑只同步 dispose client，底层进程树的 SIGKILL 兜底
    // 依赖 unref timer，host 自己退出后 timer 不会再执行，nibi-cli 会残留为孤儿进程。
    // 这里让 host 可以等待每个 workspace 的 agent 进程树完成 graceful + force 清理。
    this.disposeAllInFlight = Promise.all(
      managedProcesses.map((managed) => this.cleanupManagedProcessForShutdown(managed)),
    ).then(() => undefined);
    try {
      await this.disposeAllInFlight;
    } finally {
      this.disposeAllInFlight = undefined;
    }
  }
}
