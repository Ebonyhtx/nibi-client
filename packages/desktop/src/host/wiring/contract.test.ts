import { describe, expect, it } from "vitest";
import {
  formatRemoteTargetForLog,
  initLocalRuntime,
  remoteConnectionHandleRuntime,
  cronRunRuntime,
} from "./contract.js";
import { hostWiringModule } from "./module.js";

describe("host-wiring contract", () => {
  it("keeps manifest identity and pure helper exports stable", () => {
    expect(hostWiringModule.id).toBe("host-wiring");
    expect(formatRemoteTargetForLog({ kind: "wsl", distro: "Ubuntu", user: "alice" })).toBe(
      "wsl:Ubuntu:alice",
    );
    expect(typeof cronRunRuntime.dispatchCronRun).toBe("function");
    expect(typeof remoteConnectionHandleRuntime.createWindowRemoteConnectionHandle).toBe(
      "function",
    );
    expect(typeof initLocalRuntime.handleInitLocalMessage).toBe("function");
  });
});
