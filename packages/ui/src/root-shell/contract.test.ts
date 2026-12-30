import { describe, expect, it } from "vitest";
import { uiRootShellModule } from "./module.js";
import * as rootShellContract from "./contract.js";

describe("ui-root-shell contract", () => {
  it("keeps manifest identity and expected exports", () => {
    expect(uiRootShellModule.id).toBe("ui-root-shell");
    expect(typeof rootShellContract.useRootTelemetryAndBridgeEffects).toBe("function");
    expect(typeof rootShellContract.useRootRuntimeSyncEffects).toBe("function");
    expect(typeof rootShellContract.useRootStartupAndAuthFlow).toBe("function");
    expect(typeof rootShellContract.useRootRemoteConnectionController).toBe("function");
    expect(typeof rootShellContract.RootDirectoryBrowserDialog).toBe("function");
    expect(typeof rootShellContract.RootModelSelectionErrorBanner).toBe("function");
    expect(typeof rootShellContract.RootRemoteConnectionDialogHost).toBe("function");
  });
});
