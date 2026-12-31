import type { OAuthProviderId } from "@nibi/shared";
import { createNibiProviderRuntimeConfig } from "./providers/nibiProviderConfig.js";

/** Provider 运行时配置（浏览器安全契约） */
export interface OAuthProviderRuntimeConfig {
  id: OAuthProviderId;
  displayName: string;
  enabled: boolean;
  order: number;
  authorizeUrl: string;
  tokenUrl: string;
  userinfoUrl: string;
  appId: string;
  redirectUri: string;
  businessLoginUrl?: string;
  appSecret?: string;
}

/** OAuth 全局运行时配置 */
export interface OAuthRuntimeConfig {
  providers: OAuthProviderRuntimeConfig[];
}

export function createOAuthRuntimeConfig(
  env: Record<string, string | undefined> = {},
): OAuthRuntimeConfig {
  return {
    providers: [createNibiProviderRuntimeConfig(env)],
  };
}
