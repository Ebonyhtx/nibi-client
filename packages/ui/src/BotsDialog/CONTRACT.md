# ui-bots-dialog

Bot 配置弹窗的状态控制器、二维码注册轮询、绑定激活与各配置卡片模块，覆盖 Telegram、飞书/Lark、企业微信/微信及通用渠道设置。

意图：

- 将弹窗内的 `botsService` 轮询状态机（状态刷新、二维码注册、`/bind` 绑定码与微信激活检查）从大型 JSX 视图拆出，保持每个 hook 与组件职责单一。
- 通过 `ProviderIcon` 等共享展示原语对外提供统一渠道图标。

不变量：

- 微信扫码状态接口为长轮询，必须通过串行 `setTimeout` 依次发起请求，禁止使用固定 `setInterval` 造成请求堆叠或 UI 状态乱序覆盖。
- 飞书/Lark 注册 `pending` 轮询结果字段未变化时必须保持对象引用稳定，避免触发 effect 重启轮询循环。
- 删除 Bot 前必须经过 `ConfirmDialog` 二次确认；Bot 名称重命名仅在失焦或非 IME 回车时持久化，IME 组合输入态的回车与 Escape 不提交或关闭外层弹窗。
- App Secret / Bot Token 等敏感凭据只通过 `saveBot(..., { credentialValue })` 走 secret 存储路径，不写入明文配置。

与其他模块的交集：

- [BotsDialog.tsx](../BotsDialog.tsx) 通过 [index.ts](./index.ts) 接入 `useBotsDialogController` 与各类设置卡片。
- `@/web-remote-control`（`WebRemoteControlDialog`）消费公开入口 `shared.tsx` 的 `ProviderIcon`，并通过动态 `import("@/BotsDialog.js")` 懒加载主弹窗。
