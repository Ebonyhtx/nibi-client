import { describe, expect, it } from "vitest";
import { clientModule } from "./module.js";
import { webSocketClientConnector } from "./contract.example.js";

describe("client contract", () => {
  it("declares rpc, services, shared, and web-remote-relay dependencies", () => {
    expect(clientModule.id).toBe("client");
    expect(clientModule.requires).toEqual(["rpc", "services", "shared", "web-remote-relay"]);
  });

  it("provides disposable client transport connectors", () => {
    expect(typeof webSocketClientConnector.connect).toBe("function");
  });
});
