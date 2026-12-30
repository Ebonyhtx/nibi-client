# ui-root-shell

`packages/ui/src/root-shell` 将 `Root.tsx` 内的应用级基础设施编排拆分为职责单一的 hooks 与弹窗宿主：

- `useRootTelemetryAndBridgeEffects`：ARMS / E2E 遥测安装、supervisor 销毁与 launch-to-input 上报
- `useRootRuntimeSyncEffects`：BroadcastChannel 偏好与代码批注同步、Web 远控重连与静默更新说明确认
- `useRootStartupAndAuthFlow`：首启账号门、OAuth/Welcome 流程、草稿范围恢复与兜底工作区创建
- `useRootRemoteConnectionController`：远控设备添加回调、目录选择状态与 `SSHDialog` 连接流程控制
- `RootDialogs`：模型加载错误条、远控连接弹窗与本地目录浏览器弹窗宿主

不变量：

- `Root.tsx` 仍是唯一入口，启动、workspace shell wiring 与 Web 远控同步的编排顺序留在 Root；本目录的 hooks 只接收 Root 下发的参数，不持有跨层共享状态。
