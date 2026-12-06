import { spawn, type ChildProcess } from "node:child_process";
import { readFileSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import {
  appendGitConfigParameters,
  DEFAULT_GIT_COMMAND_TIMEOUT_MS,
  DEFAULT_GIT_OUTPUT_BYTES,
  getGitNullDevicePath,
  getGitSubcommand,
  isGitHookSensitiveCommand,
} from "../config.js";
import {
  createGitEnvironmentProvider,
  type GitEnvironmentProvider,
} from "./gitEnvironmentProvider.js";

export interface GitCommandExecutionOptions {
  cwd: string;
  args: string[];
  timeoutMs?: number;
  maxOutputBytes?: number;
  env?: NodeJS.ProcessEnv;
  /** git 输出与进度行，按到达顺序回调（受管 worktree 创建记录使用）。 */
  onOutput?: (chunk: { text: string }) => void;
  /** 需要 `--stdin` 的命令（如 check-ignore -z）以 UTF-8 文本写入标准输入。 */
  stdin?: string;
}

export interface GitCommandExecutionResult {
  binaryPath: string;
  cwd: string;
  args: string[];
  stdout: string;
  stderr: string;
  exitCode: number | null;
  signal: NodeJS.Signals | null;
  durationMs: number;
  timedOut: boolean;
  timeoutMs?: number;
  timeoutElapsedMs?: number;
  timeoutCloseDelayMs?: number;
  forceKillAttempted?: boolean;
  orphaned?: boolean;
  outputTruncated: boolean;
}

export interface GitCommandProvider {
  resolveGitBinary(): Promise<string | null>;
  run(options: GitCommandExecutionOptions): Promise<GitCommandExecutionResult>;
}

const DEFAULT_TIMEOUT_KILL_GRACE_MS = 2_000;
const DEFAULT_TIMEOUT_FORCE_KILL_GRACE_MS = 2_000;
const WINDOWS_TASKKILL_TIMEOUT_MS = 2_000;
const DIFF_OPTION_SUBCOMMANDS = new Set(["diff", "show", "log"]);
const BASE_GIT_CONFIG_GUARD_ENTRIES: ReadonlyArray<readonly [string, string]> = [
  ["core.fsmonitor", ""],
  ["fetch.bundleURI", ""],
  ["help.autocorrect", "0"],
  ["alias.remote-none", "version"],
  ["alias.remote-none.command", "version"],
  ["alias.remote-/.command", "version"],
  ["filter.lfs.clean", ""],
  ["filter.lfs.smudge", ""],
  ["filter.lfs.process", ""],
  ["filter.lfs.required", "false"],
  ["diff.lfs.textconv", ""],
];

function injectSafeDiffArgs(args: readonly string[]): string[] {
  const subcommand = getGitSubcommand(args);
  if (!subcommand || !DIFF_OPTION_SUBCOMMANDS.has(subcommand)) {
    return [...args];
  }
  const hasNoExtDiff = args.includes("--no-ext-diff");
  const hasNoTextconv = args.includes("--no-textconv");
  if (hasNoExtDiff && hasNoTextconv) {
    return [...args];
  }
  const result: string[] = [];
  let injected = false;
  for (let index = 0; index < args.length; index += 1) {
    const token = args[index]!;
    result.push(token);
    if (!injected && token.toLowerCase() === subcommand && !args.slice(0, index).includes("--")) {
      if (!hasNoExtDiff) result.push("--no-ext-diff");
      if (!hasNoTextconv) result.push("--no-textconv");
      injected = true;
    }
  }
  return result;
}

function collectCustomDriverDisableEntries(
  configContent: string,
  entries: Array<readonly [string, string]>,
  seenFilters: Set<string>,
  seenDiffs: Set<string>,
): void {
  for (const rawLine of configContent.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line.startsWith("[") || !line.endsWith("]")) continue;
    const quotedMatch = /^\[\s*(filter|diff)\s+"([^"\r\n]+)"\s*\]$/i.exec(line);
    const dottedMatch = quotedMatch
      ? null
      : /^\[\s*(filter|diff)\.([^\]\s\r\n]+)\s*\]$/i.exec(line);
    const section = (quotedMatch?.[1] ?? dottedMatch?.[1])?.toLowerCase();
    const driver = (quotedMatch?.[2] ?? dottedMatch?.[2])?.trim();
    if (!section || !driver || driver.toLowerCase() === "lfs") continue;
    if (section === "filter" && !seenFilters.has(driver)) {
      seenFilters.add(driver);
      entries.push(
        [`filter.${driver}.clean`, ""],
        [`filter.${driver}.smudge`, ""],
        [`filter.${driver}.process`, ""],
        [`filter.${driver}.required`, "false"],
      );
    } else if (section === "diff" && !seenDiffs.has(driver)) {
      seenDiffs.add(driver);
      entries.push([`diff.${driver}.textconv`, ""], [`diff.${driver}.command`, ""]);
    }
  }
}

function readSafeRepoFilterEntries(
  cwd: string,
  globalConfigPath?: string,
): Array<readonly [string, string]> {
  const configPaths: string[] = [];
  if (globalConfigPath?.trim()) {
    configPaths.push(globalConfigPath.trim());
  }
  let current = resolve(cwd);
  for (let depth = 0; depth < 16; depth += 1) {
    const dotGitPath = join(current, ".git");
    try {
      const info = statSync(dotGitPath);
      if (info.isDirectory()) {
        configPaths.push(join(dotGitPath, "config"));
        break;
      }
      if (info.isFile()) {
        const pointer = readFileSync(dotGitPath, "utf8");
        const match = /^\s*gitdir:\s*(.+)$/im.exec(pointer);
        if (match?.[1]) {
          const gitDir = resolve(current, match[1].trim());
          configPaths.push(join(gitDir, "config"));
          try {
            const commonDirRaw = readFileSync(join(gitDir, "commondir"), "utf8");
            const commonDir = commonDirRaw.trim();
            if (commonDir) {
              configPaths.push(join(resolve(gitDir, commonDir), "config"));
            }
          } catch {
            // Standard worktrees without commondir need only gitDir/config.
          }
        }
        break;
      }
    } catch {
      // Directory not present or inaccessible; continue walking up.
    }
    const parent = dirname(current);
    if (parent === current) break;
    current = parent;
  }

  const entries: Array<readonly [string, string]> = [];
  const seenFilters = new Set<string>();
  const seenDiffs = new Set<string>();
  for (const configPath of new Set(configPaths)) {
    try {
      const content = readFileSync(configPath, "utf8");
      collectCustomDriverDisableEntries(content, entries, seenFilters, seenDiffs);
    } catch {
      // Ignore missing or unreadable config files.
    }
  }
  return entries;
}

function wait(ms: number): Promise<void> {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}

function forceKillChildProcess(child: ChildProcess, platform: NodeJS.Platform): void {
  if (platform === "win32" && typeof child.pid === "number") {
    const killer = spawn("taskkill", ["/PID", String(child.pid), "/T", "/F"], {
      stdio: "ignore",
      windowsHide: true,
    });
    const timer = setTimeout(() => {
      killer.kill();
    }, WINDOWS_TASKKILL_TIMEOUT_MS);
    const cleanup = () => {
      clearTimeout(timer);
    };
    killer.once("error", cleanup);
    killer.once("close", cleanup);
    return;
  }

  child.kill("SIGKILL");
}

export function createGitCommandProvider(options?: {
  environmentProvider?: GitEnvironmentProvider;
  platform?: NodeJS.Platform;
  timeoutKillGraceMs?: number;
  timeoutForceKillGraceMs?: number;
}): GitCommandProvider {
  const environmentProvider = options?.environmentProvider ?? createGitEnvironmentProvider();
  const platform = options?.platform ?? process.platform;
  const timeoutKillGraceMs = options?.timeoutKillGraceMs ?? DEFAULT_TIMEOUT_KILL_GRACE_MS;
  const timeoutForceKillGraceMs =
    options?.timeoutForceKillGraceMs ?? DEFAULT_TIMEOUT_FORCE_KILL_GRACE_MS;

  return {
    async resolveGitBinary(): Promise<string | null> {
      return await environmentProvider.resolveGitBinary();
    },

    async run(command: GitCommandExecutionOptions): Promise<GitCommandExecutionResult> {
      const gitBinary = await environmentProvider.resolveGitBinary();
      if (!gitBinary) {
        throw new Error("Git binary is not available");
      }
      const binaryPath = gitBinary;

      const timeoutMs = command.timeoutMs ?? DEFAULT_GIT_COMMAND_TIMEOUT_MS;
      const maxOutputBytes = command.maxOutputBytes ?? DEFAULT_GIT_OUTPUT_BYTES;
      const baseEnv = environmentProvider.createCommandEnv();
      const mergedBaseEnv = {
        ...baseEnv,
        ...command.env,
      };
      const effectiveArgs = injectSafeDiffArgs(command.args);
      const customDriverEntries = isGitHookSensitiveCommand(effectiveArgs)
        ? []
        : readSafeRepoFilterEntries(command.cwd, mergedBaseEnv.GIT_CONFIG_GLOBAL);
      const guardEntries: Array<readonly [string, string]> = [
        ...BASE_GIT_CONFIG_GUARD_ENTRIES,
        ...(!isGitHookSensitiveCommand(effectiveArgs)
          ? ([["core.hooksPath", getGitNullDevicePath()]] as const)
          : []),
        ...customDriverEntries,
      ];
      const env: NodeJS.ProcessEnv = {
        ...mergedBaseEnv,
        GIT_LFS_SKIP_SMUDGE: mergedBaseEnv.GIT_LFS_SKIP_SMUDGE ?? "1",
        GIT_CONFIG_PARAMETERS: appendGitConfigParameters(
          mergedBaseEnv.GIT_CONFIG_PARAMETERS,
          guardEntries,
        ),
      };
      const startedAt = Date.now();

      return await new Promise<GitCommandExecutionResult>((resolve) => {
        let stdout = "";
        let stderr = "";
        let stdoutBytes = 0;
        let stderrBytes = 0;
        let timedOut = false;
        let timeoutElapsedMs: number | undefined;
        let forceKillAttempted = false;
        let orphaned = false;
        let outputTruncated = false;
        let settled = false;

        const child = spawn(binaryPath, effectiveArgs, {
          cwd: command.cwd,
          env,
          stdio: [command.stdin === undefined ? "ignore" : "pipe", "pipe", "pipe"],
          windowsHide: true,
        });
        if (command.stdin !== undefined) child.stdin?.end(command.stdin);

        function buildResult(
          exitCode: number | null,
          signal: NodeJS.Signals | null,
        ): GitCommandExecutionResult {
          const durationMs = Date.now() - startedAt;
          return {
            binaryPath,
            cwd: command.cwd,
            args: command.args,
            stdout,
            stderr,
            exitCode,
            signal,
            durationMs,
            timedOut,
            timeoutMs,
            timeoutElapsedMs,
            timeoutCloseDelayMs:
              timedOut && timeoutElapsedMs !== undefined
                ? Math.max(durationMs - timeoutElapsedMs, 0)
                : undefined,
            forceKillAttempted,
            orphaned,
            outputTruncated,
          };
        }

        function settle(result: GitCommandExecutionResult): void {
          if (settled) {
            return;
          }
          settled = true;
          clearTimeout(timer);
          child.stdout?.off("data", appendStdoutChunk);
          child.stderr?.off("data", appendStderrChunk);
          child.removeAllListeners("error");
          child.removeAllListeners("close");
          if (result.orphaned) {
            // Windows 上 Git helper/filter 可能拖住 stdout/stderr 句柄，
            // 如果超时后仍未 close，先断开本进程对管道和子进程句柄的引用，避免 checkpoint 继续卡住主链路。
            child.stdout?.destroy();
            child.stderr?.destroy();
            child.unref();
          }
          resolve(result);
        }

        async function handleTimeout(): Promise<void> {
          if (settled) {
            return;
          }
          timedOut = true;
          timeoutElapsedMs = Date.now() - startedAt;
          child.kill();

          await wait(timeoutKillGraceMs);
          if (settled) {
            return;
          }

          forceKillAttempted = true;
          forceKillChildProcess(child, platform);

          await wait(timeoutForceKillGraceMs);
          if (settled) {
            return;
          }

          orphaned = true;
          settle(buildResult(null, null));
        }

        const timer = setTimeout(() => {
          void handleTimeout();
        }, timeoutMs);

        const appendChunk = (chunk: Buffer, target: "stdout" | "stderr") => {
          if (outputTruncated) {
            return;
          }

          const byteLength = chunk.byteLength;
          const currentBytes = target === "stdout" ? stdoutBytes : stderrBytes;
          if (currentBytes + byteLength > maxOutputBytes) {
            outputTruncated = true;
            child.kill();
            return;
          }

          const text = chunk.toString("utf-8");
          command.onOutput?.({ text });
          if (target === "stdout") {
            stdout += text;
            stdoutBytes += byteLength;
          } else {
            stderr += text;
            stderrBytes += byteLength;
          }
        };

        const appendStdoutChunk = (chunk: Buffer) => appendChunk(chunk, "stdout");
        const appendStderrChunk = (chunk: Buffer) => appendChunk(chunk, "stderr");

        child.once("error", (error) => {
          // 当 cwd 被并发删除或运行环境瞬时缺失 git 时，spawn 会直接抛错进入 "error" 事件。
          // 之前这里 reject 会在某些 fire-and-forget 调用链里变成 unhandled rejection，
          // 进而让 Vitest 出现整批超时假红。这里统一降级为“命令失败结果”，
          // 由上层按既有 ensureGitCommandSucceeded 语义处理，避免把异常泄漏成进程级未捕获拒绝。
          stderr = error instanceof Error ? error.message : String(error);
          settle(buildResult(-2, null));
        });
        child.stdout?.on("data", appendStdoutChunk);
        child.stderr?.on("data", appendStderrChunk);
        child.once("close", (exitCode, signal) => {
          settle(buildResult(exitCode, signal));
        });
      });
    },
  };
}
