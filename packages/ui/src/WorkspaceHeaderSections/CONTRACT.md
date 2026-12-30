# ui-workspace-header-sections

工作区 Header 的标题状态控制器、任务操作 hook 与弹出菜单模块，同时收口路径缩写、最近活动与右侧操作区等 Header 共享组件。

意图：

- 将 `WorkspaceHeaderSections.tsx` 中混合的远控状态推导、置顶查询、重命名/归档/pin/unread/反馈动作以及下拉菜单 UI 拆成职责清晰的小文件。
- 将路径格式化与展示原语集中管理，供 Header 与会话行悬浮卡片复用同一展示口径。

不变量：

- 只有当更多菜单真正打开且存在 `activeTaskId` 时才订阅 `useGlobalTaskList({ kind: "pinned" })`，避免 Header 常驻渲染期间触发额外的首屏任务列表查询。
- 模块内不直接依赖 `@/project-sidebar`；远控窗口目录匹配得到的 `directoryTarget` 由外层组件传入，防止 `project-sidebar -> task-row-hover -> ui-workspace-header-sections -> project-sidebar` 循环依赖。
- 归档与取消归档操作需先经过 `ConfirmDialog` 二次确认，并同步更新 optimistic store 与 `taskQueryCacheStore`。

与其他模块的交集：

- [WorkspaceHeaderSections.tsx](../WorkspaceHeaderSections.tsx) 与 [WorkspaceHeader.tsx](../WorkspaceHeader.tsx) 通过本模块入口渲染标题区与操作区。
- `@/task-row-hover`（`TaskRowIdentityHoverCard`）复用本模块导出的 `WorkspaceContextPath`、`WorkspaceLastActivity` 与 `formatWorkspaceContextPath`。
