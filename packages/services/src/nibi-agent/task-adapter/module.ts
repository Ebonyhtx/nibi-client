/**
 * services-nibi-task-adapter 模块清单（architecture-governance managed 模块）。
 * 层：adapters。修改 requires 时同步更新 architecture-policy.yaml（检查器会校验两者一致）。
 */
export const servicesNibiTaskAdapterModule = {
  id: "services-nibi-task-adapter",
  requires: ["nibi-session-projection", "rpc", "services", "session", "shared"],
  provides: ["services-nibi-task-adapter"],
  publicEntrypoints: ["index.ts", "contract.ts"],
} as const;
