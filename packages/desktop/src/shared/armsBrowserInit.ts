import type { NibiRuntimeEnv } from "@nibi/shared";

/** Route B pure-browser stub: third-party ARMS RUM is completely disabled. */
export function initArmsBrowserRumOnce(_runtimeEnv: NibiRuntimeEnv): boolean {
  return false;
}

/** Route B pure-browser stub: no-op. */
export function scheduleArmsBrowserRumInit(_runtimeEnv: NibiRuntimeEnv, _maxAttempts = 0): void {}
