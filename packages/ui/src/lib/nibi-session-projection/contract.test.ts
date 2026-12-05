import { describe, expect, it } from "vitest";
import { parseModelPickerValue, formatModelPickerValue } from "./index.js";
import { uiNibiSessionProjectionModule } from "./module.js";

describe("ui-nibi-session-projection contract", () => {
  it("declares nibi-session-projection, shared, and ui dependencies", () => {
    expect(uiNibiSessionProjectionModule.id).toBe("ui-nibi-session-projection");
    expect(uiNibiSessionProjectionModule.requires).toEqual([
      "nibi-session-projection",
      "shared",
      "ui",
    ]);
  });

  it("round-trips custom model picker values cleanly", () => {
    const parsed = parseModelPickerValue("custom:openai:gpt-5");
    expect(parsed).toEqual({ providerId: "openai", modelId: "gpt-5" });
    expect(formatModelPickerValue(parsed)).toBe("openai/gpt-5");
  });
});
