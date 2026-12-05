import {
  nibiAutomationCheckTaskBindingParamsSchema,
  nibiAutomationCreateParamsSchema,
  nibiAutomationDeleteParamsSchema,
  nibiAutomationListParamsSchema,
  nibiAutomationUpdateParamsSchema,
  nibiProtocolMethods,
  type NibiProtocolRequestId,
} from "@nibi/shared";
import type { NibiAgentWorkspaceTarget } from "../nibiAgent.js";
import type { NibiProtocolClient } from "../nibiProtocolClient.js";
import { toProtocolAutomation } from "./helpers.js";
import type { NibiAgentRuntimeState } from "./types.js";

export function handleAutomationProtocolRequest(
  state: NibiAgentRuntimeState,
  client: NibiProtocolClient,
  workspace: NibiAgentWorkspaceTarget,
  request: { id: NibiProtocolRequestId; method: string; params?: unknown },
): boolean {
  if (request.method === nibiProtocolMethods.automationCreate) {
    const parsed = nibiAutomationCreateParamsSchema.safeParse(request.params);
    if (!parsed.success) {
      void client.respondError(request.id, {
        code: -32602,
        message: "Invalid automation create params",
        data: parsed.error.flatten(),
      });
      return true;
    }
    void (async () => {
      try {
        const automation = await state.automationService.create({
          title: parsed.data.title ?? "",
          cronExpr: parsed.data.cronExpr,
          relativeDelayMinutes: parsed.data.relativeDelayMinutes,
          // 会话侧长间隔 carrier（intervalUnit+interval）透传给 service 归一化为权威 scheduleRule。
          intervalUnit: parsed.data.intervalUnit,
          interval: parsed.data.interval,
          prompt: parsed.data.prompt,
          modelSelection: parsed.data.modelSelection,
          mode: parsed.data.mode,
          targetTaskId: parsed.data.targetTaskId,
          botDeliveryTarget: parsed.data.botDeliveryTarget,
          workspacePath: workspace.workspacePath,
          workspaceIdentity: workspace.workspaceIdentity,
          recurring: parsed.data.recurring ?? true,
          maxRuns: parsed.data.maxRuns,
        });
        if (automation.targetTaskId) {
          const taskMeta = await state.automationTaskIndexRepo
            .getTaskMeta({
              workspacePath: automation.workspacePath,
              workspaceIdentity: automation.workspaceIdentity,
              taskId: automation.targetTaskId,
            })
            .catch(() => null);
          if (taskMeta) {
            await state.automationTaskIndexRepo.updateTaskPresentation({
              ...taskMeta,
              presentation: {
                // 会话内创建的 automation 复用当前 session；显式写入标记供 V4 侧栏展示。
                cronAutomationId: automation.automationId,
              },
            });
          }
        }
        await client.respond(request.id, {
          automation: toProtocolAutomation(automation),
        });
      } catch (error) {
        await client.respondError(request.id, {
          code: -32603,
          message: error instanceof Error ? error.message : String(error),
        });
      }
    })();
    return true;
  }

  if (request.method === nibiProtocolMethods.automationList) {
    const parsed = nibiAutomationListParamsSchema.safeParse(request.params ?? {});
    if (!parsed.success) {
      void client.respondError(request.id, {
        code: -32602,
        message: "Invalid automation list params",
        data: parsed.error.flatten(),
      });
      return true;
    }
    void (async () => {
      try {
        const automations = await state.automationService.list(workspace);
        await client.respond(request.id, {
          automations: automations.map(toProtocolAutomation),
        });
      } catch (error) {
        await client.respondError(request.id, {
          code: -32603,
          message: error instanceof Error ? error.message : String(error),
        });
      }
    })();
    return true;
  }

  if (request.method === nibiProtocolMethods.automationCheckTaskBinding) {
    const parsed = nibiAutomationCheckTaskBindingParamsSchema.safeParse(request.params);
    if (!parsed.success) {
      void client.respondError(request.id, {
        code: -32602,
        message: "Invalid automation task binding params",
        data: parsed.error.flatten(),
      });
      return true;
    }
    void (async () => {
      try {
        const bound = await state.automationService.hasTaskBinding({
          workspacePath: workspace.workspacePath,
          workspaceIdentity: workspace.workspaceIdentity,
          targetTaskId: parsed.data.targetTaskId,
        });
        await client.respond(request.id, { bound });
      } catch (error) {
        await client.respondError(request.id, {
          code: -32603,
          message: error instanceof Error ? error.message : String(error),
        });
      }
    })();
    return true;
  }

  if (request.method === nibiProtocolMethods.automationUpdate) {
    const parsed = nibiAutomationUpdateParamsSchema.safeParse(request.params);
    if (!parsed.success) {
      void client.respondError(request.id, {
        code: -32602,
        message: "Invalid automation update params",
        data: parsed.error.flatten(),
      });
      return true;
    }
    void (async () => {
      try {
        const automation = await state.automationService.update(
          parsed.data.automationId,
          {
            title: parsed.data.title,
            cronExpr: parsed.data.cronExpr,
            prompt: parsed.data.prompt,
            recurring: parsed.data.recurring,
            maxRuns: parsed.data.maxRuns,
            // 会话侧长间隔 carrier（intervalUnit+interval）透传给 service 归一化为权威 scheduleRule。
            intervalUnit: parsed.data.intervalUnit,
            interval: parsed.data.interval,
          },
          workspace,
        );
        if (!automation) {
          throw new Error("Scheduled task not found in the current workspace.");
        }
        await client.respond(request.id, {
          automation: toProtocolAutomation(automation),
        });
      } catch (error) {
        await client.respondError(request.id, {
          code: -32603,
          message: error instanceof Error ? error.message : String(error),
        });
      }
    })();
    return true;
  }

  if (request.method === nibiProtocolMethods.automationDelete) {
    const parsed = nibiAutomationDeleteParamsSchema.safeParse(request.params);
    if (!parsed.success) {
      void client.respondError(request.id, {
        code: -32602,
        message: "Invalid automation delete params",
        data: parsed.error.flatten(),
      });
      return true;
    }
    void (async () => {
      try {
        const deleted = await state.automationService.delete(parsed.data.automationId, workspace);
        await client.respond(request.id, { deleted });
      } catch (error) {
        await client.respondError(request.id, {
          code: -32603,
          message: error instanceof Error ? error.message : String(error),
        });
      }
    })();
    return true;
  }

  return false;
}
