import { describe, expect, it } from "vitest";
import { isServerHealthy } from "./contract.example.js";
import { createStoppedServerStatus } from "./contracts.js";
import { nibiServerCliModule } from "./module.js";

describe("nibi-server-cli contract", () => {
  it("declares rpc, services, and shared dependencies", () => {
    expect(nibiServerCliModule.id).toBe("nibi-server-cli");
    expect(nibiServerCliModule.requires).toEqual(["rpc", "services", "shared"]);
  });

  it("reports healthy only when supervisor state is ready", async () => {
    const stopped = createStoppedServerStatus("0.0.0");
    expect(
      await isServerHealthy({
        readStatus: async () => stopped,
        sendControl: async () => ({ id: "1", ok: true }),
      }),
    ).toBe(false);
    expect(
      await isServerHealthy({
        readStatus: async () => ({ ...stopped, state: "ready" }),
        sendControl: async () => ({ id: "2", ok: true }),
      }),
    ).toBe(true);
  });
});
