import type { ModelId, ProviderConfig, ProviderConfigRule, ProviderId } from "./config/index.js";
import type { ModelSelection, ProviderRegistryView } from "./registry.js";

export interface ProviderRegistryReadPort {
  getView(): ProviderRegistryView;
  getSelection(): ModelSelection | null;
  listProviderRules(): readonly ProviderConfigRule[];
  getProviderConfig(providerId: ProviderId): ProviderConfig | undefined;
  isModelEnabled(providerId: ProviderId, modelId: ModelId): boolean;
}
