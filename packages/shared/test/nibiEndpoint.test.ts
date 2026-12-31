import { describe, expect, it } from "vitest";
import {
  DEFAULT_NIBI_ENDPOINT_ORIGIN,
  TEST_NIBI_ENDPOINT_ORIGIN,
  buildNibiEndpointUrls,
  normalizeNibiEndpointOrigin,
  resolveNibiEndpointOrigin,
  resolveWebRemoteControlRelayWsUrl,
} from "../src/nibiEndpoint.js";

describe("nibiEndpoint (decentralized Route B)", () => {
  it("defaults to empty centralized origins unless explicitly configured", () => {
    expect(DEFAULT_NIBI_ENDPOINT_ORIGIN).toBe("");
    expect(TEST_NIBI_ENDPOINT_ORIGIN).toBe("");
    expect(resolveNibiEndpointOrigin({ env: "production" })).toBe("");
    expect(resolveNibiEndpointOrigin({ env: "test" })).toBe("");
  });

  it("normalizes and builds URLs when a self-hosted origin is provided", () => {
    const origin = normalizeNibiEndpointOrigin("https://selfhosted.example.com/path");
    expect(origin).toBe("https://selfhosted.example.com");
    const urls = buildNibiEndpointUrls(origin, { appVersion: "4.3.0" });
    expect(urls.apiBaseUrl).toBe("https://selfhosted.example.com/api/v1");
    expect(urls.remoteUrl).toBe("https://selfhosted.example.com/remote/v4");
    expect(urls.relayWsUrl).toBe("wss://selfhosted.example.com/api/v1/remote/ws2");
  });

  it("supports BYO-Relay override URLs", () => {
    expect(
      resolveWebRemoteControlRelayWsUrl({ overrideUrl: "ws://100.64.0.10:8787/ws2" }),
    ).toBe("ws://100.64.0.10:8787/ws2");
    expect(resolveWebRemoteControlRelayWsUrl({})).toBe("");
  });
});
