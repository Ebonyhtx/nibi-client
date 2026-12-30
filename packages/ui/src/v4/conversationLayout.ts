import { useCallback, useRef } from "react";

export const CONVERSATION_DRAFT_CONTENT_WIDTH_CLASS_NAME = "max-w-2xl";
// 状态区改为输入框上方的胶囊行后，会话列宽不再区分「有无状态面板」：
// 状态胶囊跟随主列宽度，不再占据右上角，也不要求正文让位或偏移。
export const CONVERSATION_CONTENT_WIDTH_CLASS_NAME =
  "w-full @min-[864px]/conversation:w-[calc(100%_-_6rem)] @min-[864px]/conversation:max-w-4xl @min-[1280px]/conversation:w-[calc(100%_-_24rem)] @min-[1280px]/conversation:max-w-6xl";

export function getConversationContentWidthClassName(params: {
  centeredEmptyLayout: boolean;
}): string {
  if (params.centeredEmptyLayout) return CONVERSATION_DRAFT_CONTENT_WIDTH_CLASS_NAME;
  return CONVERSATION_CONTENT_WIDTH_CLASS_NAME;
}

/**
 * 切换不同会话时通过递增 key 重置 SessionPane 实例以切断旧快照闭包链，
 * 同时对「草稿页首发送转成新会话」保持同一 key，避免输入焦点或流式启动态闪烁。
 */
export function useSessionPaneSwitchIsolation(params: {
  sessionId: string | null;
  onSessionCreated?: (sessionId: string) => void;
}): {
  sessionPaneKey: string;
  handleSessionCreated: ((sessionId: string) => void) | undefined;
} {
  const promotedSessionIdRef = useRef<string | null>(null);
  const prevSessionIdRef = useRef<string | null>(params.sessionId);
  const paneEpochRef = useRef(0);

  if (prevSessionIdRef.current !== params.sessionId) {
    const promotedFromDraft =
      prevSessionIdRef.current === null &&
      params.sessionId !== null &&
      promotedSessionIdRef.current === params.sessionId;
    if (!promotedFromDraft) {
      paneEpochRef.current += 1;
    }
    promotedSessionIdRef.current = null;
    prevSessionIdRef.current = params.sessionId;
  }

  const onSessionCreated = params.onSessionCreated;
  const currentSessionId = params.sessionId;
  const handleSessionCreated = useCallback(
    (createdSessionId: string) => {
      if (currentSessionId === null) {
        promotedSessionIdRef.current = createdSessionId;
      }
      onSessionCreated?.(createdSessionId);
    },
    [currentSessionId, onSessionCreated],
  );

  return {
    sessionPaneKey: `pane-${paneEpochRef.current}`,
    handleSessionCreated: onSessionCreated ? handleSessionCreated : undefined,
  };
}
