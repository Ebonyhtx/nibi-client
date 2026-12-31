# GPUI × WebView2 可行性 spike（W0-12）

> 状态：已完成（时间盒结论）  
> 日期：2026-12-20  
> 范围：仅验证 Windows 上 GPUI 原生壳如何承载 WebView2；不实现 W2-08 的浏览器/设计模式功能。

## 1. 结论摘要

1. **GPUI 0.3 的 `NativeView` 在 Windows 上不可用**：`PlatformWindow::attach_native_view` 的默认实现返回 `None`，
   `NativeView::new` 的文档明确“只有 macOS 显示原生视图”。不能依赖它把 WebView2 合成进 GPUI 场景。
2. **可行路径已确认**：`gpui::Window` 实现了 `raw_window_handle::HasWindowHandle` / `HasDisplayHandle`
   （gpui 0.3.0 `src/window.rs:8607`），Windows 平台返回真实的 Win32 `HWND`
   （`gpui_platform_windows` 0.3.0 `src/window.rs:607`）。因此壳层可以在 GPUI 回调里取得 HWND，
   用 `webview2-com` 或 `wry` 把 WebView2 作为**子 HWND** 挂到 GPUI 窗口上。
3. **推荐方案（方案 A）**：自建 `webview_host` 模块，用 WebView2 子 HWND 承载，由 GPUI 侧按
   元素布局矩形同步位置/尺寸/可见性/焦点；桥接只走 `PostWebMessageAsJson` / `WebMessageReceived`
   与自定义 scheme/白名单，不把宿主特权 API 暴露给页面。
4. **明确限制（airspace）**：子 HWND 永远绘制在 GPUI 内容之上，GPUI 自己绘制的弹层/下拉/模态
   无法覆盖 WebView 区域。必须用“弹层出现时隐藏 WebView”或“WebView 放独立窗口”处理。
   这一点不会阻塞 W2-08，但属于产品实现约束，必须在 W2-08 设计与验收里写死。
5. **环境证据**：本机已安装 WebView2 Runtime `159.0.4402.55`；crates.io 可解析
   `webview2-com 0.39.1` 与 `wry 0.58.2`（`rust-version = 1.92`，低于本壳 1.100 工具链）。

## 2. 证据

| 项 | 结果 | 来源 |
|---|---|---|
| `NativeView` 平台支持 | 仅 macOS；其他平台 `attach_native_view` 返回 `None`，`NativeView::new` 报错 | gpui 0.3.0 `src/window/native_view.rs:29`、`src/platform.rs:1373-1392` |
| GPUI 窗口句柄 | `impl HasWindowHandle for Window`；Windows 下由 `WindowsWindow` 返回 `Win32WindowHandle` | gpui 0.3.0 `src/window.rs:8607`；gpui_platform_windows 0.3.0 `src/window.rs:607-616` |
| raw-window-handle 版本 | gpui 0.3.0 依赖 `raw-window-handle = "0.6"` | gpui 0.3.0 `Cargo.toml` |
| 子窗口 WebView 构建 | `WebViewBuilder::build_as_child<W: HasWindowHandle>(&W)` | wry 0.58.2 `src/lib.rs:1580` |
| 子窗口实现 | 创建 `WS_CHILD \| WS_CLIPCHILDREN` 的 `WRY_WEBVIEW` 容器（父 HWND 为 GPUI 窗口），用 `set_bounds` 定位；`is_child=true` 时**不**子类化父窗口 | wry 0.58.2 `src/webview2/mod.rs:107-125、250-330、649-651` |
| 顶层模式行为 | 非 child 模式会子类化父窗口处理 `WM_SIZE/WM_SETFOCUS/WM_MOVE` 并强制铺满父客户区 | wry 0.58.2 `src/webview2/mod.rs:1383-1438` |
| WebView2 COM 绑定 | `webview2-com 0.39.1` 可用（直接控制 controller 的 bounds/focus/visibility） | crates.io `cargo search` |
| 本机 WebView2 Runtime | `159.0.4402.55`（HKLM EdgeUpdate Client `{F3017226-…}`） | 本机注册表 |

## 3. 逐项评估

### 尺寸与 DPI

- GPUI 布局单位是逻辑像素；`window.window_handle()` 只给 HWND，不给 WebView2 所需的客户区坐标。
  需要把元素位置（GPUI window 客户区坐标）+ 窗口客户区原点换算为物理像素，再调用
  `ICoreWebView2Controller::SetBounds`。
- 窗口移动时 WebView2 需要 `NotifyParentWindowPositionChanged`（wry 在非 child 模式自动调用；
  自建 controller 时由壳在自己监听窗口移动/尺寸变化后调用）。
- DPI 变化（拖动到不同缩放显示器）没有自动联动：GPUI 重绘后按新的 `scale_factor` 重算物理矩形；
  WebView2 子窗口继承父 HWND DPI，需在下一帧重新 `SetBounds`。
- wry `create_container_hwnd` 创建时按父窗口 DPI 换算 `bounds`，但 GPUI 的布局坐标需由调用方给出，
  不能指望 wry 自动跟随 GPUI 布局。

### Z-order 与 airspace

- WebView2 是独立子 HWND，受 Win32 子窗口 z-order 约束；它只能位于 GPUI 绘制内容之上（或隐藏），
  不能与 GPUI 的 DirectX 场景做像素级合成。
- 结果：任何 GPUI 侧的悬浮层（下拉菜单、命令面板、模态确认框、toast）只要与 WebView 区域相交，
  就会被 WebView 盖住。
- 处理策略（必须在 W2-08 固化为约束）：
  1. 浏览器/MCP Apps/插件 UI 放进独立侧边面板或全屏视图区域，该区域内不绘制 GPUI 浮层；
  2. 需要全局弹层（审批、确认、设置）时，先把 WebView 设为不可见（`SetIsVisible(false)`）或临时移出，
     关闭弹层后恢复；
  3. 不把 WebView 当作通用内联组件散落在任意布局里。
- 若未来必须消除 airspace，只能 fork/patch gpui Windows 平台实现 `attach_native_view`，走
  WebView2 **Composition Controller** 与 DirectComposition 视觉树（见方案 C），不在 Phase 0/1 范围内。

### 焦点、键盘与 IME

- 点击 WebView 子窗口后键盘焦点交给 WebView2 进程（`MoveFocus`），GPUI 的快捷键/输入法不再收到
  按键；需要把 GPUI 侧全局快捷键（如 Cmd/Ctrl+K、Esc 退出）通过 WebView2 的
  `AcceleratorKeyPressed` 或键盘桥接转发，或明确在 WebView 聚焦时禁用对应快捷键。
- 中文输入法在 WebView2 内部由 Edge 进程处理，不经过 GPUI 的 IME 路径；这是好事（隔离），
  但切换到 GPUI 输入框时必须显式把焦点交回 GPUI 窗口（`SetFocus` 回 GPUI HWND + GPUI 侧激活）。
- GPUI 的 `Window` 事件系统看不到 WebView 内的鼠标移动/滚动；拖拽跨越边界（如从文件树拖入页面）
  需要自己实现 OLE 拖放或窗口级消息桥。

### IPC 隔离与安全

- WebView2 运行在独立的 `msedgewebview2.exe` 进程组，与 GPUI 宿主进程天然隔离；页面崩溃/卡死
  不影响壳，控制器需监听 `ProcessFailed` 做恢复。
- 桥接建议：
  - 页面 → 壳：`window.chrome.webview.postMessage` → `WebMessageReceived`，只接受 JSON 消息；
  - 壳 → 页面：`PostWebMessageAsJson` / `ExecuteScript`；
  - 本地内容与受控资源走 `WebResourceRequested` 的自定义 scheme 或本地回环服务，加来源白名单；
  - 会员购买/OAuth 回调等敏感页面：只开放最小消息集合（如“登录完成/取消/打开外部链接”），
    不暴露文件系统、内核 RPC、凭据读取；令牌只留在壳进程，不下发页面；
  - 禁用或限定 `host object` 注入；导航只允许白名单域名，外部链接交给系统浏览器（现有
    `account::open_url` 已走此路径）。
- WebView2 用户数据目录（profile）必须放在壳的统一数据目录下（W0-02 路径模块），不要写死安装目录。

### 生命周期与多窗口

- 每个 WebView 控制器绑定一个父 HWND；GPUI 窗口销毁前必须先 drop 控制器/子窗口，避免悬空 HWND。
- 多窗口时每个窗口独立持有自己的 WebView 实例；不要跨窗口共享子 HWND。
- 控制器创建是异步的（`CreateCoreWebView2Controller` 回调）；需要泵消息循环。GPUI 事件循环
  是自有调度器，不能在回调里阻塞等待，必须把完成结果投递回 GPUI 主线程再继续 UI 状态机。
  wry 内部用 `wait_with_pump` 阻塞等待控制器创建完成，这一点与 GPUI 的同步回调结合要谨慎
  （只在窗口初始化阶段、且当前线程可泵 Win32 消息时使用；更稳妥是直接用 `webview2-com` 异步回调）。

## 4. 方案对比

| 方案 | 做法 | 优点 | 缺点 | 建议 |
|---|---|---|---|---|
| **A. 子 HWND 嵌入（推荐）** | 取 GPUI HWND，`webview2-com`/`wry` 创建子窗口 WebView2，GPUI 侧同步 bounds/可见性/焦点 | 体验接近内嵌；不改 gpui 上游；Linux/macOS 可后续用各自实现 | airspace；需自管焦点/DPI/移动同步 | Phase 2 W2-08、MCP Apps、插件 UI、会员 WebView 统一走此方案 |
| B. 独立 WebView2 窗口 | `wry`/`webview2-com` 开一个 owned 顶层窗口承载页面 | 实现最简单；无 airspace 争议；天然独立焦点/DPI | 不是内嵌面板体验；窗口管理成本 | 用于支付/OAuth/登录等“需要独占焦点”的场景，作为 A 的补充 |
| C. 改 gpui Windows 平台 | patch gpui 实现 `attach_native_view`，用 WebView2 Composition Controller + DirectComposition | 真正无 airspace、可任意叠加 | 需维护 gpui fork/补丁；版本升级成本高；工作量大 | 仅当产品明确要求浮层覆盖 WebView 时再立项 |
| D. 系统浏览器 | 现有 `open_url` | 零依赖 | 无法满足嵌入浏览器/插件 UI/MCP Apps | 只用于外链 |

## 5. 对后续工作的约束

1. **W0-01 / W0-02 先做**：后续 `webview_host` 模块依赖 Host façade 与统一数据目录（profile 路径）。
2. **W2-08 开始前**：先用方案 A 写一个最小可运行 POC（打开 GPUI 窗口 + 在右栏嵌入 WebView2 显示
   `https://example.com` + 双向 WebMessage + 中文输入 + 150% DPI + 侧栏隐藏/显示），把下列真机项
   跑成验收清单后再铺开浏览器 tabs/权限/设计模式：
   - 窗口拖动/缩放/最大化/最小化后 bounds 同步无残影；
   - 150%/200% DPI 与跨显示器拖动；
   - 中文 IME 输入、`AcceleratorKeyPressed` 转发全局快捷键；
   - GPUI 弹层与 WebView 相交时隐藏/恢复；
   - 页面崩溃恢复、WebView2 Runtime 缺失时的降级提示；
   - 消息桥白名单与越权导航拦截。
3. **不影响当前主线**：Phase 0/1 不依赖 WebView2 的功能（会话、任务索引、文件、终端、Worktree 等）
   继续推进；会员 WebView 当前用系统浏览器 Device Flow 的路径不变。
4. **依赖引入策略**：`webview2-com`/`wry` 只作为 Windows 目标的可选依赖，加在 `target.'cfg(target_os =
   "windows")'.dependencies`，避免影响 macOS/Linux CI 的 `cargo test --locked` 与包体；引入时同步更新
   `Cargo.lock` 并在三平台 CI 编译验证。
