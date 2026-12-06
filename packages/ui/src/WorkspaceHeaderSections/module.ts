/**
 * ui-workspace-header-sections 模块清单（architecture-governance managed 模块）。
 * 层：ui。修改 requires 时同步更新 architecture-policy.yaml（检查器会校验两者一致）。
 */
export const uiWorkspaceHeaderSectionsModule = {
  id: "ui-workspace-header-sections",
  requires: ["shared", "ui"],
  provides: ["ui-workspace-header-sections"],
  publicEntrypoints: [
    "index.ts",
    "contract.ts",
    "WorkspaceContextPath.tsx",
    "WorkspaceLastActivity.tsx",
    "workspaceContextPathFormat.ts",
  ],
} as const;
