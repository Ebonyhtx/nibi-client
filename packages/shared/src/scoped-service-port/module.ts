/**
 * shared-scoped-service-port 模块清单（architecture-governance managed 模块）。
 * 层：domain。修改 requires 时同步更新 architecture-policy.yaml（检查器会校验两者一致）。
 */
export const sharedScopedServicePortModule = {
  id: "shared-scoped-service-port",
  requires: ["shared"],
  provides: ["shared-scoped-service-port"],
  publicEntrypoints: ["index.ts", "contract.ts"],
} as const;
