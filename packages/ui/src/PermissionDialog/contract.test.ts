import { describe, expect, it, vi } from "vitest";
import { getPermissionRequestPreview } from "@/lib/permissionRequest.js";
import { examplePermissionDialogControllerInput } from "./contract.example.js";
import { uiPermissionDialogModule } from "./module.js";
import { buildPermissionToolCall, getPermissionDisplayReason } from "./permissionDialogHelpers.js";

describe("ui-permission-dialog contract", () => {
  it("declares its module manifest", () => {
    expect(uiPermissionDialogModule.id).toBe("ui-permission-dialog");
  });

  it("constructs a valid controller input example and derives tool call summary", () => {
    const onRespond = vi.fn();
    const input = examplePermissionDialogControllerInput(onRespond);
    const preview = getPermissionRequestPreview(input.request);
    const toolCall = buildPermissionToolCall(input.request, preview);

    expect(input.request.freeText).toBe(true);
    expect(preview.scope).toBe("command");
    expect(toolCall.kind).toBe("Bash");
    expect(toolCall.title).toBe("Run npm test");
    expect(getPermissionDisplayReason(input.request)).toBe("Run npm test");
  });
});
