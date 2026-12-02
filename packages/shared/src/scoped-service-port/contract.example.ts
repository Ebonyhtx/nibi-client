/**
 * shared-scoped-service-port 标准调用示例：展示 preload/renderer 侧如何仅导入窄子路径解析端口载荷。
 */
import type { ScopedServicePortMessagePayload } from "./contract.js";
import { scopedServicePortPayloadSchema } from "./index.js";

export function parseExampleScopedServicePortPayload(
  input: unknown,
): ScopedServicePortMessagePayload {
  return scopedServicePortPayloadSchema.parse(input);
}
