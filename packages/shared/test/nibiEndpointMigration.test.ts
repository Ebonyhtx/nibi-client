import { describe, expect, it } from "vitest";
import { migrateLegacyNibiUrl } from "../src/nibiEndpoint.js";

describe("migrateLegacyNibiUrl (decentralized pass-through)", () => {
  it("returns arbitrary URLs unchanged without built-in centralized host rewrites", () => {
    expect(migrateLegacyNibiUrl("https://selfhosted.example.com/plugins/marketplace.json")).toBe(
      "https://selfhosted.example.com/plugins/marketplace.json",
    );
    expect(migrateLegacyNibiUrl("ws://100.64.0.10:8787/ws2")).toBe("ws://100.64.0.10:8787/ws2");
  });
});
