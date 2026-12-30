import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import type { ConversationSnapshot, SessionModelTransition } from "@nibi/shared/nibi-protocol-v4";
import { logger } from "@/logger.js";
import type { SessionLease } from "@/v4/sessionDataLayer.js";
import type { useConversationProjection } from "@/v4/useConversationProjection.js";
import type { V4ConversationContextValue } from "@/v4/V4ConversationContext.js";
import type { SessionPaneLeaseBinding } from "./types.js";
import type { useDraftAndModelLifecycle } from "./useDraftAndModelLifecycle.js";

export interface UseSessionLeaseBindingOptions {
  sessionId: string | null;
  layer: V4ConversationContextValue["layer"];
  setLease: (binding: SessionPaneLeaseBinding) => void;
  effectiveSessionId: string | null;
  focused: boolean;
  showModelChangeNotice: ReturnType<typeof useDraftAndModelLifecycle>["showModelChangeNotice"];
  lease: SessionLease | null;
  snapshot: ConversationSnapshot | null;
  state: ReturnType<typeof useConversationProjection>;
  prewarmBinding: ReturnType<typeof useDraftAndModelLifecycle>["prewarmBinding"];
  selectionSideChat: boolean;
  onSelectionSideChatUnavailable?: () => void;
}

/**
 * 会话租约绑定：按 effectiveSessionId 取租约，并把在线模型切换、plan 目录刷新、
 * 预热会话失效、副屏会话丢失四条生命周期规则接在租约上。
 */
export function useSessionLeaseBinding(options: UseSessionLeaseBindingOptions): void {
  const {
    sessionId,
    layer,
    setLease,
    effectiveSessionId,
    focused,
    showModelChangeNotice,
    lease,
    snapshot,
    state,
    prewarmBinding,
    selectionSideChat,
    onSelectionSideChatUnavailable,
  } = options;

  const handleOnlineModelTransition = useCallback(
    (
      subscribedSessionId: string,
      _store: SessionLease["store"],
      transition: SessionModelTransition,
    ) => {
      if (!focused || subscribedSessionId !== effectiveSessionId) return;
      // Bug 原因：自动 fallback 的提示与偏好晋升过去分别由 online 事件和任意
      // snapshot 差异驱动，recovery/历史投影可能静默改写下一草稿。现在两者都只
      // 消费 store 已按 deliveryKind 去重后的同一 realtime online 事件。
      showModelChangeNotice(transition.from, transition.to);
    },
    [effectiveSessionId, focused, showModelChangeNotice],
  );
  const onlineModelTransitionHandlerRef = useRef(handleOnlineModelTransition);
  useLayoutEffect(() => {
    onlineModelTransitionHandlerRef.current = handleOnlineModelTransition;
  }, [handleOnlineModelTransition]);
  // 用 layout effect 取租约：切换会话时旧 lease 在 cleanup 释放、新 lease 必须在浏览器绘制前
  // 就位。放在普通 effect 里会让首帧先以空 binding 提交（切会话闪一下空白），等到绘制后才补。
  // 依赖故意不含 sessionId：草稿晋升（null → 预热会话）时 effectiveSessionId 不变，必须沿用
  // 同一份预热租约；binding 上的 sessionId 由 useSessionPaneLease 在渲染期自行对齐。
  useLayoutEffect(() => {
    if (!effectiveSessionId) {
      setLease({ sessionId, layer, lease: null });
      return;
    }
    const nextLease = layer.acquire(effectiveSessionId);
    // Bug 原因：acquire 会立即启动 connect，activation 可能在下一轮 effect 前释放
    // 一次性 online 帧；必须在 acquire 返回后同步监听，不能靠 snapshot 重放补偿。
    const offOnlineModelTransition = nextLease.store.onOnlineModelTransition((transition) => {
      onlineModelTransitionHandlerRef.current(effectiveSessionId, nextLease.store, transition);
    });
    setLease({ sessionId, layer, lease: nextLease });
    return () => {
      offOnlineModelTransition();
      nextLease.release();
    };
  }, [layer, effectiveSessionId]);
  useEffect(() => {
    if (!sessionId || !lease || snapshot?.sessionId !== sessionId) return;
    void lease.store.refreshPlans();
  }, [lease, sessionId, snapshot?.sessionId, state.planDirectoryRevision]);
  useEffect(() => {
    // 预热会话订阅失败（CLI 重启内存会话消失等）→ 丢弃旧 binding，下一次发送由 owner 重试。
    if (sessionId === null && prewarmBinding && state.status === "error") {
      logger.warn("[v4-draft-prewarm] 预热会话订阅失败，丢弃旧 binding", {
        prewarmSessionId: prewarmBinding.sessionId,
        lastError: state.lastError ?? null,
      });
      prewarmBinding.discard();
    }
  }, [prewarmBinding, sessionId, state.lastError, state.status]);
  useEffect(() => {
    if (
      !selectionSideChat ||
      state.status !== "error" ||
      !state.lastError?.includes("sessionNotFound")
    ) {
      return;
    }
    // 副屏是临时 UI 绑定；持久 child 丢失后清 tab，下一次框选按父会话重建。
    onSelectionSideChatUnavailable?.();
  }, [onSelectionSideChatUnavailable, selectionSideChat, state.lastError, state.status]);
}
