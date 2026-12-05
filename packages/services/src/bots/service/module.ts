/**
 * services-bots 模块清单（architecture-governance managed 模块）。
 * 层：adapters。修改 requires 时同步更新 architecture-policy.yaml（检查器会校验两者一致）。
 */
export const servicesBotsModule = {
  id: "services-bots",
  requires: [
    "bot-project-runtime",
    "project",
    "project-catalog",
    "provider",
    "remote-projects",
    "rpc",
    "services",
    "session",
    "shared",
  ],
  provides: ["services-bots"],
  publicEntrypoints: ["index.ts", "contract.ts"],
} as const;
