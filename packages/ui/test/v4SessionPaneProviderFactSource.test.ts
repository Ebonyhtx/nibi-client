import { describe, expect, it } from "vitest";
import { readSessionPaneSources } from "./helpers/sessionPaneSource.js";

const sessionPaneSource = readSessionPaneSources();

describe("V4 SessionPane provider fact source", () => {
  it("keeps provider-only recovery sourced from the Model Selection View across the SessionPane modules", () => {
    expect(sessionPaneSource).toContain("modelSelectionView?.providers.find(");
    expect(sessionPaneSource).not.toContain("modelProviderService.getAllCached()");
  });
});
