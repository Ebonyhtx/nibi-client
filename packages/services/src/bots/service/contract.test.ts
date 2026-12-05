import { describe, expect, it } from "vitest";
import { servicesBotsModule } from "./module.js";
import { botsServiceHelpers } from "./contract.js";

describe("services-bots contract", () => {
  it("keeps manifest identity and pure helper formatting stable", () => {
    expect(servicesBotsModule.id).toBe("services-bots");
    expect(botsServiceHelpers.formatAttachmentSize(2048)).toBe("2KB");
    expect(botsServiceHelpers.isSessionExpiredError(new Error("Session not found: t1"))).toBe(true);
    expect(botsServiceHelpers.sanitizeAttachmentFilename("a/b:c.txt")).toBe("a_b_c.txt");
  });
});
