import { callBrokerMethod, mintBrokerSocketPath } from "@nibi/cua/broker";
import type { IDisposable } from "@nibi/rpc";
import {
  collectServiceMemoryDiagnostics,
  INibiAgentService,
  type ServiceCollection,
} from "@nibi/services";
import type { createLocalServices } from "@nibi/services/node";
import { HostResponseTypes } from "@nibi/shared";
import {
  cuaActivityEventFromSnapshot,
  cuaActivityKey,
  type CuaHelperActivitySnapshot,
} from "../cuaActivitySnapshot.js";
import { createHostResourceUsageResponder } from "../hostResourceUsage.js";
import { startHostSelfResourceTelemetry } from "../hostSelfResourceTelemetry.js";
import { registerHostServiceResourceTelemetry } from "../hostServiceResourceTelemetry.js";
import type { HostLogger } from "./types.js";

type LocalServicesOptions = NonNullable<Parameters<typeof createLocalServices>[0]>;

export interface CuaAndRuntimeTelemetry {
  hostSelfResourceTelemetry: ReturnType<typeof startHostSelfResourceTelemetry>;
  runtimeProcessLifecycleReporter: NonNullable<LocalServicesOptions["processLifecycleReporter"]>;
  runtimeTaskReporter: NonNullable<LocalServicesOptions["taskRuntimeReporter"]>;
  quitBlockerReporter: NonNullable<LocalServicesOptions["quitBlockerReporter"]>;
  cuaOperationStateReporter: NonNullable<LocalServicesOptions["cuaOperationStateReporter"]>;
  cuaActivityReporter: NonNullable<LocalServicesOptions["cuaActivityReporter"]>;
  stopCuaActivityPolling: () => void;
  wireLocalResourceTelemetry: (services: ServiceCollection) => void;
  disposeLocalResourceTelemetry: () => void;
  hostResourceUsageResponder: ReturnType<typeof createHostResourceUsageResponder>;
  reportHostRunningTaskCount: () => void;
  incrementUntrackedPromptRpcCount: () => void;
  decrementUntrackedPromptRpcCount: () => void;
}

export function createCuaAndRuntimeTelemetry(deps: {
  parentPort: Electron.ParentPort | undefined;
  logger: HostLogger;
  getHasDisposed: () => boolean;
  getActiveServices: () => ServiceCollection | null;
  getTotalRunningTaskCount: () => number;
}): CuaAndRuntimeTelemetry {
  const { parentPort, logger } = deps;

  // Host 进程自身的 60 秒采样：一次读数两个出口——门控后写本地
  // `[memory]` 行，同一次读数换算成 HostResourceSample 经 parentPort 送 main 作 heap 来源。
  // services 计数器由各 service 工厂自注册。
  const hostSelfResourceTelemetry = startHostSelfResourceTelemetry({
    logger,
    collectCounters: collectServiceMemoryDiagnostics,
    postMessage: parentPort ? (message) => parentPort.postMessage(message) : undefined,
  });

  const runtimeProcessLifecycleReporter: NonNullable<
    LocalServicesOptions["processLifecycleReporter"]
  > = {
    onSpawn(event) {
      if (!parentPort) return;
      parentPort.postMessage({ type: HostResponseTypes.AgentProcessSpawned, ...event });
    },
    onReady(event) {
      if (!parentPort) return;
      parentPort.postMessage({ type: HostResponseTypes.AgentProcessReady, ...event });
    },
    onExit(event) {
      if (!parentPort) return;
      parentPort.postMessage({
        type: HostResponseTypes.AgentProcessExited,
        ...event,
        signal: event.signal ?? null,
      });
    },
    onError(event) {
      if (!parentPort) return;
      parentPort.postMessage({ type: HostResponseTypes.AgentProcessError, ...event });
    },
    onException(event) {
      parentPort?.postMessage({ type: HostResponseTypes.AgentProcessException, ...event });
    },
  };

  const runtimeTaskReporter: NonNullable<LocalServicesOptions["taskRuntimeReporter"]> = {
    onRunningTaskCountChanged(event) {
      if (!parentPort) return;
      parentPort.postMessage({
        type: HostResponseTypes.AgentRunningTaskCountChanged,
        runningTaskCount: event.runningTaskCount,
      });
    },
  };

  // 上游 3.18.2 的 HostQuitBlocker：只上报「正在创建受管 worktree」的完整集合。
  // Main 用该事实决定退出确认；空数组表示该 Host 已无阻塞，Host 退出时 Main 也会清掉条目。
  const quitBlockerReporter: NonNullable<LocalServicesOptions["quitBlockerReporter"]> = {
    onQuitBlockersChanged(blockers) {
      if (!parentPort) return;
      parentPort.postMessage({ type: HostResponseTypes.QuitBlockersChanged, blockers });
    },
  };

  /**
   * 自拉 CUA Helper 的活动轮询（Windows）。
   *
   * 自拉的 Helper 由 node-repl 通过 `ensureBrokerAvailable` fork，父进程是 node-repl；
   * Helper 的 `cua_activity` child IPC 发给 node-repl，Host 的 `onCuaActivity` 收不到
   * （2026-11-26 真机：CUA 动作成功，但顶部横幅和光标浮层不显示）。这里从稳定命名管道
   * 轮询 `helper_activity`，把活动送到 main；不依赖 Helper 是谁 fork 的。
   *
   * 成本：每 250ms 一次本机命名管道调用；Helper 不在时连接失败直接跳过（静默）。
   */
  function startCuaActivityPolling(): () => void {
    if (process.platform !== "win32") return () => {};
    let socketPath: string;
    try {
      socketPath = mintBrokerSocketPath({ env: process.env });
    } catch {
      return () => {};
    }
    if (!socketPath) return () => {};
    const MIN_POLL_INTERVAL_MS = 250;
    const MAX_POLL_INTERVAL_MS = 5_000;
    let delayMs = MIN_POLL_INTERVAL_MS;
    let lastKey = "";
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const scheduleNext = (waitMs: number) => {
      if (stopped) return;
      timer = setTimeout(() => {
        void pollOnce();
      }, waitMs);
      timer.unref?.();
    };

    const pollOnce = async () => {
      if (stopped) return;
      try {
        const snapshot = (await callBrokerMethod({
          socketPath,
          method: "helper_activity",
          params: null,
          timeoutMs: 800,
        })) as CuaHelperActivitySnapshot | null;
        delayMs = MIN_POLL_INTERVAL_MS;
        const event = cuaActivityEventFromSnapshot(snapshot);
        const key = cuaActivityKey(event);
        if (key !== lastKey) {
          lastKey = key;
          cuaActivityReporter.onActivity(event);
        }
      } catch {
        // Helper 未运行或不可用时指数退避（250ms -> 5s），避免空转刷命名管道。
        lastKey = "";
        delayMs = Math.min(delayMs * 2, MAX_POLL_INTERVAL_MS);
      }
      scheduleNext(delayMs);
    };

    scheduleNext(MIN_POLL_INTERVAL_MS);
    return () => {
      stopped = true;
      if (timer !== undefined) {
        clearTimeout(timer);
        timer = undefined;
      }
    };
  }

  // Host 进程退出时通过 stopCuaActivityPolling 显式收口；空闲期不盲轮询命名管道，首次 CUA 活动时懒启动。
  let stopCuaActivityPollingFn: (() => void) | null = null;
  function ensureCuaActivityPollingStarted(): void {
    if (stopCuaActivityPollingFn || deps.getHasDisposed()) {
      return;
    }
    stopCuaActivityPollingFn = startCuaActivityPolling();
  }
  function stopCuaActivityPolling(): void {
    stopCuaActivityPollingFn?.();
    stopCuaActivityPollingFn = null;
  }

  const cuaOperationStateReporter: NonNullable<LocalServicesOptions["cuaOperationStateReporter"]> =
    {
      onStateChanged(event) {
        ensureCuaActivityPollingStarted();
        if (!parentPort) return;
        parentPort.postMessage({ type: HostResponseTypes.CuaOperationState, ...event });
      },
    };

  const cuaActivityReporter: NonNullable<LocalServicesOptions["cuaActivityReporter"]> = {
    onActivity(event) {
      ensureCuaActivityPollingStarted();
      if (!parentPort) return;
      parentPort.postMessage({ type: HostResponseTypes.CuaActivity, ...event });
    },
  };

  /** 本地 host services 的资源遥测订阅；远端连接的订阅由各自的 connection handle 持有。 */
  let activeLocalResourceTelemetry: IDisposable | null = null;
  function wireLocalResourceTelemetry(services: ServiceCollection): void {
    activeLocalResourceTelemetry?.dispose();
    activeLocalResourceTelemetry = registerHostServiceResourceTelemetry({
      services,
      postMessage: (message) => parentPort?.postMessage(message),
      runtimeSurface: "local",
      onError: (error) => logger.warn("local resource telemetry subscription failed", error),
    });
  }

  function disposeLocalResourceTelemetry(): void {
    try {
      activeLocalResourceTelemetry?.dispose();
    } catch {
      // 资源遥测释放失败不能阻塞 Host 的既有 shutdown barrier。
    } finally {
      activeLocalResourceTelemetry = null;
    }
  }

  // 资源管理器采样只在 main 请求时执行一次，Host 不维护任何周期定时器。
  const hostResourceUsageResponder = createHostResourceUsageResponder({
    getAgentService: () => deps.getActiveServices()?.getOptional(INibiAgentService),
    postMessage: (message) => parentPort?.postMessage(message),
  });

  let untrackedPromptRpcCount = 0;
  function reportHostRunningTaskCount(): void {
    runtimeTaskReporter.onRunningTaskCountChanged({
      runningTaskCount: deps.getTotalRunningTaskCount() + untrackedPromptRpcCount,
    });
  }
  function incrementUntrackedPromptRpcCount(): void {
    untrackedPromptRpcCount += 1;
    reportHostRunningTaskCount();
  }
  function decrementUntrackedPromptRpcCount(): void {
    untrackedPromptRpcCount = Math.max(0, untrackedPromptRpcCount - 1);
    reportHostRunningTaskCount();
  }

  return {
    hostSelfResourceTelemetry,
    runtimeProcessLifecycleReporter,
    runtimeTaskReporter,
    quitBlockerReporter,
    cuaOperationStateReporter,
    cuaActivityReporter,
    stopCuaActivityPolling,
    wireLocalResourceTelemetry,
    disposeLocalResourceTelemetry,
    hostResourceUsageResponder,
    reportHostRunningTaskCount,
    incrementUntrackedPromptRpcCount,
    decrementUntrackedPromptRpcCount,
  };
}
