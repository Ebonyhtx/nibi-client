import { requiresProviderRegistryRefresh, supportsLegacyRemoteTaskAllowlist } from "./contract.js";

const remoteAllowlist = supportsLegacyRemoteTaskAllowlist("remote:ssh:dev");
const refreshesRegistry = requiresProviderRegistryRefresh("sendText");

export const exampleUsage = {
  remoteAllowlist,
  refreshesRegistry,
};
