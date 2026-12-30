export const nibiSessionProjectionModule = {
  id: "nibi-session-projection",
  requires: ["shared"],
  provides: ["nibi-session-projection-core"],
  publicEntrypoints: ["index.ts", "contract.ts"],
} as const;
