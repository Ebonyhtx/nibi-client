import { describe, expect, it } from "vitest";
import { createBrowserGuestRuntime, sanitizeBrowserMetaUrl } from "./contract.js";
import { desktopBrowserGuestModule } from "./module.js";

describe("desktop-browser-guest contract", () => {
  it("exposes manifest identity, sanitized meta helper, and runtime diagnostics", () => {
    expect(desktopBrowserGuestModule.id).toBe("desktop-browser-guest");
    expect(sanitizeBrowserMetaUrl("https://user:secret@example.com/path?token=1#frag")).toBe(
      "https://example.com/path",
    );
    const runtime = createBrowserGuestRuntime({
      attachTimeoutMs: 1_000,
      residencyOptions: {},
      cdpIdleReleaseMs: 1_500,
    });
    expect(runtime.collectMemoryDiagnostics()).toEqual({ tabs: 0, closedTabIds: 0 });
    runtime.disposeAll();
  });
});
