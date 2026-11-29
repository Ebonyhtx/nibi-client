import { afterEach, describe, expect, it, vi } from "vitest";
import { nibiProtocolMethods } from "@nibi/shared";
import { modelSelectionViewFixture } from "./fixtures/modelSelectionViewFixture.js";

afterEach(() => {
  vi.doUnmock("../src/nibi-agent/nibiAgentProcessManager.js");
  vi.resetModules();
});

describe("session/readReplyLanguage reverse RPC", () => {
  it("answers from injected memory without workspace routing, null without injection", async () => {
    const handlers: Array<(request: { id: string; method: string; params?: unknown }) => void> = [];
    const request = (id: string, params: unknown) =>
      handlers.forEach((handler) =>
        handler({ id, method: nibiProtocolMethods.sessionReadReplyLanguage, params }),
      );
    const respond = vi.fn(async () => {}),
      respondError = vi.fn(async () => {});
    vi.doMock("../src/nibi-agent/nibiAgentProcessManager.js", () => ({
      NibiAgentProcessManager: class {
        onRuntimeLifecycle() {
          return { dispose() {} };
        }
        onRuntimeRestarted() {
          return { dispose() {} };
        }
        markReady() {}
        disposeAll() {}
        async getClient() {
          return {
            request: async (_method: string, params: unknown) => params,
            respond,
            respondError,
            transportKind: "stdio",
            onNotification: () => ({ dispose() {} }),
            onClose: () => ({ dispose() {} }),
            onRequest: (handler: (typeof handlers)[number]) => {
              handlers.push(handler);
              return { dispose() {} };
            },
          };
        }
      },
    }));
    const { createNibiAgentService } = await import("../src/nibi-agent/nibiAgentService.js");
    const service = createNibiAgentService({
      resolveReplyLanguage: () => "Deutsch",
      modelSelectionReadinessSource: { getView: async () => modelSelectionViewFixture() },
    });
    try {
      await service.initialize({ workspacePath: "/workspace/a", workspaceIdentity: "test:a" });
      request("valid", { sessionId: "sess_lang" });
      await vi.waitFor(() =>
        expect(respond).toHaveBeenCalledWith("valid", { language: "Deutsch" }),
      );
      // 参数 strict：多余键按 -32602 拒绝，不动内存值。
      request("invalid", { sessionId: "sess_lang", workspacePath: "/workspace/b" });
      await vi.waitFor(() =>
        expect(respondError).toHaveBeenCalledWith(
          "invalid",
          expect.objectContaining({ code: -32602, message: "Invalid reply language request" }),
        ),
      );
      expect(respond).toHaveBeenCalledTimes(1);
    } finally {
      service.disposeAll();
    }
  });

  it("answers null when the host does not inject resolveReplyLanguage", async () => {
    const handlers: Array<(request: { id: string; method: string; params?: unknown }) => void> = [];
    const respond = vi.fn(async () => {}),
      respondError = vi.fn(async () => {});
    vi.doMock("../src/nibi-agent/nibiAgentProcessManager.js", () => ({
      NibiAgentProcessManager: class {
        onRuntimeLifecycle() {
          return { dispose() {} };
        }
        onRuntimeRestarted() {
          return { dispose() {} };
        }
        markReady() {}
        disposeAll() {}
        async getClient() {
          return {
            request: async (_method: string, params: unknown) => params,
            respond,
            respondError,
            transportKind: "stdio",
            onNotification: () => ({ dispose() {} }),
            onClose: () => ({ dispose() {} }),
            onRequest: (handler: (typeof handlers)[number]) => {
              handlers.push(handler);
              return { dispose() {} };
            },
          };
        }
      },
    }));
    const { createNibiAgentService } = await import("../src/nibi-agent/nibiAgentService.js");
    const service = createNibiAgentService({
      modelSelectionReadinessSource: { getView: async () => modelSelectionViewFixture() },
    });
    try {
      await service.initialize({ workspacePath: "/workspace/a", workspaceIdentity: "test:a" });
      handlers.forEach((handler) =>
        handler({
          id: "no-port",
          method: nibiProtocolMethods.sessionReadReplyLanguage,
          params: { sessionId: "sess_lang" },
        }),
      );
      // 没有注入端口一律回答 null，不读 setting.json。
      await vi.waitFor(() => expect(respond).toHaveBeenCalledWith("no-port", { language: null }));
      expect(respondError).not.toHaveBeenCalled();
    } finally {
      service.disposeAll();
    }
  });
});
