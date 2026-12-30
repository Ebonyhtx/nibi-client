/**
 * shared-scoped-service-port 对外契约：Desktop Main / Preload / Renderer 之间传递
 * remote workspace MessagePort 与目标描述时的轻量 Zod schema 边界。
 *
 * 注意：此模块保持窄依赖（仅依赖 zod 与远程目标叶校验），严禁导入完整 validation/protocol，
 * 以确保 desktop preload bundle 不会把全量 @nibi/shared schema 打进沙箱脚本。
 */
import type { z } from "zod";
import type {
  remoteTargetSchema,
  scopedServicePortPayloadSchema,
  windowHostRemoteWorkspaceDescriptorSchema,
} from "./index.js";

export type RemoteTargetSpec = z.infer<typeof remoteTargetSchema>;
export type ScopedServicePortDescriptor = z.infer<typeof windowHostRemoteWorkspaceDescriptorSchema>;
export type ScopedServicePortMessagePayload = z.infer<typeof scopedServicePortPayloadSchema>;

export interface SharedScopedServicePortContract {
  parseScopedServicePortPayload(input: unknown): ScopedServicePortMessagePayload;
  parseRemoteTarget(input: unknown): RemoteTargetSpec;
}
