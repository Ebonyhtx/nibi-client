/**
 * ui-session-pane 对外契约：聚合 SessionPane 会话窗口编排 hooks 与纯队列恢复辅助函数。
 */
export type {
  DispatchCommandFn,
  DispatchConfigCasFn,
  QueuedComposerRestoreTarget,
  SessionPaneProps,
} from "./types.js";
export {
  ENABLE_COMPOSER_EDIT_MODE,
  ENABLE_QUEUE_EDIT_LOCK,
  resolveQueuedComposerRestore,
  shouldRestoreQueuedComposerFromAck,
  useSessionPaneLease,
} from "./index.js";
export {
  createSessionErrorKey,
  toComposerUiError,
  submissionConfigFromCommand,
} from "./helpers.js";
