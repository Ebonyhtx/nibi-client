import type { ProviderRegistryFacadeSource } from "@nibi/provider";
import type { NodeModelSelectionFactory } from "./contract.js";
import { createNodeModelSelectionFacade } from "./model-selection-facade.js";

export const defaultNodeModelSelectionFactory: NodeModelSelectionFactory = {
  createFacade: (source: ProviderRegistryFacadeSource) => createNodeModelSelectionFacade(source),
};
