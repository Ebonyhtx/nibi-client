# shared-scoped-service-port

Desktop Main / Preload / Renderer 之间用于校验 remote workspace MessagePort 元数据的轻量协议子模块（对应包导出 `@nibi/shared/scoped-service-port`）。

不变量：

- 仅允许依赖 `zod` 与共享远程目标枚举/校验叶模块，不得引入 `@nibi/shared/src/validation.ts`、telemetry 或全量协议 schema，否则会破坏 Electron Preload CJS bundle 体积预算。
- `packages/shared/src/validation.ts` 从本模块 re-export 以维持 `@nibi/shared` 兼容导出面。
