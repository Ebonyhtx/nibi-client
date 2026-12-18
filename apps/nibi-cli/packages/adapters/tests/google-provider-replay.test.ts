import { describe, expect, it } from "vitest";
import {
  extractGoogleProviderReplay,
  withoutGoogleSignature,
} from "../src/model/runner-normalization.js";

describe("extractGoogleProviderReplay", () => {
  it("keeps only Google signature fields", () => {
    expect(
      extractGoogleProviderReplay({
        google: { thoughtSignature: "sig-a", thought: true, groundingMetadata: {} },
        openai: { itemId: "item_1" },
      }),
    ).toEqual({ google: { thoughtSignature: "sig-a" } });
    expect(extractGoogleProviderReplay({ google: { signature: "sig-b" } })).toEqual({
      google: { signature: "sig-b" },
    });
  });

  it("returns undefined for other providers and empty signatures", () => {
    expect(extractGoogleProviderReplay({ openai: { itemId: "item_1" } })).toBeUndefined();
    expect(extractGoogleProviderReplay({ anthropic: { signature: "sig" } })).toBeUndefined();
    expect(extractGoogleProviderReplay({ google: { thoughtSignature: "" } })).toBeUndefined();
    expect(extractGoogleProviderReplay(undefined)).toBeUndefined();
  });
});

describe("withoutGoogleSignature", () => {
  it("removes Google signatures and keeps other namespaces and fields", () => {
    expect(
      withoutGoogleSignature({
        google: { signature: "sig", thought: true },
        anthropic: { signature: "keep" },
      }),
    ).toEqual({ google: { thought: true }, anthropic: { signature: "keep" } });
    expect(withoutGoogleSignature({ google: { thoughtSignature: "sig" } })).toBeUndefined();
  });
});
