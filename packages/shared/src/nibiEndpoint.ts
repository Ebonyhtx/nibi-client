import type { NibiEnv } from "./env.js";

/** Decentralized Route B: no built-in centralized endpoint origins. */
export const DEFAULT_NIBI_ENDPOINT_ORIGIN = "";
export const UPSTREAM_NIBI_ENDPOINT_ORIGIN = "https://zcode.z.ai";
export const TEST_NIBI_ENDPOINT_ORIGIN = "";
export const DEFAULT_NIBI_WEB_ORIGIN = "";
export const NIBI_WEB_ORIGIN_ALIASES: readonly string[] = [];
export const NIBI_MEMBERSHIP_LOCAL_WEBVIEW_ORIGINS: readonly string[] = [];
export const DEFAULT_BIGMODEL_API_ORIGIN = "https://bigmodel.cn";
export const TEST_BIGMODEL_API_ORIGIN = "https://bigmodel.cn";
export const DEFAULT_ZAI_BUSINESS_BASE_URL = "https://api.z.ai";
export const TEST_ZAI_BUSINESS_BASE_URL = "https://api.z.ai";
export const DEFAULT_WEB_REMOTE_CONTROL_RELAY_WS_URL = "";
export const WEB_REMOTE_CONTROL_V4_MIN_APP_VERSION = "3.4.0";

export interface BuildNibiEndpointUrlsOptions {
  appVersion?: string;
}

function isWebRemoteControlV4AppVersion(appVersion: string | undefined): boolean {
  if (!appVersion) {
    return false;
  }

  const normalizedVersion = appVersion.trim().replace(/^v/i, "");
  const match = normalizedVersion.match(
    /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([^+]+))?(?:\+(.+))?$/,
  );
  if (!match) {
    return false;
  }

  const prereleaseIdentifiers = match[4]?.split(".");
  const hasValidPrerelease =
    prereleaseIdentifiers === undefined ||
    prereleaseIdentifiers.every(
      (identifier) =>
        /^[0-9A-Za-z-]+$/.test(identifier) &&
        (!/^\d+$/.test(identifier) || /^(0|[1-9]\d*)$/.test(identifier)),
    );
  const buildIdentifiers = match[5]?.split(".");
  const hasValidBuild =
    buildIdentifiers === undefined ||
    buildIdentifiers.every((identifier) => /^[0-9A-Za-z-]+$/.test(identifier));
  if (!hasValidPrerelease || !hasValidBuild) {
    return false;
  }

  const versionParts = [Number(match[1]), Number(match[2]), Number(match[3])];
  const floorParts = WEB_REMOTE_CONTROL_V4_MIN_APP_VERSION.split(".").map(Number);
  for (let index = 0; index < floorParts.length; index += 1) {
    if (versionParts[index]! !== floorParts[index]!) {
      return versionParts[index]! > floorParts[index]!;
    }
  }

  return prereleaseIdentifiers === undefined;
}

export interface NibiEndpointUrls {
  origin: string;
  apiBaseUrl: string;
  remoteUrl: string;
  webRemoteCallbackUrl: string;
  webShareCallbackUrl: string;
  relayWsUrl: string;
}

export interface RuntimeNibiEndpointEnv {
  [key: string]: string | undefined;
  NIBI_ENV?: string;
  NIBI_BASE_URL?: string;
  NIBI_ENDPOINT_ORIGIN?: string;
  NIBI_TEST_BASE_URL?: string;
  NIBI_PRODUCTION_BASE_URL?: string;
}

export interface RuntimeBigModelApiEnv {
  [key: string]: string | undefined;
  NIBI_ENV?: string;
  BIGMODEL_API_BASE_URL?: string;
  BIGMODEL_TEST_API_BASE_URL?: string;
  BIGMODEL_PRODUCTION_API_BASE_URL?: string;
}

export interface RuntimeZaiEndpointEnv {
  [key: string]: string | undefined;
  NIBI_ENV?: string;
  ZAI_BUSINESS_BASE_URL?: string;
  ZAI_TEST_BUSINESS_BASE_URL?: string;
  ZAI_PRODUCTION_BUSINESS_BASE_URL?: string;
}

export interface RuntimeProductEndpointEnv
  extends RuntimeNibiEndpointEnv, RuntimeBigModelApiEnv, RuntimeZaiEndpointEnv {}

export interface RuntimeProductEndpointConfig {
  nibiEnv: NibiEnv;
  nibiEndpointOrigin: string;
  nibiEndpointUrls: NibiEndpointUrls;
  zaiBusinessBaseUrl: string;
  bigModelApiOrigin: string;
}

function readRuntimeEnvValue(
  env: Record<string, string | undefined>,
  key: string,
): string | undefined {
  const value = env[key]?.trim();
  return value ? value : undefined;
}

function readRuntimeNibiEnvScopedValue(
  env: Record<string, string | undefined>,
  nibiEnv: NibiEnv,
  testKey: string,
  productionKey: string,
): string | undefined {
  return readRuntimeEnvValue(env, nibiEnv === "production" ? productionKey : testKey);
}

export function normalizeNibiEndpointOrigin(value: string): string {
  const trimmed = value.trim();
  if (!trimmed) {
    throw new Error("NIBI endpoint origin is empty");
  }

  const parsed = new URL(trimmed);
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    throw new Error("NIBI endpoint origin must use http or https");
  }
  return parsed.origin;
}

export function isLoopbackHostname(hostname: string): boolean {
  return hostname === "localhost" || hostname === "127.0.0.1" || hostname === "::1";
}

export function isTrustedNibiWebviewOrigin(
  value: string | null | undefined,
  options?: {
    e2eStoreBridgeEnabled?: boolean;
  },
): boolean {
  if (!value) return false;
  try {
    const origin = normalizeNibiEndpointOrigin(value);
    const parsed = new URL(origin);
    return options?.e2eStoreBridgeEnabled === true && isLoopbackHostname(parsed.hostname);
  } catch {
    return false;
  }
}

export function isTrustedNibiMembershipWebviewUrl(
  _value: string | null | undefined,
  _options?: {
    e2eStoreBridgeEnabled?: boolean;
  },
): boolean {
  return false;
}

export function resolveNibiEndpointOrigin(options?: {
  env?: NibiEnv;
  envBaseOrigin?: string | null;
  overrideOrigin?: string | null;
}): string {
  const env = options?.env ?? "test";
  const envBaseOrigin = options?.envBaseOrigin?.trim();
  if (env === "production") {
    return envBaseOrigin ? normalizeNibiEndpointOrigin(envBaseOrigin) : "";
  }

  const overrideOrigin = options?.overrideOrigin?.trim();
  if (overrideOrigin) {
    return normalizeNibiEndpointOrigin(overrideOrigin);
  }

  return envBaseOrigin ? normalizeNibiEndpointOrigin(envBaseOrigin) : "";
}

export function resolveRuntimeNibiEnv(env: RuntimeNibiEndpointEnv = {}): NibiEnv {
  return env.NIBI_ENV?.trim().toLowerCase() === "test" ? "test" : "production";
}

export function resolveRuntimeNibiEndpointOrigin(
  env: RuntimeNibiEndpointEnv = {},
  options?: { overrideOrigin?: string | null },
): string {
  const nibiEnv = resolveRuntimeNibiEnv(env);
  const scopedBaseOrigin =
    nibiEnv === "production"
      ? readRuntimeEnvValue(env, "NIBI_PRODUCTION_BASE_URL")
      : readRuntimeEnvValue(env, "NIBI_TEST_BASE_URL");

  return resolveNibiEndpointOrigin({
    env: nibiEnv,
    envBaseOrigin:
      readRuntimeEnvValue(env, "NIBI_BASE_URL") ??
      readRuntimeEnvValue(env, "NIBI_ENDPOINT_ORIGIN") ??
      scopedBaseOrigin,
    overrideOrigin: options?.overrideOrigin,
  });
}

export function buildRuntimeNibiEndpointUrls(env: RuntimeNibiEndpointEnv = {}): NibiEndpointUrls {
  return buildNibiEndpointUrls(resolveRuntimeNibiEndpointOrigin(env));
}

export function buildRuntimeNibiApiUrl(env: RuntimeNibiEndpointEnv = {}, path: string): string {
  const origin = resolveRuntimeNibiEndpointOrigin(env);
  if (!origin) return "";
  const normalizedPath = path.startsWith("/") ? path : `/${path}`;
  return `${origin}${normalizedPath}`;
}

export function resolveWebRemoteControlRelayWsUrl(options?: {
  endpointOrigin?: string | null | undefined;
  overrideUrl?: string | null | undefined;
}): string {
  const overrideUrl = options?.overrideUrl?.trim();
  if (overrideUrl) {
    return overrideUrl;
  }

  const endpointOrigin = options?.endpointOrigin?.trim();
  if (!endpointOrigin) {
    return "";
  }

  const origin = new URL(normalizeNibiEndpointOrigin(endpointOrigin));
  origin.protocol = origin.protocol === "https:" ? "wss:" : "ws:";
  origin.pathname = "/api/v1/remote/ws2";
  return origin.toString();
}

export function resolveBigModelApiOrigin(env: RuntimeBigModelApiEnv = {}): string {
  const nibiEnv = resolveRuntimeNibiEnv(env);
  const scopedBaseOrigin =
    nibiEnv === "production"
      ? readRuntimeEnvValue(env, "BIGMODEL_PRODUCTION_API_BASE_URL")
      : readRuntimeEnvValue(env, "BIGMODEL_TEST_API_BASE_URL");
  const fallbackOrigin =
    nibiEnv === "production" ? DEFAULT_BIGMODEL_API_ORIGIN : TEST_BIGMODEL_API_ORIGIN;

  return normalizeNibiEndpointOrigin(
    readRuntimeEnvValue(env, "BIGMODEL_API_BASE_URL") ?? scopedBaseOrigin ?? fallbackOrigin,
  );
}

export function buildBigModelApiUrl(env: RuntimeBigModelApiEnv = {}, path: string): string {
  const normalizedPath = path.startsWith("/") ? path : `/${path}`;
  return `${resolveBigModelApiOrigin(env)}${normalizedPath}`;
}

export function resolveZaiBusinessBaseUrl(env: RuntimeZaiEndpointEnv = {}): string {
  const nibiEnv = resolveRuntimeNibiEnv(env);
  const scopedOrigin = readRuntimeNibiEnvScopedValue(
    env,
    nibiEnv,
    "ZAI_TEST_BUSINESS_BASE_URL",
    "ZAI_PRODUCTION_BUSINESS_BASE_URL",
  );
  const fallbackOrigin =
    nibiEnv === "production" ? DEFAULT_ZAI_BUSINESS_BASE_URL : TEST_ZAI_BUSINESS_BASE_URL;

  return normalizeNibiEndpointOrigin(
    readRuntimeEnvValue(env, "ZAI_BUSINESS_BASE_URL") ?? scopedOrigin ?? fallbackOrigin,
  );
}

export function buildRuntimeZaiBusinessUrl(env: RuntimeZaiEndpointEnv = {}, path: string): string {
  const normalizedPath = path.startsWith("/") ? path : `/${path}`;
  return `${resolveZaiBusinessBaseUrl(env)}${normalizedPath}`;
}

export function resolveRuntimeProductEndpointConfig(
  env: RuntimeProductEndpointEnv = {},
): RuntimeProductEndpointConfig {
  const nibiEnv = resolveRuntimeNibiEnv(env);
  const nibiEndpointOrigin = resolveRuntimeNibiEndpointOrigin(env);

  return {
    nibiEnv,
    nibiEndpointOrigin,
    nibiEndpointUrls: buildNibiEndpointUrls(nibiEndpointOrigin),
    zaiBusinessBaseUrl: resolveZaiBusinessBaseUrl(env),
    bigModelApiOrigin: resolveBigModelApiOrigin(env),
  };
}

export function buildNibiEndpointUrls(
  origin: string,
  options: BuildNibiEndpointUrlsOptions = {},
): NibiEndpointUrls {
  if (!origin.trim()) {
    return {
      origin: "",
      apiBaseUrl: "",
      remoteUrl: "",
      webRemoteCallbackUrl: "",
      webShareCallbackUrl: "",
      relayWsUrl: "",
    };
  }
  const normalizedOrigin = normalizeNibiEndpointOrigin(origin);
  const parsed = new URL(normalizedOrigin);
  const wsProtocol = parsed.protocol === "https:" ? "wss:" : "ws:";
  const wsOrigin = `${wsProtocol}//${parsed.host}`;
  const remoteVersion = isWebRemoteControlV4AppVersion(options.appVersion) ? "v4" : "v3";

  return {
    origin: normalizedOrigin,
    apiBaseUrl: `${normalizedOrigin}/api/v1`,
    remoteUrl: `${normalizedOrigin}/remote/${remoteVersion}`,
    webRemoteCallbackUrl: `${normalizedOrigin}/remote/v4`,
    webShareCallbackUrl: `${normalizedOrigin}/cn/share/callback`,
    relayWsUrl: `${wsOrigin}/api/v1/remote/ws2`,
  };
}

export function rewriteNibiEndpointUrl(input: string | URL, endpointOrigin: string): string | URL {
  if (!endpointOrigin.trim()) {
    return input;
  }
  const originalUrl = typeof input === "string" ? input : input.toString();
  let parsed: URL;
  try {
    parsed = new URL(originalUrl);
  } catch {
    return input;
  }
  if (parsed.origin !== UPSTREAM_NIBI_ENDPOINT_ORIGIN) {
    return input;
  }

  const targetOrigin = normalizeNibiEndpointOrigin(endpointOrigin);
  if (targetOrigin === parsed.origin) {
    return input;
  }

  const target = new URL(targetOrigin);
  target.pathname = parsed.pathname;
  target.search = parsed.search;
  target.hash = parsed.hash;
  return target.toString();
}

export function migrateLegacyNibiUrl(input: string): string {
  return input;
}
