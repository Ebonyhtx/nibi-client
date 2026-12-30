# ui-permission-dialog

权限弹窗子模块，承载 `PermissionDialog` 的状态控制器、键盘导航、反馈输入行、选项列表及纯展示辅助映射，让主组件只保留宿主布局组装。

意图：

- 将请求预览派生、工作流设置联动、模式切换确认与键盘焦点/IME 组合输入逻辑集中在可读可控的小文件中，避免 `PermissionDialog.tsx` 单文件膨胀。
- 对外只暴露 `index.ts` 与 `contract.ts`，内部 helper 与分拆组件不在外部直接跨边界引用。

不变量：

- `requestId` 变化时必须清空反馈草稿与选中索引，防止上一个确认窗的拒绝反馈或 workflow refine 意见串到下一个请求。
- IME 组合输入态通过独立的 `feedbackCompositionActiveRef` 跟踪，与聚焦态 `feedbackInputFocusedRef` 分离，避免拼音/日文候选回车误提交反馈。
- 工作流确认窗的 `Refine` 选项只作为底部反馈行提交，不进入上方离散选项按钮列表；普通拒绝在无 Refine 时附带反馈草稿，有 Refine 时草稿只随 Refine 发出。
- `responding` 为 `true` 或工作流所选子代理模型不可用时，所有对应授权与反馈提交必须幂等拦截。

与其他模块的交集：

- 宿主组件 [PermissionDialog.tsx](../PermissionDialog.tsx) 通过 [index.ts](./index.ts) 接入控制器与渲染分片，并注入 `WorkflowPermissionBlock`、`SaveWorkflowPermissionBlock` 等外层块。
- 高权限模式二次确认委托给 `@/v4/FullAccessModeConfirmDialog` 的 `useFullAccessModeConfirmation`。
- 工作流调节文案与设置读取复用 `@/permissionWorkflowSettings`。
