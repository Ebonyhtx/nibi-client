export const uiNibiSessionProjectionModule = {
  id: "ui-nibi-session-projection",
  requires: ["nibi-session-projection", "shared", "ui"],
  provides: ["ui-nibi-session-projection"],
  publicEntrypoints: ["index.ts", "contract.ts"],
} as const;
