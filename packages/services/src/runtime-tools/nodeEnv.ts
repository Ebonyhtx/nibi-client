import { resolveNibiRuntimeEnv } from "@nibi/shared";

export type EffectiveNodeEnv = "development" | "production";

function readRuntimeProcessEnv(): Record<string, string | undefined> {
  const runtimeProcess = (
    globalThis as typeof globalThis & { process?: { env?: Record<string, string | undefined> } }
  ).process;
  return runtimeProcess?.env ?? {};
}

export function resolveEffectiveNodeEnv(
  env: Record<string, string | undefined> = readRuntimeProcessEnv(),
): EffectiveNodeEnv {
  const runtimeEnv = resolveNibiRuntimeEnv(env);
  return runtimeEnv === "development" ? "development" : "production";
}

export function isEffectiveDevelopmentNodeEnv(
  env: Record<string, string | undefined> = readRuntimeProcessEnv(),
): boolean {
  return resolveEffectiveNodeEnv(env) === "development";
}
