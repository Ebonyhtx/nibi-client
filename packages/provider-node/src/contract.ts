import type { ModelSelectionFacade, ProviderRegistryFacadeSource } from "@nibi/provider";

export interface NodeModelSelectionFactory {
  createFacade(source: ProviderRegistryFacadeSource): ModelSelectionFacade;
}

export interface NodeProviderRuntimePaths {
  settingsDir: string;
  cacheDir: string;
}
