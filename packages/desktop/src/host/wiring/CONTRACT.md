# host-wiring

`packages/desktop/src/host/wiring` 将 `packages/desktop/src/host/index.ts` 的非入口职责拆分为内聚子模块：

- `hostMediaAndLogging.ts`：控制台重定向、Host/RPC 日志上报与本地媒体/反馈归档 IPC
- `cuaAndRuntimeTelemetry.ts`：进程生命周期/任务/QuitBlocker 上报、CUA helper 轮询与本地资源遥测
- `remoteTaskReportingProxy.ts`：`INibiTaskService` 代理与 Agent 预热
- `cronRunDispatch.ts`：定时与手动 Automation 派发及终态跟踪
- `remoteConnectionHandle.ts`：远端 Source/Server 物理连接与能力装配
- `controllerRuntimeWiring.ts`：`windowRemoteConnectionRegistry` 与 `windowHostControllerRuntime`
- `attachmentPortsWiring.ts`：`MessagePort` `ChannelServer` 暴露与 `windowHostAttachmentRegistry`
- `hostControlMessageHandlers.ts` / `remoteSessionMessageHandlers.ts`：非 `InitLocal` IPC 消息处理器
- `initLocal.ts`：`InitLocal` 本地数据库与服务启动、Source Server 目录初始化与基础端口挂载

不变量：

- `InitLocal` 启动状态只存在于 `initLocal.ts`，入口 `host/index.ts` 经 `initLocalRuntime.state` 读写；其余 wiring 文件只接收入口下发的 deps，不另存一份。
- Host 资源回收（`disposeHostResources`）与退出信号处理留在入口 `host/index.ts`，退出保护在同一处桥接 host 上报。
