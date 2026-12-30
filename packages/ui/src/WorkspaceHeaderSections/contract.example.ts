/**
 * ui-workspace-header-sections 标准调用示例。
 */
import type { WorkspaceHeaderState } from "./contract.js";
import { formatWorkspaceContextPath } from "./workspaceContextPathFormat.js";

export function exampleWorkspaceHeaderContextDisplay(
  workspacePath: string,
  homeDirectory: string,
): { headerState: WorkspaceHeaderState; formattedPath: string } {
  return {
    headerState: { selectedProvider: "nibi-agent" },
    formattedPath: formatWorkspaceContextPath(workspacePath, homeDirectory),
  };
}
