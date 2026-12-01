import type { WorkflowGraph, WorkflowGraphEdge, WorkflowRunStatus } from "@nibi/contracts";

export function phaseNodeId(phase: string): string {
  return `phase:${phase}`;
}

export function edgeId(edge: WorkflowGraphEdge): string {
  return `${edge.from}->${edge.to}`;
}

export function executableNodeIdsForPhase(graph: WorkflowGraph, phase: string): string[] {
  const taskIds = graph.nodes
    .filter((node) => node.kind === "task" && (node.phase === phase || !node.phase))
    .map((node) => node.id);
  return taskIds.length > 0 ? taskIds : [phaseNodeId(phase)];
}

/** 去掉首尾连续的 `char`；不用 `^-+|-+$`：长串下 CodeQL 判 polynomial-redos。 */
function trimRuns(value: string, char: string): string {
  let start = 0;
  let end = value.length;
  while (start < end && value[start] === char) start += 1;
  while (end > start && value[end - 1] === char) end -= 1;
  return value.slice(start, end);
}

export function safeArtifactName(value: string): string {
  const safe = trimRuns(value.replace(/[^a-zA-Z0-9._-]+/g, "-"), "-");
  return safe.length > 0 ? safe : "workflow";
}

export function safeRunIdSegment(value: string): string {
  return safeArtifactName(value).replaceAll(".", "-");
}

export function isTerminalStatus(status: WorkflowRunStatus): boolean {
  return status === "completed" || status === "failed" || status === "cancelled";
}
