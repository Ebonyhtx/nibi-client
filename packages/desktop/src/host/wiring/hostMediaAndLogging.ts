import { randomUUID } from "node:crypto";
import { createRemoteConnectionProgressContext } from "@nibi/server/remote/remoteConnectionProgressContext.js";
import type { IRemoteBackend } from "@nibi/server/remote";
import { createServiceLogger } from "@nibi/services/node";
import {
  HostResponseTypes,
  formatLogPrefix,
  type RemoteTarget,
  type WindowHostAttachmentScope,
} from "@nibi/shared";
import { createBrowserControlMainBridge } from "../browserControlMainBridge.js";
import { materializeBrowserRecordingArtifact } from "../browserRecordingArtifactMaterializer.js";
import { shouldReportHostConsoleError, stringifyHostLogArg } from "../hostLog.js";
import { resolveRpcLogLevel } from "../rpcLogLevel.js";
import type { HostLogger, HostLogLevel, HostRemoteConnectionCapabilities } from "./types.js";

const FEEDBACK_LOG_ARCHIVE_TIMEOUT_MS = 120_000;
const LOCAL_MEDIA_PREVIEW_AUTH_TIMEOUT_MS = 15_000;

interface PendingFeedbackLogArchiveRequest {
  resolve: (archive: { path: string; size: number }) => void;
  reject: (error: Error) => void;
  onProgress?: (event: { processedBytes: number; totalBytes: number }) => void;
  timeoutTimer?: ReturnType<typeof setTimeout>;
}

interface PendingLocalMediaPreviewPathAuthorization {
  resolve: (path: string) => void;
  reject: (error: Error) => void;
  timeoutTimer?: ReturnType<typeof setTimeout>;
}

export function formatRemoteTargetForLog(target: RemoteTarget): string {
  switch (target.kind) {
    case "ssh":
      return `ssh:${target.username}@${target.host}:${target.port ?? 22}`;
    case "wsl": {
      const user = target.user?.trim();
      const distro = target.distro ?? "default";
      return user ? `wsl:${distro}:${user}` : `wsl:${distro}`;
    }
    case "docker":
      return `docker:${target.container}`;
    case "server":
      return `server:${target.name?.trim() || target.url}`;
  }
}

export function createHostMediaAndLoggingController(deps: {
  parentPort: Electron.ParentPort | undefined;
  resolveScopedCapabilities: (
    scope: Extract<WindowHostAttachmentScope, { kind: "remote" }>,
  ) => HostRemoteConnectionCapabilities | undefined;
}) {
  const { parentPort } = deps;

  let activeRemoteMediaRequests = 0;
  const hostRemoteMediaRequestLimiter = {
    tryAcquire: () => {
      if (activeRemoteMediaRequests >= 4) return false;
      activeRemoteMediaRequests += 1;
      return true;
    },
    release: () => {
      activeRemoteMediaRequests = Math.max(0, activeRemoteMediaRequests - 1);
    },
    getState: () => ({ active: activeRemoteMediaRequests, limit: 4 }),
  };
  const remoteMediaRangePreviewEnabled =
    process.env["NIBI_REMOTE_MEDIA_RANGE_PREVIEW_ENABLED"] !== "0";

  const pendingFeedbackLogArchiveRequests = new Map<string, PendingFeedbackLogArchiveRequest>();
  let nextFeedbackLogArchiveRequestSeq = 0;
  const pendingLocalMediaPreviewPathAuthorizations = new Map<
    string,
    PendingLocalMediaPreviewPathAuthorization
  >();

  function disposePendingHostIpcRequests(reason: string): void {
    const disposeError = new Error(`Host disposed before response (${reason})`);
    for (const [requestId, pending] of pendingFeedbackLogArchiveRequests) {
      pendingFeedbackLogArchiveRequests.delete(requestId);
      if (pending.timeoutTimer) clearTimeout(pending.timeoutTimer);
      pending.reject(disposeError);
    }
    for (const [requestId, pending] of pendingLocalMediaPreviewPathAuthorizations) {
      pendingLocalMediaPreviewPathAuthorizations.delete(requestId);
      if (pending.timeoutTimer) clearTimeout(pending.timeoutTimer);
      pending.reject(disposeError);
    }
  }

  function authorizeLocalMediaPreviewPath(path: string): Promise<string> {
    if (!parentPort) {
      return Promise.reject(new Error("parentPort unavailable"));
    }
    const requestId = randomUUID();
    return new Promise<string>((resolve, reject) => {
      const entry: PendingLocalMediaPreviewPathAuthorization = { resolve, reject };
      entry.timeoutTimer = setTimeout(() => {
        if (!pendingLocalMediaPreviewPathAuthorizations.delete(requestId)) return;
        reject(new Error("本地视频预览路径授权超时"));
      }, LOCAL_MEDIA_PREVIEW_AUTH_TIMEOUT_MS);
      entry.timeoutTimer.unref?.();
      pendingLocalMediaPreviewPathAuthorizations.set(requestId, entry);
      try {
        parentPort.postMessage({
          type: HostResponseTypes.LocalMediaPreviewPathAuthorizeRequest,
          requestId,
          path,
        });
      } catch (error) {
        pendingLocalMediaPreviewPathAuthorizations.delete(requestId);
        clearTimeout(entry.timeoutTimer);
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  const rawConsole = {
    log: console.log.bind(console),
    warn: console.warn.bind(console),
    error: console.error.bind(console),
  };

  function reportHostLog(level: HostLogLevel, args: unknown[]): void {
    if (!parentPort) {
      return;
    }

    try {
      parentPort.postMessage({
        type: HostResponseTypes.Log,
        level,
        source: "host",
        message: args.map((arg) => stringifyHostLogArg(arg)).join(" "),
      });
    } catch {
      // 日志上报失败不应影响 host 主流程。
    }
  }

  function writeHostLog(level: HostLogLevel, ...args: unknown[]): void {
    // 前缀与进程名同一套品牌（process-names 用 `nibi` 前缀；日志不能还是 zcode）。
    const prefix = formatLogPrefix("nibi-host", process.pid);
    const consoleFn =
      level === "error" ? rawConsole.error : level === "warn" ? rawConsole.warn : rawConsole.log;
    consoleFn(prefix, ...args);
    reportHostLog(level, [prefix, ...args]);
  }

  const logger: HostLogger = {
    info: (...args: unknown[]) => writeHostLog("info", ...args),
    warn: (...args: unknown[]) => writeHostLog("warn", ...args),
    error: (...args: unknown[]) => writeHostLog("error", ...args),
  };

  // 后台输出轮询仍需独立的 debug logger，不能随其他日志调用方移除而丢失工厂导入。
  const rpcDebugLogger = createServiceLogger("rpc");

  function logRpc(message: string, ...args: unknown[]): void {
    const level = resolveRpcLogLevel(message, ...args);
    if (level === "debug") {
      rpcDebugLogger.debug(undefined, message, ...args);
      return;
    }
    logger[level](message, ...args);
  }

  const remoteConnectionProgressContext = createRemoteConnectionProgressContext({
    emit: ({ requestId, level, args }) => {
      if (!parentPort) {
        return;
      }
      try {
        parentPort.postMessage({
          type: HostResponseTypes.RemoteWorkspaceConnectionLog,
          requestId,
          level,
          message: args.map((arg) => stringifyHostLogArg(arg)).join(" "),
        });
      } catch {
        // 连接进度上报失败不应中断 SSH/WSL/Docker 的真实连接流程。
      }
    },
  });

  function createFullFeedbackLogArchiveViaMain(
    sourceDir: string,
    options?: {
      onProgress?: (event: { processedBytes: number; totalBytes: number }) => void;
    },
  ): Promise<{ path: string; size: number }> {
    const requestId = `feedback-log-archive-${Date.now()}-${nextFeedbackLogArchiveRequestSeq++}`;
    options?.onProgress?.({ processedBytes: 0, totalBytes: 0 });

    return new Promise((resolve, reject) => {
      const entry: PendingFeedbackLogArchiveRequest = {
        resolve,
        reject,
        onProgress: options?.onProgress,
      };
      entry.timeoutTimer = setTimeout(() => {
        if (!pendingFeedbackLogArchiveRequests.delete(requestId)) return;
        reject(new Error("反馈日志归档创建超时"));
      }, FEEDBACK_LOG_ARCHIVE_TIMEOUT_MS);
      entry.timeoutTimer.unref?.();
      pendingFeedbackLogArchiveRequests.set(requestId, entry);
      if (!parentPort) {
        pendingFeedbackLogArchiveRequests.delete(requestId);
        clearTimeout(entry.timeoutTimer);
        reject(new Error("parentPort unavailable"));
        return;
      }
      // 问题反馈以前在 host service 内走 compactLogArchive 的 full fallback，
      // 收集范围和“导出日志”不一致，缺少 nibi-cli 日志、rollout/debug 以及导出链路脱敏。
      // 这里把完整日志打包委托给 main process 的导出日志同源逻辑，host 只拿 zip 路径继续上传。
      try {
        parentPort.postMessage({
          type: HostResponseTypes.FeedbackLogArchiveRequest,
          requestId,
          sourceDir,
        });
      } catch (error) {
        pendingFeedbackLogArchiveRequests.delete(requestId);
        clearTimeout(entry.timeoutTimer);
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  // browser-use host↔main 桥：把 agent 的 browser 命令经 parentPort 转给 main（WebContentsView+CDP）。
  // parentPort 为空（不应发生于 host 进程）时 postToMain 抛错，bridge 自身返回 backend_unavailable。
  const browserControlMainBridge = createBrowserControlMainBridge({
    postToMain: (message) => {
      if (!parentPort) {
        throw new Error("parentPort unavailable");
      }
      parentPort.postMessage(message);
    },
    materializeRecording: (input) => {
      let remoteBackend: Pick<IRemoteBackend, "upload"> | undefined;
      if (input.remoteSessionId) {
        const workspaceIdentity = input.workspaceIdentity;
        if (!workspaceIdentity?.trim()) {
          throw new Error("remote Browser recording materialization requires workspaceIdentity");
        }
        // Window Host 重构后同一进程可同时持有多个远端连接，旧的进程级
        // remoteConnection 会串 session。必须用完整 scope 从 registry 的权威 entry 取 uploader。
        remoteBackend = deps.resolveScopedCapabilities({
          kind: "remote",
          remoteSessionId: input.remoteSessionId,
          workspacePath: input.workspacePath,
          workspaceIdentity,
        })?.browserRecordingUploader;
        if (!remoteBackend) {
          throw new Error(
            "Source Server browser recording transfer requires the remote resource transaction path",
          );
        }
      }
      return materializeBrowserRecordingArtifact({
        ...input,
        ...(remoteBackend ? { remoteBackend } : {}),
      });
    },
  });

  function installConsoleOverrides(): void {
    console.log = (...args: unknown[]) => {
      rawConsole.log(...args);
      reportHostLog("info", args);
    };
    console.warn = (...args: unknown[]) => {
      rawConsole.warn(...args);
      reportHostLog("warn", args);
    };
    console.error = (...args: unknown[]) => {
      rawConsole.error(...args);
      // Electron 会把 Node warning 先走 console.error，而 process warning listener 随后还会
      // 结构化记录 warn；若这里继续上报，就会为同一个 warning 留下一条 error 和一条 warn。
      if (!shouldReportHostConsoleError(args)) {
        return;
      }
      reportHostLog("error", args);
    };
  }

  function handleFeedbackLogArchiveResult(msg: {
    requestId: string;
    ok: boolean;
    path?: string;
    size?: number;
    error?: string;
  }): void {
    const pending = pendingFeedbackLogArchiveRequests.get(msg.requestId);
    if (!pending) {
      return;
    }
    pendingFeedbackLogArchiveRequests.delete(msg.requestId);
    if (pending.timeoutTimer) clearTimeout(pending.timeoutTimer);
    if (msg.ok && msg.path && typeof msg.size === "number") {
      pending.onProgress?.({ processedBytes: msg.size, totalBytes: msg.size });
      pending.resolve({ path: msg.path, size: msg.size });
      return;
    }
    pending.reject(new Error(msg.error ?? "反馈日志归档创建失败"));
  }

  function handleLocalMediaPreviewPathAuthorizeResult(msg: {
    requestId: string;
    ok: boolean;
    path?: string;
    error?: string;
  }): void {
    const pending = pendingLocalMediaPreviewPathAuthorizations.get(msg.requestId);
    if (!pending) return;
    pendingLocalMediaPreviewPathAuthorizations.delete(msg.requestId);
    if (pending.timeoutTimer) clearTimeout(pending.timeoutTimer);
    if (msg.ok && msg.path) {
      logger.info("local media preview path authorization OK");
      pending.resolve(msg.path);
    } else {
      pending.reject(new Error(msg.error ?? "本地视频预览路径授权失败"));
    }
  }

  return {
    logger,
    logRpc,
    remoteConnectionProgressContext,
    hostRemoteMediaRequestLimiter,
    remoteMediaRangePreviewEnabled,
    disposePendingHostIpcRequests,
    authorizeLocalMediaPreviewPath,
    createFullFeedbackLogArchiveViaMain,
    browserControlMainBridge,
    installConsoleOverrides,
    handleFeedbackLogArchiveResult,
    handleLocalMediaPreviewPathAuthorizeResult,
  };
}
