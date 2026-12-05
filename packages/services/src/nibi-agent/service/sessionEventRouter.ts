import { Emitter } from "@nibi/rpc";
import {
  resolveWorkspaceKey,
  type NibiSessionEvent,
  type NibiSessionStateSnapshot,
  type NibiStateUpdatedNotification,
  type TraceId,
} from "@nibi/shared";
import type {
  NibiAgentServiceEvent,
  NibiAgentSessionTarget,
  NibiAgentWorkspaceTarget,
} from "../nibiAgent.js";
import { rememberBoundedEventId, sessionEventKey } from "./helpers.js";
import {
  MAX_SESSION_EVENT_SEQ_STATES,
  MAX_SESSION_TRACE_IDS,
  MAX_TRACKED_SESSION_EVENT_IDS,
  type NibiAgentRuntimeState,
  type SessionEventSequenceState,
} from "./types.js";

export interface SessionEventRouterOps {
  getSelfPruningEmitter<T>(map: Map<string, Emitter<T>>, key: string): Emitter<T>;
  getSessionEmitter(params: NibiAgentSessionTarget): Emitter<NibiAgentServiceEvent>;
  getPluginOperationProgressEmitter(
    operationId: string,
  ): Emitter<import("@nibi/shared").NibiPluginOperationProgressNotification>;
  getConversationFrameEmitter(
    workspace: NibiAgentWorkspaceTarget,
  ): Emitter<import("@nibi/shared/nibi-protocol-v4").ConversationTopicWireCandidate>;
  getProviderRuntimeHeadersWorkspaceEmitter(
    workspace: NibiAgentWorkspaceTarget,
  ): Emitter<import("@nibi/shared").NibiProviderRuntimeHeadersRequestParams>;
  getConversationTelemetryFactEmitter(
    workspace: NibiAgentWorkspaceTarget,
  ): Emitter<import("@nibi/shared/nibi-protocol-v4").ConversationTelemetryFact>;
  getSessionsIndexFrameEmitter(
    workspace: NibiAgentWorkspaceTarget,
  ): Emitter<import("@nibi/shared/nibi-protocol-v4").SessionsIndexTopicWireCandidate>;
  getWorkspaceConfigFrameEmitter(
    workspace: NibiAgentWorkspaceTarget,
  ): Emitter<import("@nibi/shared/nibi-protocol-v4").WorkspaceConfigTopicWireCandidate>;
  emitSessionEvent(
    workspace: NibiAgentWorkspaceTarget,
    sessionId: string,
    event: NibiAgentServiceEvent,
  ): void;
  emitWorkspaceEvent(workspace: NibiAgentWorkspaceTarget, event: NibiAgentServiceEvent): void;
  normalizeSessionEventSeq(
    workspace: NibiAgentWorkspaceTarget,
    event: NibiSessionEvent,
  ): NibiSessionEvent;
  handleSessionEvent(workspace: NibiAgentWorkspaceTarget, event: NibiSessionEvent): void;
  handleStateUpdated(
    workspace: NibiAgentWorkspaceTarget,
    notification: NibiStateUpdatedNotification,
  ): void;
  rememberSessionTrace(
    target: NibiAgentSessionTarget,
    snapshot: NibiSessionStateSnapshot,
  ): TraceId | undefined;
  getSessionTraceId(target: NibiAgentSessionTarget): TraceId | undefined;
}

export function createSessionEventRouterOps(state: NibiAgentRuntimeState): SessionEventRouterOps {
  function getSelfPruningEmitter<T>(map: Map<string, Emitter<T>>, key: string): Emitter<T> {
    const existing = map.get(key);
    if (existing) {
      return existing;
    }
    const created: Emitter<T> = new Emitter<T>({
      onDidRemoveLastListener: () => {
        if (map.get(key) !== created) return;
        map.delete(key);
        created.dispose();
      },
    });
    map.set(key, created);
    return created;
  }

  function getSessionEmitter(params: NibiAgentSessionTarget) {
    return getSelfPruningEmitter(state.sessionEmitters, sessionEventKey(params));
  }

  function getPluginOperationProgressEmitter(operationId: string) {
    return getSelfPruningEmitter(state.pluginOperationProgressEmitters, operationId);
  }

  function getConversationFrameEmitter(workspace: NibiAgentWorkspaceTarget) {
    return getSelfPruningEmitter(state.conversationFrameEmitters, resolveWorkspaceKey(workspace));
  }

  function getProviderRuntimeHeadersWorkspaceEmitter(workspace: NibiAgentWorkspaceTarget) {
    return getSelfPruningEmitter(
      state.providerRuntimeHeadersWorkspaceEmitters,
      resolveWorkspaceKey(workspace),
    );
  }

  function getConversationTelemetryFactEmitter(workspace: NibiAgentWorkspaceTarget) {
    return getSelfPruningEmitter(
      state.conversationTelemetryFactEmitters,
      resolveWorkspaceKey(workspace),
    );
  }

  function getSessionsIndexFrameEmitter(workspace: NibiAgentWorkspaceTarget) {
    return getSelfPruningEmitter(state.sessionsIndexFrameEmitters, resolveWorkspaceKey(workspace));
  }

  function getWorkspaceConfigFrameEmitter(workspace: NibiAgentWorkspaceTarget) {
    return getSelfPruningEmitter(
      state.workspaceConfigFrameEmitters,
      resolveWorkspaceKey(workspace),
    );
  }

  function emitSessionEvent(
    workspace: NibiAgentWorkspaceTarget,
    sessionId: string,
    event: NibiAgentServiceEvent,
  ): void {
    state.sessionEmitters.get(sessionEventKey({ ...workspace, sessionId }))?.fire(event);
  }

  function emitWorkspaceEvent(
    workspace: NibiAgentWorkspaceTarget,
    event: NibiAgentServiceEvent,
  ): void {
    const workspaceKey = resolveWorkspaceKey(workspace);
    for (const [key, emitter] of state.sessionEmitters) {
      if (key.startsWith(`${workspaceKey}\u0000`)) {
        emitter.fire(event);
      }
    }
  }

  function getSessionEventSequenceState(
    workspace: NibiAgentWorkspaceTarget,
    sessionId: string,
  ): SessionEventSequenceState {
    const key = sessionEventKey({ ...workspace, sessionId });
    const existing = state.sessionEventSequenceStates.get(key);
    if (existing) {
      state.sessionEventSequenceStates.delete(key);
      state.sessionEventSequenceStates.set(key, existing);
      return existing;
    }
    if (state.sessionEventSequenceStates.size >= MAX_SESSION_EVENT_SEQ_STATES) {
      const oldest = state.sessionEventSequenceStates.keys().next();
      if (!oldest.done) {
        state.sessionEventSequenceStates.delete(oldest.value);
      }
    }
    const created: SessionEventSequenceState = {
      assignedSeqByEventId: new Map<string, number>(),
      assignedSeqEventIds: [],
      liveEventIds: new Set<string>(),
      liveEventIdOrder: [],
      lastAssignedSeq: 0,
    };
    state.sessionEventSequenceStates.set(key, created);
    return created;
  }

  function normalizeSessionEventSeq(
    workspace: NibiAgentWorkspaceTarget,
    event: NibiSessionEvent,
  ): NibiSessionEvent {
    const seqState = getSessionEventSequenceState(workspace, event.sessionId);
    if (event.seq > 0) {
      seqState.lastAssignedSeq = Math.max(seqState.lastAssignedSeq, event.seq);
      return event;
    }

    const assignedSeq = seqState.assignedSeqByEventId.get(event.eventId);
    if (assignedSeq !== undefined) {
      return { ...event, seq: assignedSeq };
    }

    const nextSeq = seqState.lastAssignedSeq + 1;
    seqState.lastAssignedSeq = nextSeq;
    seqState.assignedSeqByEventId.set(event.eventId, nextSeq);
    seqState.assignedSeqEventIds.push(event.eventId);
    while (seqState.assignedSeqEventIds.length > MAX_TRACKED_SESSION_EVENT_IDS) {
      const removed = seqState.assignedSeqEventIds.shift();
      if (removed) {
        seqState.assignedSeqByEventId.delete(removed);
      }
    }
    // 旧 agent live sink 会把 createSessionEvent 默认 seq=0 直接发给 app，
    // 而 replay/read 走 event store 后才补号。这里只做旧版本兼容；新 runtime 的顺序事实源仍是 event store。
    return { ...event, seq: nextSeq };
  }

  function shouldDeliverLiveSessionEvent(
    workspace: NibiAgentWorkspaceTarget,
    event: NibiSessionEvent,
  ): boolean {
    const seqState = getSessionEventSequenceState(workspace, event.sessionId);
    return rememberBoundedEventId(seqState.liveEventIds, seqState.liveEventIdOrder, event.eventId);
  }

  function handleSessionEvent(workspace: NibiAgentWorkspaceTarget, event: NibiSessionEvent): void {
    const normalizedEvent = normalizeSessionEventSeq(workspace, event);
    if (!shouldDeliverLiveSessionEvent(workspace, normalizedEvent)) {
      return;
    }
    emitSessionEvent(workspace, normalizedEvent.sessionId, {
      type: "session.event",
      event: normalizedEvent,
    });
  }

  function handleStateUpdated(
    workspace: NibiAgentWorkspaceTarget,
    notification: NibiStateUpdatedNotification,
  ): void {
    if (notification.sessionId) {
      emitSessionEvent(workspace, notification.sessionId, {
        type: "state.updated",
        notification,
      });
      return;
    }
    emitWorkspaceEvent(workspace, { type: "state.updated", notification });
  }

  function rememberSessionTrace(
    target: NibiAgentSessionTarget,
    snapshot: NibiSessionStateSnapshot,
  ): TraceId | undefined {
    const traceId = snapshot.session.traceId as TraceId | undefined;
    if (traceId) {
      const key = sessionEventKey(target);
      if (state.sessionTraceIdBySessionKey.has(key)) {
        state.sessionTraceIdBySessionKey.delete(key);
      } else if (state.sessionTraceIdBySessionKey.size >= MAX_SESSION_TRACE_IDS) {
        const oldest = state.sessionTraceIdBySessionKey.keys().next();
        if (!oldest.done) {
          state.sessionTraceIdBySessionKey.delete(oldest.value);
        }
      }
      state.sessionTraceIdBySessionKey.set(key, traceId);
    }
    return traceId;
  }

  function getSessionTraceId(target: NibiAgentSessionTarget): TraceId | undefined {
    return state.sessionTraceIdBySessionKey.get(sessionEventKey(target));
  }

  return {
    getSelfPruningEmitter,
    getSessionEmitter,
    getPluginOperationProgressEmitter,
    getConversationFrameEmitter,
    getProviderRuntimeHeadersWorkspaceEmitter,
    getConversationTelemetryFactEmitter,
    getSessionsIndexFrameEmitter,
    getWorkspaceConfigFrameEmitter,
    emitSessionEvent,
    emitWorkspaceEvent,
    normalizeSessionEventSeq,
    handleSessionEvent,
    handleStateUpdated,
    rememberSessionTrace,
    getSessionTraceId,
  };
}
