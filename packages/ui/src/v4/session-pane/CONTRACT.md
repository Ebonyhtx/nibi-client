# ui-session-pane

`packages/ui/src/v4/session-pane` 将 `SessionPane.tsx` 的会话窗口编排拆分为职责内聚的子模块：

- `types.ts` / `helpers.ts`：Pane Props、队列恢复/稳定 Map 纯辅助函数与 Lease 持有 Hook
- `useV4CommandDispatcher.ts` / `useDraftAndModelLifecycle.ts`：V4 命令派发、CAS 重试、草稿预热、待恢复命令与模型切换流程
- `useConversationSharePreflight.ts` / `useConversationSharePublish.ts`：对话分享选择范围预检、发布流水线与导入分享正文只读块
- `useWorkflowPaneModel.ts` / `useSelectionSideAndSlashCommands.ts`：Workflow Run 联接视图、侧边面板跳转、框选副屏与斜杠指令
- `useQueueItemOperations.ts` / `useComposerEditController.tsx`：队列锁编辑/重排/删除与 Composer 历史编辑态
- `useSendAndSlashFlow.ts` / `useTimelineAndFileActions.ts`：发送主链、文件变更/撤销、Fork/Retry/Stop 与历史分页补齐

对外契约通过 `index.ts` 与 `contract.ts` 暴露，[SessionPane.tsx](../SessionPane.tsx) 保留视图装配与对外兼容导出。

不变量：

- SessionPane 是单 pane 竖切的命令编排收口（订阅/发送/停止/fork/edit/retry/queue/slash 全集），与旧 ChatView 同粒度。编排 hooks 拆到本目录后，各 hook 必须从同一次渲染的 options 拿到同一份 `dispatchCommand` 与 `snapshotRef`，不得各自缓存或拷贝，否则命令组之间会打散两者的闭包纪律。
