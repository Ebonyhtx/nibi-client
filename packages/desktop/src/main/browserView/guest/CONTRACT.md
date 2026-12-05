# desktop-browser-guest

`packages/desktop/src/main/browserView/guest` 将 `BrowserGuestManager` 的底层职责拆分为内聚协作模块：

- `types.ts` / `helpers.ts`：状态结构、常量边界、viewport/abort/meta URL 纯助手
- `cdpAndViewport.ts`：CDP attach/restore/idle 释放、视口 override 串行队列、弹窗与下载跟踪、`ControlledView` 适配
- `tabOwnership.ts`：tab 作用域隔离、user tab 认领与归还、摘要与响应 meta 构造
- `residencyAndRecovery.ts`：residency 状态报告、恢复持久化、guest 活动监听与 LRU 逐出
- `guestAttach.ts`：guest bind/attach 校验、`ensureGuest` 重放与 waiter 解析
- `guestTeardownAndSession.ts`：turn/session/window 关闭收口与 replacement 前 CDP teardown
- `pageExportAndCapture.ts`：用户页面导出、元素截图、隐藏窗口透明 presentation 截图
- `recordingController.ts`：WebM 录制编排、光标叠加层与动作回放
- `commandDispatch.ts`：`execute` / `executeInScope` 顶层命令路由与取消竞速

不变量：

- 所有可变状态只属于 `BrowserGuestManager`（IAB owner registry、ready/abort lifecycle 与 guest CDP 状态在同一状态机内原子维护）。本目录的函数一律无状态：每次调用经 ops 句柄读写同一份 manager 状态，`guest/*` 内不得出现模块级可变状态或缓存，否则会重新引入跨 scope 竞态。
