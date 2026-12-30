import { describe, expect, it } from "vitest";
import { describeActiveSelection } from "./contract.example.js";
import { providerModule } from "./module.js";
import type { ProviderRegistryView } from "./registry.js";

describe("provider contract", () => {
  it("declares only shared as its upstream module dependency", () => {
    expect(providerModule.id).toBe("provider");
    expect(providerModule.requires).toEqual(["shared"]);
  });

  it("checks model enablement before reporting active selection", () => {
    const emptyView = {} as ProviderRegistryView;
    const label = describeActiveSelection({
      getView: () => emptyView,
      getSelection: () => ({ providerId: "openai", modelId: "gpt-5" }),
      listProviderRules: () => [],
      getProviderConfig: () => undefined,
      isModelEnabled: () => true,
    });
    expect(label).toBe("openai/gpt-5");
  });
});
