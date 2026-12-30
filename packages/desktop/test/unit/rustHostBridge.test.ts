// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { InternalChannels } from "@nibi/shared";

class FakeWebSocket {
  static OPEN = 1;
  static instances: FakeWebSocket[] = [];
  readyState = 0;
  sent: string[] = [];
  private listeners = new Map<string, Set<(event: unknown) => void>>();

  constructor(public readonly url: string) {
    FakeWebSocket.instances.push(this);
  }

  addEventListener(type: string, listener: (event: unknown) => void): void {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  send(data: string): void {
    this.sent.push(data);
  }

  emitOpen(): void {
    this.readyState = FakeWebSocket.OPEN;
    for (const fn of this.listeners.get("open") ?? []) fn({});
  }

  emitMessage(data: unknown): void {
    const payload = typeof data === "string" ? data : JSON.stringify(data);
    for (const fn of this.listeners.get("message") ?? []) fn({ data: payload });
  }
}

describe("rustHostBridge", () => {
  afterEach(() => {
    FakeWebSocket.instances = [];
    vi.restoreAllMocks();
    vi.resetModules();
  });

  it("populates window.nibi, forwards WS platform JSON-RPC, and registers snapshot driver", async () => {
    vi.stubGlobal("WebSocket", FakeWebSocket as unknown as typeof WebSocket);
    if (typeof globalThis.MessageChannel === "undefined") {
      class FakePort {
        peer?: FakePort;
        private listeners = new Map<string, Set<(event: MessageEvent) => void>>();
        start(): void {}
        close(): void {}
        addEventListener(type: string, listener: (event: MessageEvent) => void): void {
          let set = this.listeners.get(type);
          if (!set) {
            set = new Set();
            this.listeners.set(type, set);
          }
          set.add(listener);
        }
        removeEventListener(type: string, listener: (event: MessageEvent) => void): void {
          this.listeners.get(type)?.delete(listener);
        }
        postMessage(data: unknown): void {
          const peer = this.peer;
          if (!peer) return;
          for (const fn of peer.listeners.get("message") ?? []) {
            fn({ data } as MessageEvent);
          }
        }
      }
      class FakeMessageChannel {
        port1 = new FakePort();
        port2 = new FakePort();
        constructor() {
          this.port1.peer = this.port2;
          this.port2.peer = this.port1;
        }
      }
      vi.stubGlobal("MessageChannel", FakeMessageChannel as unknown as typeof MessageChannel);
    }
    const posted: unknown[] = [];
    const postMessageSpy = vi.spyOn(window, "postMessage").mockImplementation((msg: unknown) => {
      posted.push(msg);
    });

    window.__NIBI_DEVICE_ID__ = "test-device-1";
    window.__NIBI_RUST_HOST__ = {
      wsUrl: "ws://127.0.0.1:41234/rpc",
      mediaOrigin: "http://127.0.0.1:41234",
      token: "deadbeef",
      platform: "win32",
      appVersion: "4.3.0",
      initialWorkspacePath: "/tmp/demo",
      snapshotScene: null,
    };

    await import("../../src/renderer/src/rustHostBridge.js");

    expect(Array.isArray(window.__NIBI_CONSOLE_ERRORS__)).toBe(true);
    expect(typeof window.__NIBI_APPLY_SNAPSHOT_SCENE__).toBe("function");
    expect(typeof window.nibi?.executeDesktopCommand).toBe("function");
    expect(typeof window.nibi?.startWebRemoteControl).toBe("function");
    expect(FakeWebSocket.instances).toHaveLength(1);
    expect(FakeWebSocket.instances[0]!.url).toBe("ws://127.0.0.1:41234/rpc?token=deadbeef");

    const ws = FakeWebSocket.instances[0]!;
    ws.emitOpen();

    expect(postMessageSpy).toHaveBeenCalled();
    expect(
      posted.some(
        (m) =>
          typeof m === "object" &&
          m !== null &&
          (m as { type?: string }).type === InternalChannels.DatabaseStartupState,
      ),
    ).toBe(true);
    expect(
      posted.some(
        (m) =>
          typeof m === "object" &&
          m !== null &&
          (m as { type?: string }).type === InternalChannels.ServicePort,
      ),
    ).toBe(true);

    const statePromise = window.nibi.getDesktopWindowChromeState!();
    const lastReq = JSON.parse(ws.sent.at(-1)!) as {
      id: number;
      domain: string;
      service: string;
      method: string;
    };
    expect(lastReq.domain).toBe("platform");
    expect(lastReq.service).toBe("platform");
    expect(lastReq.method).toBe("getDesktopWindowChromeState");

    ws.emitMessage({
      id: lastReq.id,
      ok: true,
      result: { isMaximized: true, supportsNativeRoundedCorners: true },
    });
    const chromeState = await statePromise;
    expect(chromeState.isMaximized).toBe(true);

    const chromeEvents: unknown[] = [];
    const dispose = window.nibi.onDesktopWindowChromeStateChanged!((ev) => chromeEvents.push(ev));
    ws.emitMessage({
      event: true,
      domain: "platform",
      service: "platform",
      name: "desktopWindowChromeStateChanged",
      payload: { isMaximized: false, supportsNativeRoundedCorners: true },
    });
    expect(chromeEvents).toHaveLength(1);
    dispose();
  });
});
