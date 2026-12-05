export const providerModule = {
  id: "provider",
  requires: ["shared"],
  provides: ["provider-config", "provider-registry", "model-selection"],
  publicEntrypoints: ["index.ts", "contract.ts"],
} as const;
