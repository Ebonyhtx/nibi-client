import type { TraceContext, TurnSteerInput, TurnSteerResult } from "@nibi/contracts";
import type { RuntimeTaskMessageSink } from "../runtime-task/registry.js";

interface SteerableRuntime {
  steerTurn(input: string | TurnSteerInput): Promise<TurnSteerResult>;
}

/** 后台启动的子代理 parked 时无在跑回合，消息作为新一轮放入 child 命令队列。 */
export interface ParkedSubagentInput {
  startTurnIfParked(input: string, traceContext: TraceContext): boolean;
}

export function createSubagentMessageSink(
  runtime: SteerableRuntime,
  request: { traceContext: TraceContext },
  parked?: ParkedSubagentInput,
): RuntimeTaskMessageSink {
  return {
    async send(message) {
      const result = await steerSubagentMessage(runtime, request, message, parked);
      if (result.kind === "new_turn") return "new_turn";
      if (result.kind === "rejected") {
        throw new Error(`Subagent message rejected: ${result.reason}`);
      }
      return "steered";
    },
  };
}

async function steerSubagentMessage(
  runtime: SteerableRuntime,
  request: { traceContext: TraceContext },
  message: { id: string; message: string; summary?: string; traceContext?: TraceContext },
  parked: ParkedSubagentInput | undefined,
): Promise<TurnSteerResult | { kind: "new_turn" }> {
  const input = formatSubagentCoordinatorMessage(message);
  const traceContext = message.traceContext ?? request.traceContext;
  for (let attempt = 0; ; attempt++) {
    if (parked?.startTurnIfParked(input, traceContext)) return { kind: "new_turn" };
    const result = await runtime.steerTurn({
      delivery: "guide",
      inputPresentation: "coordinator_steer",
      input,
      inputId: message.id,
      traceContext,
    });
    if (result.kind !== "rejected" || result.reason !== "no_active_turn" || attempt === 20) {
      return result;
    }
    await sleep(10);
  }
}

function formatSubagentCoordinatorMessage(message: { message: string; summary?: string }): string {
  const summary = message.summary?.trim();
  if (!summary) return message.message;
  return [summary, "", message.message].join("\n");
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}
