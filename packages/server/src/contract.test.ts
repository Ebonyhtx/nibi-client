import { describe, expect, it, vi } from "vitest";
import type { RemoteTarget } from "@nibi/shared";
import { checkRemoteTargetInstalled } from "./contract.example.js";
import { serverModule } from "./module.js";
import type { IRemoteBackend } from "./remote/backend.js";

describe("server contract", () => {
  it("declares rpc, services, and shared dependencies", () => {
    expect(serverModule.id).toBe("server");
    expect(serverModule.requires).toEqual(["rpc", "services", "shared"]);
  });

  it("reports installation state via ServerRemoteTransportPort", async () => {
    const target = {
      kind: "ssh",
      host: "example.internal",
      user: "dev",
    } as unknown as RemoteTarget;
    const probeTarget = vi.fn(async () => ({
      platform: "linux",
      arch: "x64",
      installed: true,
    }));
    const installed = await checkRemoteTargetInstalled(
      {
        createBackend: async () => ({}) as IRemoteBackend,
        probeTarget,
      },
      target,
    );
    expect(installed).toBe(true);
    expect(probeTarget).toHaveBeenCalledWith(target, {});
  });
});
