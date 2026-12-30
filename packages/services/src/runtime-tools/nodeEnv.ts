import { resolveNibiRuntimeEnv } from "@nibi/shared";

export type EffectiveNodeEnv = "development" | "production";

export function resolveEffectiveNodeEnv(
  env: Record<string, string | undefined> = {},
): EffectiveNodeEnv {
  const runtimeEnv = resolveNibiRuntimeEnv(env);
  return runtimeEnv === "development" ? "development" : "production";
}

export function isEffectiveDevelopmentNodeEnv(
  env: Record<string, string | undefined> = {},
): boolean {
  return resolveEffectiveNodeEnv(env) === "development";
}
