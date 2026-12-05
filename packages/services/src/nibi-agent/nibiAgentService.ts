import { AutomationRepo } from "#src/session/automationRepo.js";
import { AutomationService } from "#src/session/automationService.js";
import { TaskIndexRepo } from "#src/session/taskIndexRepo.js";
import type { INibiAgentService } from "./nibiAgent.js";
import {
  createNibiAgentServiceInstance,
  supportsLegacyRemoteTaskAllowlist,
  type CreateNibiAgentServiceOptions,
} from "./service/index.js";

export { supportsLegacyRemoteTaskAllowlist, type CreateNibiAgentServiceOptions };

export function createNibiAgentService(
  options?: CreateNibiAgentServiceOptions,
): INibiAgentService & { disposeAllAndWait(): Promise<void> } {
  // AutomationRepo 也持有 tasks-index.sqlite 连接，disposeAll 会一并关闭。
  // 从薄门面注入 AutomationService，避免 managed 子模块直接深导入 session 内部实现。
  const automationRepo = new AutomationRepo();
  const automationService = new AutomationService(automationRepo, options?.prepareProjectExecution);
  const automationTaskIndexRepo = new TaskIndexRepo();
  return createNibiAgentServiceInstance(options, {
    automationRepo,
    automationService,
    automationTaskIndexRepo,
  });
}
