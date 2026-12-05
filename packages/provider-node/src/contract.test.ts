import { describe, expect, it } from "vitest";
import { providerNodeModule } from "./module.js";
import { defaultNodeModelSelectionFactory } from "./contract.example.js";

describe("provider-node contract", () => {
  it("declares provider and shared dependencies", () => {
    expect(providerNodeModule.id).toBe("provider-node");
    expect(providerNodeModule.requires).toEqual(["provider", "shared"]);
  });

  it("exposes Node model selection facade factory", () => {
    expect(typeof defaultNodeModelSelectionFactory.createFacade).toBe("function");
  });
});
