import { resolveProviderModeIdFromConfigOptions } from "../session/sessionModeOptions.js";
import { deriveSessionTitle } from "../session/sessionTitle.js";
import type { IBotsService } from "./bots.js";
import { createBotsServiceInstance, type BotsServiceDeps } from "./service/index.js";

/** 创建桌面端与远端多通道共用的 Bot 服务实例。 */
export function createBotsService(
  deps: BotsServiceDeps,
): IBotsService & { disposeAll(): void; disposeAllAndWait(): Promise<void> } {
  return createBotsServiceInstance(deps, {
    resolveProviderModeIdFromConfigOptions,
    deriveSessionTitle,
  });
}
