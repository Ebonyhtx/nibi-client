import { describe, expect, it } from "vitest";
import { uiSessionPaneModule } from "./module.js";
import {
  ENABLE_COMPOSER_EDIT_MODE,
  ENABLE_QUEUE_EDIT_LOCK,
  createSessionErrorKey,
  shouldRestoreQueuedComposerFromAck,
} from "./contract.js";

describe("ui-session-pane contract", () => {
  it("keeps module identity and pure composer queue helpers stable", () => {
    expect(uiSessionPaneModule.id).toBe("ui-session-pane");
    expect(ENABLE_QUEUE_EDIT_LOCK).toBe(true);
    expect(ENABLE_COMPOSER_EDIT_MODE).toBe(true);
    expect(shouldRestoreQueuedComposerFromAck("accepted")).toBe(true);
    expect(shouldRestoreQueuedComposerFromAck("duplicate")).toBe(true);
    expect(shouldRestoreQueuedComposerFromAck("rejected")).toBe(false);
    expect(
      createSessionErrorKey("s1", {
        code: "E_FAIL",
        message: "boom",
        recoverable: false,
        source: "runtime",
        at: 42,
      }),
    ).toBe("s1:E_FAIL:42:boom::");
  });
});
