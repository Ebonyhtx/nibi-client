/**
 * ui-permission-dialog 标准调用示例。
 */
import type { PermissionDialogControllerInput } from "./contract.js";

export function examplePermissionDialogControllerInput(
  onRespond: PermissionDialogControllerInput["onRespond"],
): PermissionDialogControllerInput {
  return {
    request: {
      type: "permission_request",
      taskId: "task-1",
      traceId: "trace-1",
      requestId: "perm-1",
      description: "Run npm test",
      kind: "Bash",
      freeText: true,
      options: [
        {
          optionId: "allow_once",
          kind: "allow_once",
          name: "Allow once",
          response: { decision: "allow" },
        },
        {
          optionId: "deny",
          kind: "deny",
          name: "Deny",
          response: { decision: "deny" },
        },
      ],
      raw: { command: "npm test" },
    },
    workspacePath: "/workspace/project",
    isWebRemoteControl: false,
    responding: false,
    permissionMode: "default",
    onRespond,
  };
}
