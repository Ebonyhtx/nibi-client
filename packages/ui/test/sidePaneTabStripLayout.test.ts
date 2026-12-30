import { describe, expect, it } from "vitest";
import { resolveSidePaneTabsOverflow } from "../src/app-shell/sidePaneLayout.js";

describe("side pane tab strip layout", () => {
  it.each([
    { tabCount: 3, insideViewportWidth: 352, outsideViewportWidth: 320 },
    { tabCount: 4, insideViewportWidth: 460, outsideViewportWidth: 428 },
    { tabCount: 5, insideViewportWidth: 568, outsideViewportWidth: 536 },
  ])(
    "keeps the overflow decision stable when the add button moves for $tabCount tabs",
    ({ tabCount, insideViewportWidth, outsideViewportWidth }) => {
      expect(
        resolveSidePaneTabsOverflow({
          addButtonInside: true,
          addButtonWidth: 32,
          tabCount,
          viewportWidth: insideViewportWidth,
        }),
      ).toBe(true);
      expect(
        resolveSidePaneTabsOverflow({
          addButtonInside: false,
          addButtonWidth: 32,
          tabCount,
          viewportWidth: outsideViewportWidth,
        }),
      ).toBe(true);
      expect(
        resolveSidePaneTabsOverflow({
          addButtonInside: true,
          addButtonWidth: 32,
          tabCount,
          viewportWidth: insideViewportWidth + 10,
        }),
      ).toBe(false);
      expect(
        resolveSidePaneTabsOverflow({
          addButtonInside: false,
          addButtonWidth: 32,
          tabCount,
          viewportWidth: outsideViewportWidth + 10,
        }),
      ).toBe(false);
    },
  );
});
