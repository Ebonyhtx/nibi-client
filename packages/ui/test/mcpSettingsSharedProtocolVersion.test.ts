import { describe, expect, it } from "vitest";
import {
  EMPTY_FORM,
  formToConfig,
  jsonDraftToForm,
  serverToForm,
} from "@/settings/mcpSettingsShared.js";
import type { NibiMcpServer } from "@nibi/shared";

describe("mcp settings shared protocolVersion round-trip", () => {
  it("preserves a configured protocolVersion across serverToForm -> formToConfig", () => {
    const server: NibiMcpServer = {
      config: { protocolVersion: "legacy", type: "http", url: "https://mcp.example.com/mcp" },
      name: "feishu",
      scope: "user",
    } as NibiMcpServer;
    const form = serverToForm(server);
    expect(form.protocolVersion).toBe("legacy");
    expect(formToConfig(form)).toMatchObject({ protocolVersion: "legacy", type: "http" });
  });

  it("omits protocolVersion from the config when the form leaves it unset (auto)", () => {
    const form = { ...EMPTY_FORM, type: "http" as const, url: "https://mcp.example.com/mcp" };
    expect("protocolVersion" in formToConfig(form)).toBe(false);
  });

  it("preserves protocolVersion when a JSON draft is converted back to the form", () => {
    const form = jsonDraftToForm(
      JSON.stringify({
        feishu: { protocolVersion: "2026-07-28", type: "http", url: "https://mcp.example.com/mcp" },
      }),
      EMPTY_FORM,
    );
    expect(form.protocolVersion).toBe("2026-07-28");
  });

  // SG-01：config/JSON 里的非法枚举值在进表单时归一为未设置（等价 auto），
  // 与 shared DTO 的 isMcpProtocolVersion 静默丢弃行为对齐，避免下拉显示空白。
  it("normalizes an invalid protocolVersion to unset instead of surfacing it in the form", () => {
    const server = {
      config: { protocolVersion: "invalid", type: "http", url: "https://mcp.example.com/mcp" },
      name: "feishu",
      scope: "user",
    } as unknown as NibiMcpServer;
    expect(serverToForm(server).protocolVersion).toBe("");

    const draft = jsonDraftToForm(
      JSON.stringify({
        feishu: { protocolVersion: 42, type: "http", url: "https://mcp.example.com/mcp" },
      }),
      EMPTY_FORM,
    );
    expect(draft.protocolVersion).toBe("");
  });

  it("preserves workspace isolation across form and JSON round-trips", () => {
    const server: NibiMcpServer = {
      config: {
        isolation: "workspace",
        type: "http",
        url: "https://mcp.example.com/mcp",
      },
      name: "feishu",
      scope: "user",
    } as NibiMcpServer;
    const form = serverToForm(server);
    expect(form.isolation).toBe("workspace");
    expect(formToConfig(form)).toMatchObject({ isolation: "workspace", type: "http" });

    const stdio = {
      ...EMPTY_FORM,
      type: "stdio" as const,
      command: "npx",
      isolation: "workspace" as const,
    };
    expect(formToConfig(stdio)).toMatchObject({ isolation: "workspace" });

    const draft = jsonDraftToForm(
      JSON.stringify({
        feishu: { isolation: "workspace", type: "http", url: "https://mcp.example.com/mcp" },
      }),
      EMPTY_FORM,
    );
    expect(draft.isolation).toBe("workspace");
    expect(
      formToConfig({ ...EMPTY_FORM, type: "http", url: "https://mcp.example.com/mcp" }),
    ).not.toHaveProperty("isolation");
  });

  it("normalizes session or invalid isolation to the default unsaved value", () => {
    for (const isolation of ["session", "invalid"]) {
      const server = {
        config: { isolation, type: "http", url: "https://mcp.example.com/mcp" },
        name: "feishu",
        scope: "user",
      } as unknown as NibiMcpServer;
      expect(serverToForm(server).isolation).toBe("");
      const draft = jsonDraftToForm(
        JSON.stringify({
          feishu: { isolation, type: "http", url: "https://mcp.example.com/mcp" },
        }),
        EMPTY_FORM,
      );
      expect(draft.isolation).toBe("");
    }
  });
});
