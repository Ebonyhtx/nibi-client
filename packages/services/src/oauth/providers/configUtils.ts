import {
  NIBI_VERSION,
  buildRuntimeNibiApiUrl,
  buildRuntimeNibiEndpointUrls,
} from "@nibi/shared";

const DESKTOP_OAUTH_CALLBACK_URI = "nibi://oauth/callback";

export function readEnv(
  env: Record<string, string | undefined>,
  key: string,
): string | undefined {
  const value = env[key];
  if (!value) {
    return undefined;
  }

  const trimmed = value.trim();
  return trimmed === "" ? undefined : trimmed;
}

export function readBoolean(
  env: Record<string, string | undefined>,
  key: string,
  fallback: boolean,
): boolean {
  const raw = readEnv(env, key);
  if (raw == null) {
    return fallback;
  }

  return raw !== "0" && raw.toLowerCase() !== "false";
}

export function buildNibiApiUrlFromEnv(
  env: Record<string, string | undefined>,
  path: string,
): string {
  return buildRuntimeNibiApiUrl(env, path);
}

export function buildDesktopOAuthRedirectUriFromEnv(
  env: Record<string, string | undefined>,
): string {
  const origin = buildRuntimeNibiEndpointUrls(env).origin;
  if (!origin) {
    return "";
  }
  const url = new URL("/app/oauth/login", origin);
  url.searchParams.set("redirect", DESKTOP_OAUTH_CALLBACK_URI);
  url.searchParams.set("app_version", NIBI_VERSION);
  return url.toString();
}
