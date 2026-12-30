import { isLoopbackHostname, normalizeNibiEndpointOrigin } from "./nibiEndpoint.js";

/**
 * Decentralized Route B: no built-in centralized OIDC / hosted auth origin.
 * Self-hosted operators may configure NIBI_AUTH_ORIGIN via environment variables.
 */
export const NIBI_AUTH_ORIGIN = "";
export const NIBI_OIDC_PROJECT_ID = "";
export const NIBI_DESKTOP_OIDC_CLIENT_ID = "";
export const NIBI_TUI_OIDC_CLIENT_ID = "";
export const NIBI_WEB_OIDC_CLIENT_ID = "";
export const NIBI_OIDC_SCOPE = "openid profile email offline_access";

export function resolveNibiAuthOrigin(env: Record<string, string | undefined> = {}): string {
  const configured = env.NIBI_AUTH_ORIGIN?.trim();
  return (configured || NIBI_AUTH_ORIGIN).replace(/\/+$/u, "");
}

export function resolveTrustedNibiAuthOrigins(
  env: Record<string, string | undefined> = {},
): string[] {
  const origins = new Set<string>();
  const resolved = resolveNibiAuthOrigin(env);
  if (resolved) {
    try {
      origins.add(normalizeNibiEndpointOrigin(resolved));
    } catch {
      // ignore invalid override
    }
  }
  const authorizeUrl = env.NIBI_OAUTH_AUTHORIZE_URL?.trim();
  if (authorizeUrl) {
    try {
      origins.add(normalizeNibiEndpointOrigin(authorizeUrl));
    } catch {
      // ignore invalid override
    }
  }
  return [...origins];
}

export function resolveTrustedNibiAuthUrlPatterns(
  env: Record<string, string | undefined> = {},
): string[] {
  return resolveTrustedNibiAuthOrigins(env).map((origin) => `${origin}/*`);
}

export function isTrustedNibiAuthWebviewUrl(
  value: string | null | undefined,
  options?: {
    env?: Record<string, string | undefined>;
    e2eStoreBridgeEnabled?: boolean;
  },
): boolean {
  if (!value) return false;
  try {
    const parsed = new URL(value);
    const origin = normalizeNibiEndpointOrigin(parsed.origin);
    if (resolveTrustedNibiAuthOrigins(options?.env).includes(origin)) {
      return true;
    }
    return options?.e2eStoreBridgeEnabled === true && isLoopbackHostname(parsed.hostname);
  } catch {
    return false;
  }
}
