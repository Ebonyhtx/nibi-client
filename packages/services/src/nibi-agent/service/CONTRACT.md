# services-nibi-agent

`packages/services/src/nibi-agent/service` 将 `nibiAgentService.ts` 的 NIBI Agent 协议宿主拆分为职责内聚的子模块：

- `types.ts` / `helpers.ts` / `runtimeBootstrap.ts`：共享运行时状态、兼容字段降级、错误构造、Emitter 与生命周期引导/释放
- `providerAuthAndPreferences.ts` / `sessionEventRouter.ts`：Account Provider 配置热同步、身份头校验与自适应事件路由
- `wireNotifications.ts` / `wireAutomationRequests.ts` / `wireRequests.ts` / `clientPool.ts`：协议通知与反向请求路由、多泳道进程池与启动就绪门禁
- `v4RoutingAndWorkflow.ts` / `sessionLifecycleOps.ts` / `sessionReadAndTurnOps.ts` / `sessionSubscriptionsAndPrefOps.ts`：V4 路由表、动态工作流策略、会话生命周期、读写与订阅
- `mcpUiAndResourceOps.ts` / `pluginAdminAndWorkflowOps.ts` / `v4ConversationSessionOps.ts` / `v4AttachmentAndQueryOps.ts`：MCP Apps / 插件 / 工作流 / 定时任务及 V4 会话 / 附件 / 只读查询操作

对外契约通过 `index.ts` 与 `contract.ts` 暴露，主入口 [nibiAgentService.ts](../nibiAgentService.ts) 保留薄门面转发 `createNibiAgentService`。

不变量：

- NIBI Protocol transport、通知 wiring 与 app-facing session 方法必须共享同一个 client/emitter 上下文：全部取自同一次 `createNibiAgentService` 的 runtime（`runtimeBootstrap.ts`），任何子模块都不得另建 client 或 emitter。
