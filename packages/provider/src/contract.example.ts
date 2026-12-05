import type { ProviderRegistryReadPort } from "./contract.js";
import type { ModelId, ProviderId } from "./config/index.js";

export function describeActiveSelection(port: ProviderRegistryReadPort): string | null {
  const selection = port.getSelection();
  if (!selection) return null;
  const enabled = port.isModelEnabled(
    selection.providerId as ProviderId,
    selection.modelId as ModelId,
  );
  return enabled ? `${selection.providerId}/${selection.modelId}` : null;
}
