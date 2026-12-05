/**
 * host-wiring 模块清单（architecture-governance managed 模块）。
 * 层：adapters。修改 requires 时同步更新 architecture-policy.yaml（检查器会校验两者一致）。
 */
export const hostWiringModule = {
  id: "host-wiring",
  requires: ["desktop", "host-database-startup", "rpc", "server", "services", "shared"],
  provides: ["host-wiring"],
  publicEntrypoints: ["index.ts", "contract.ts"],
} as const;
