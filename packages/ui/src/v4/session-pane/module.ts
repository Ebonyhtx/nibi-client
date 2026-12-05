/**
 * ui-session-pane 模块清单（architecture-governance managed 模块）。
 * 层：app。修改 requires 时同步更新 architecture-policy.yaml（检查器会校验两者一致）。
 */
export const uiSessionPaneModule = {
  id: "ui-session-pane",
  requires: [
    "composer-edit-mode",
    "conversation-share-interaction",
    "gen-ui-protocol",
    "plugin-ui",
    "project-sidebar",
    "provider",
    "selection-comment",
    "services",
    "shared",
    "side-pane-full-view",
    "ui",
    "ui-workspace-mcp-trust",
  ],
  provides: ["ui-session-pane"],
  publicEntrypoints: ["index.ts", "contract.ts"],
} as const;
