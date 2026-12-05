/**
 * services-nibi-agent 模块清单（architecture-governance managed 模块）。
 * 层：adapters。修改 requires 时同步更新 architecture-policy.yaml（检查器会校验两者一致）。
 */
export const servicesNibiAgentModule = {
  id: "services-nibi-agent",
  requires: [
    "app-control",
    "mcp-apps-protocol",
    "provider",
    "rpc",
    "services",
    "session",
    "shared",
  ],
  provides: ["services-nibi-agent"],
  publicEntrypoints: ["index.ts", "contract.ts"],
} as const;
