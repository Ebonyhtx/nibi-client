export const providerNodeModule = {
  id: "provider-node",
  requires: ["provider", "shared"],
  provides: ["provider-node-runtime", "builtin-provider-sync"],
  publicEntrypoints: ["index.ts", "contract.ts"],
} as const;
