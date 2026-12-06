import { describe, expect, it, vi } from "vitest";

import {
  attachRendererWindowNavigationGuards,
  attachStrictInlineWindowGuards,
  isAllowedRendererNavigationUrl,
} from "./index.js";
import { desktopWindowNavigationGuardsModule } from "./module.js";

describe("desktop-window-navigation-guards contract", () => {
  it("declares its module manifest", () => {
    expect(desktopWindowNavigationGuardsModule.id).toBe("desktop-window-navigation-guards");
    expect(desktopWindowNavigationGuardsModule.requires).toEqual([]);
  });

  it("allows only about:blank, dev-origin HTTP(S), and local renderer file URLs", () => {
    const options = {
      isPackaged: false,
      devRendererUrl: "http://127.0.0.1:5173/index.html",
      mainRendererDir:
        process.platform === "win32" ? "D:\\app\\out\\renderer" : "/app/out/renderer",
    };

    expect(isAllowedRendererNavigationUrl("about:blank", options)).toBe(true);
    expect(isAllowedRendererNavigationUrl("http://127.0.0.1:5173/settings", options)).toBe(true);
    expect(isAllowedRendererNavigationUrl("https://evil.example/", options)).toBe(false);
    expect(
      isAllowedRendererNavigationUrl(
        process.platform === "win32"
          ? "file:///D:/app/out/renderer/index.html"
          : "file:///app/out/renderer/index.html",
        options,
      ),
    ).toBe(true);
    expect(
      isAllowedRendererNavigationUrl(
        process.platform === "win32" ? "file:///D:/etc/passwd" : "file:///etc/passwd",
        options,
      ),
    ).toBe(false);
  });

  it("handles missing webContents gracefully and blocks disallowed window.open / navigations", () => {
    const warn = vi.fn();
    expect(() =>
      attachStrictInlineWindowGuards(undefined, { label: "test-inline", logger: { warn } }),
    ).not.toThrow();

    let openHandler: ((details: { url: string }) => { action: string }) | undefined;
    let navigateHandler: ((event: { preventDefault: () => void }, url: string) => void) | undefined;
    const mockWebContents = {
      setWindowOpenHandler: vi.fn((fn) => {
        openHandler = fn;
      }),
      on: vi.fn((event, fn) => {
        if (event === "will-navigate") navigateHandler = fn;
      }),
    };

    attachRendererWindowNavigationGuards(mockWebContents as never, {
      label: "main",
      isPackaged: true,
      mainRendererDir:
        process.platform === "win32" ? "D:\\app\\out\\renderer" : "/app/out/renderer",
      logger: { warn },
    });

    expect(openHandler?.({ url: "https://external.example" })).toEqual({ action: "deny" });
    const preventDefault = vi.fn();
    navigateHandler?.({ preventDefault }, "https://external.example");
    expect(preventDefault).toHaveBeenCalledTimes(1);
    expect(warn).toHaveBeenCalledTimes(2);
  });
});
