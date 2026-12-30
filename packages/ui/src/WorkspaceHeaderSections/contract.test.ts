import { describe, expect, it } from "vitest";
import { exampleWorkspaceHeaderContextDisplay } from "./contract.example.js";
import { uiWorkspaceHeaderSectionsModule } from "./module.js";

describe("ui-workspace-header-sections contract", () => {
  it("declares its module manifest", () => {
    expect(uiWorkspaceHeaderSectionsModule.id).toBe("ui-workspace-header-sections");
  });

  it("abbreviates home directory in formatted workspace context path", () => {
    const sample = exampleWorkspaceHeaderContextDisplay("/Users/dev/project", "/Users/dev");
    expect(sample.headerState.selectedProvider).toBe("nibi-agent");
    expect(sample.formattedPath).toBe("~/project");
  });
});
