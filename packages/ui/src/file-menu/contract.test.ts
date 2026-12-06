import { describe, expect, it } from "vitest";
import { exampleFileSaveAsAction } from "./contract.example.js";
import { MAX_FILE_COPY_BYTES, fileSaveSuccessMessageId } from "./fileCopy.js";
import { uiFileMenuActionsModule } from "./module.js";

describe("ui-file-menu-actions contract", () => {
  it("declares its module manifest", () => {
    expect(uiFileMenuActionsModule.id).toBe("ui-file-menu-actions");
  });

  it("enforces file copy limit and environment-specific save message ids", () => {
    const sample = exampleFileSaveAsAction("src/index.ts");
    expect(sample.props.variant).toBe("dropdown");
    expect(sample.desktopMessageId).toBe("fileActions.saved");
    expect(sample.webMessageId).toBe("fileActions.downloadStarted");
    expect(fileSaveSuccessMessageId({ success: true, canceled: true }, true)).toBeNull();
    expect(MAX_FILE_COPY_BYTES).toBe(50 * 1024 * 1024);
  });
});
