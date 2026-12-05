import { describe, expect, it } from "vitest";
import { servicesNibiTaskAdapterModule } from "./module.js";
import { taskAdapterHelpers } from "./contract.js";

describe("services-nibi-task-adapter contract", () => {
  it("keeps manifest identity and pure helper mappings stable", () => {
    expect(servicesNibiTaskAdapterModule.id).toBe("services-nibi-task-adapter");
    expect(taskAdapterHelpers.toNibiDeliveryKind("replayable")).toBe("web-remote-replayable");
    expect(taskAdapterHelpers.toNibiDeliveryKind("continuous")).toBe("desktop-continuous");
    expect(
      taskAdapterHelpers.taskKey({
        workspacePath: "/tmp/ws",
        taskId: "t1",
      }),
    ).toContain("t1");
  });
});
