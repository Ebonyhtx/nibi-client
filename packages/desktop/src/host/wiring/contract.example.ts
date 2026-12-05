import { formatRemoteTargetForLog } from "./contract.js";
import { hostWiringModule } from "./module.js";

const formatted = formatRemoteTargetForLog({
  kind: "ssh",
  host: "example.internal",
  username: "dev",
});

export const hostWiringExample = {
  moduleId: hostWiringModule.id,
  formatted,
};
