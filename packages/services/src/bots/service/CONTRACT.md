# services-bots

`packages/services/src/bots/service` 将 `botsService.ts` 的机器人多端运行时拆分为职责内聚的子模块：

- `types.ts` / `helpers.ts` / `runtimeBootstrap.ts`：共享运行时状态、通道 Adapter/Runtime 初始化、通用格式化与队列卡同步
- `contextPersistence.ts` / `syncAndActivation.ts` / `workspaceAndTaskLookup.ts` / `selectionState.ts`：状态持久化、迁移、私聊/群聊同步、工作区绑定与待选菜单状态
- `attachmentsAndRemote.ts` / `outboundDelivery.ts` / `configAndDraftOptions.ts`：附件下载与远端重连、出站消息投递、模型与草稿配置读取
- `providerCallbacks.ts` / `statusAndHelpFormatting.ts` / `authorizedContextAndStatus.ts`：平台回调解析、鉴权上下文、状态与帮助构建
- `elicitationFormatters.ts` / `elicitationActions.ts` / `streamingCardController.ts` / `taskStreamDelivery.ts` / `taskStreamWatcher.ts`：结构化交互卡片、流式卡片与任务事件流监听
- `groupSubmissionFlow.ts` / `topicControlFlow.ts` / `taskQueriesAndAutomation.ts` / `messageHandler.ts`：群聊/话题提交、历史拉取、自动回复防护、消息与 Automation 监听
- `modelCommandHandlers.ts` / `configCommandHandlers.ts` / `sessionCommandHandlers.ts` / `adminAndGroupOps.ts` / `inboundAndShutdown.ts`：斜杠指令分派、管理端 API、入站总控与资源释放

对外契约通过 `index.ts` 与 `contract.ts` 暴露，主入口 [botsService.ts](../botsService.ts) 保留薄门面转发 `createBotsService`。

不变量：

- 单一服务边界：鉴权、命令路由与 NIBI Agent 桥接共享同一份运行时状态（`runtimeBootstrap.ts` 创建，经 deps 下发），对外仍是原来的 RPC 文件名与 `createBotsService`；子模块只按职责分组，不各自持有模块级状态。
