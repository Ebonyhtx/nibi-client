import { describe, expect, it } from "vitest";
import { exampleBotsDialogSelection } from "./contract.example.js";
import { uiBotsDialogModule } from "./module.js";

describe("ui-bots-dialog contract", () => {
  it("declares its module manifest", () => {
    expect(uiBotsDialogModule.id).toBe("ui-bots-dialog");
  });

  it("derives fallback bot display name and default command permissions", () => {
    const sample = exampleBotsDialogSelection("  ");
    expect(sample.options.entryProvider).toBe("feishu");
    expect(sample.displayName).toBe("New Bot");
    expect(sample.defaultCommands.status).toBe(true);
    expect(sample.defaultCommands.reply).toBe(true);
  });
});
