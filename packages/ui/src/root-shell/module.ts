/**
 * ui-root-shell 模块清单（architecture-governance managed 模块）。
 * 层：app。修改 requires 时同步更新 architecture-policy.yaml（检查器会校验两者一致）。
 */
export const uiRootShellModule = {
  id: "ui-root-shell",
  requires: ["data-sync", "project-sidebar", "remote-connection-flow", "services", "shared", "ui"],
  provides: ["ui-root-shell"],
  publicEntrypoints: ["index.ts", "contract.ts"],
} as const;
