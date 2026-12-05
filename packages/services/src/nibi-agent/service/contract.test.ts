import { describe, expect, it } from "vitest";
import { servicesNibiAgentModule } from "./module.js";
import { requiresProviderRegistryRefresh, supportsLegacyRemoteTaskAllowlist } from "./contract.js";

describe("services-nibi-agent contract", () => {
  it("keeps manifest identity and pure protocol routing helpers stable", () => {
    expect(servicesNibiAgentModule.id).toBe("services-nibi-agent");
    expect(supportsLegacyRemoteTaskAllowlist("remote:ssh:host")).toBe(true);
    expect(supportsLegacyRemoteTaskAllowlist("remote:wsl:Ubuntu")).toBe(true);
    expect(supportsLegacyRemoteTaskAllowlist("local")).toBe(false);
    expect(requiresProviderRegistryRefresh("sendText")).toBe(true);
    expect(requiresProviderRegistryRefresh("unknown")).toBe(false);
  });
});
