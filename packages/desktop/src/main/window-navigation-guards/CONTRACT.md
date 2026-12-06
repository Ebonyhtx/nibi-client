# desktop-window-navigation-guards

统一封装 Electron 本地 renderer 窗口与内联 `data:text/html` 模态窗的弹窗拦截（`setWindowOpenHandler -> deny`）和导航白名单（`will-navigate`），防止渲染页跳转到外部恶意来源或逃逸出 `out/renderer/` 目录。

不变量：

- 不依赖 `@nibi/services` 或业务状态（`requires: []`）。
- 未传 `webContents` 时直接 no-op 返回，不向测试替身或已销毁窗口抛出同步异常。
- 生产包下仅允许 `about:blank` 与位于 `mainRendererDir` 内的本地 `file://` 文档；内联模态窗仅允许 `data:text/html`。
