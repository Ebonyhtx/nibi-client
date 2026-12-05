/**
 * services-nibi-agent 对外契约：封装 Nibi Agent 运行时池、协议路由、V4 通道与生命周期子模块。
 */
export type {
  CreateNibiAgentServiceOptions,
  NibiAgentRuntimeDeps,
  NibiAgentServiceInstance,
} from "./index.js";
export { createNibiAgentServiceInstance, supportsLegacyRemoteTaskAllowlist } from "./index.js";
export { requiresProviderRegistryRefresh } from "./helpers.js";
