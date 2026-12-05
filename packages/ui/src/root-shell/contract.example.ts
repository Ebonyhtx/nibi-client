import type { WelcomeScreenOpenReason } from "./contract.js";
import { uiRootShellModule } from "./module.js";

const reason: WelcomeScreenOpenReason = "manual-login";

export const rootShellContractExample = {
  moduleId: uiRootShellModule.id,
  reason,
};
