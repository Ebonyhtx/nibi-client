import { taskAdapterHelpers } from "./contract.js";

const deliveryKind = taskAdapterHelpers.toNibiDeliveryKind("replayable");
const key = taskAdapterHelpers.taskKey({
  workspacePath: "/workspace/demo",
  taskId: "task-1",
});

export const exampleUsage = {
  deliveryKind,
  key,
};
