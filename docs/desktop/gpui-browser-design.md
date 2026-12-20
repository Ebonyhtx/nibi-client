# GPUI 原生壳嵌入浏览器与设计模式（W2-08）

> 分支：`feat/gpui-desktop`  
> 对应计划：`W2-08`（嵌入浏览器与设计模式）、`AC-P1-14`。  
> 依赖：`W0-12` WebView2 spike、`W2-02` 设置分区、`W2-04` 插件插件安全/扩展门禁、`W1-10` 文件预览（HTML 打开入口）。

## 1. 范围与结论

W2-08 把旧 Electron 4.3.0 的嵌入浏览器与设计模式移植到 GPUI 原生壳：

1. **浏览器侧栏面板**：右侧 560px 浮层，多标签页（上限 32）、地址栏（URL 归一化与协议白名单）、前进/后退/刷新/停止、New Tab（最近访问最多 20 条）、打开本地 HTML（文件对话框）、站点权限页、权限提示条、证书/加载错误页、guest 崩溃/无响应页、下载提示。
2. **WebView2 宿主（Windows）**：`wry 0.58.2` + WebView2 子 HWND 嵌入 GPUI 窗口，按 GPUI 布局同步物理像素 bounds/可见性/缩放；其他平台返回明确 `unsupported`。
3. **权限与站点权限**：静默允许项（剪贴板净化写入、全屏、指针锁、MediaKeySystem）；其余 13 类权限走询问/始终允许/始终阻止；`site-permissions.json` 持久化 + 会话级允许；未知权限 fail-closed。
4. **证书处理**：WebView2 `NavigationCompleted` 证书错误分类（错误码 -217..=-200），设置页可显式允许不安全证书（默认关闭，经 CDP `Security.setIgnoreCertificateErrors` 在导航前生效）。
5. **视口与缩放**：常规 / 响应式（手机 390×844、平板 834×1112、桌面 1440×900、幻灯片 1920×1080、自定义）与缩放档位；响应式布局按面板内容区等比缩放，偏好写入 `setting.json.embeddedBrowserViewportPreference`。
6. **Chrome 数据导入**：Chrome/Chromium profile 发现（Windows/macOS/Linux 标准路径、Linux snap/flatpak、环境变量覆盖）、Cookie 解密（Linux/macOS v10 AES-128-CBC、Windows v10/v11 AES-256-GCM + DPAPI；schema ≥24 剥离 32 字节 host digest）、LocalStorage 迁移（隐藏 WebView2 + Fetch 拦截空文档 + `Runtime.evaluate` 读写 localStorage）；v20 App-Bound Cookie 明确跳过并报告稳定错误码，不静默成功。
7. **本地 HTML 签名预览**：进程内随机 HMAC-SHA256 密钥，`nibi-html://<64hex>/<encodedRoot>/<file>`，只读 GET/HEAD、规范路径 containment、拒绝越界/隐藏/非 HTML/UNC；Windows 映射为 `http://nibi-html.<sig>/...` 并在事件/地址栏还原规范 URL。
8. **下载与导出**：下载开始/完成事件提示；可执行扩展名下载直接取消并提示下载保护。CDP 导出 PNG（`Page.captureScreenshot` 上限 50 MiB）、PDF（`Page.printToPDF` 上限 50 MiB）、选中元素截图（20 MiB 上限、64M 面积 / 16384 尺寸上限、按滚动偏移裁剪）。
9. **设计模式**：内置 `assets/design_runtime.js`（源自 `packages/design-runtime/dist`）与 `assets/browser_bridge.js` 注入本地预览页；支持选择元素/父级、模式切换（off/select）、样式属性（8 项）、文本、CSS 变量、变体、幻灯片、元素截图、页面 PNG/PDF 导出；源文件写回经字节偏移 HTML 解析器定位、陈旧内容保护、原子写、工作区内 canonical containment，撤销/重做历史与重新加载热更新；需要已启用且未撤销/未停用的官方 `design@nibi-official`。
10. **设置与入口**：设置「浏览器」分区提供不安全证书开关、文件树 HTML 点击打开浏览器开关、导入 Chrome 数据、清除缓存（两步确认）、清除全部数据（含站点权限与最近访问，两步确认）、站点权限管理与默认视口恢复；侧栏底部地球按钮与顶栏「浏览器」按钮打开面板；文件预览标题栏对 `.html/.htm` 提供「在浏览器打开」。

## 2. 模块与状态所有权

| 模块 | 职责 |
|---|---|
| `src/browser.rs` | URL 归一化/协议白名单、证书错误码分类、视口偏好与响应式布局计算、权限集合与 `SitePermissionStore`、最近访问、导出文件名净化、可执行文件判定、CDP base64/元素裁剪校验 |
| `src/browser_preview.rs` | 进程内 HMAC 密钥、`nibi-html://` 签名与校验、文件路径 containment、GET/HEAD 响应头（`no-store`/`nosniff`） |
| `src/browser_design.rs` | 设计协议消息解析/事件类型、页面信号/页面信息解析、脚本构造、源文件路径恢复与页面 key、JS 桥消息校验 |
| `src/browser_design_source.rs` | 字节偏移 HTML 解析、元素/样式/CSS 变量定位与改写、变更计划、陈旧内容检查、原子写、撤销/重做栈 |
| `src/browser_data.rs` | Chrome 安装/profile 发现与选择、Cookie 行映射与解密、SQLite 快照读取、LocalStorage origin 发现、导入结果合并/JSON、清理模式与权限清理辅助 |
| `src/browser_host.rs` | WebView2 生命周期、导航策略/事件、IPC 桥、权限裁决、下载、CDP 导出/脚本求值、证书忽略、清除浏览数据、Chrome Cookie/LocalStorage 导入；`BrowserHostShared` 线程安全事件队列 |
| `src/app/browser_view.rs` | 浏览器面板/标签/工具栏/New Tab/权限提示/站点权限/错误页/设计检查器渲染与布局几何 |
| `src/app/actions/browser.rs` | 全部浏览器与设计动作、90ms 宿主事件轮询、导出/导入状态机、设计提交/撤销/重做与插件门禁 |
| `src/app/state.rs` / `render.rs` / `settings_view.rs` / `actions/files.rs` | 浏览器状态字段、面板挂载、设置分区、文件树/预览打开 HTML 入口 |
| `assets/design_runtime.js` / `assets/browser_bridge.js` | 页面内设计运行时与消息桥（仅本地预览页可转发，256 KiB 上限） |
| `src/i18n.rs` | 浏览器/设计/设置新增 zh-CN / en-US 键（132 键） |

**状态权威**：标签列表、地址输入、视口/缩放偏好、设计检查器状态、站点权限与最近访问由 GPUI App/本地 JSON 持有；页面内容、页面内设计运行时 DOM 状态由页面自身持有；WebView2 仅通过事件队列把导航/标题/权限/IPC/下载/导出/设计事件交回 UI 线程。`BrowserHost` 只在 UI 线程操作，跨线程共享仅经 `BrowserHostShared` 的 `Mutex<HostControl>`。

## 3. 交互与安全口径

- **导航白名单**：仅 `http/https/about:blank/file/nibi-html`；用户地址栏输入先归一化（无 scheme 时 localhost/私网/非 443 端口走 http，其余 https），`javascript:`/`mailto:`/`data:` 等拒绝进入地址栏导航。子窗口请求仅 http/https，转为主窗口新标签。
- **页面导航守卫**：`with_navigation_handler` 拦截非白名单 URL；`nibi-html://` 与 wry Windows 映射形态均校验 64 位签名 host 与路径段；`file://` 经 `resolve_navigation` 转为签名预览 URL。
- **IPC 来源校验**：`with_ipc_handler` 只接受 `file:`（非 UNC）或签名本地预览 URL（含映射形态），消息上限 256 KiB；事件类型/字段逐项截断校验，未知事件丢弃。
- **设计模式门禁**：进入设计模式前检查 `design@nibi-official` 已启用、未撤回、未停用（按扩展快照懒加载，与 W2-04 门禁同源）；非本地预览页不加载运行时，源文件写回只接受工作区内 `.html/.htm`，写前比较期望内容（外部修改不覆盖），使用唯一临时文件原子重命名。
- **权限策略**：`SitePermissionStore` 文件损坏按缺失处理不覆盖；拒绝列表优先于会话允许；只有静默允许项不弹窗；询问中的 `(origin, permission)` 去重，允许后刷新标签让页面重新发起请求。
- **数据清理**：缓存模式清除磁盘缓存/CacheStorage/ServiceWorker；全部模式清空全部 profile 数据，并在成功后清空站点权限与最近访问；全部清理 UI 需两步确认。
- **Chrome 导入**：不读取历史/书签/密码；Cookie 写目标 profile 的 CookieManager；LocalStorage 在临时目录复制 Chrome `Local Storage`，用隐藏 WebView2 + Fetch 拦截空文档导航到每个 origin，再 `Runtime.evaluate` 读取并在目标隐藏 WebView2 写入；单来源/总量上限 128 MiB；v20 App-Bound Cookie 原子跳过并写 issue，不写半批。
- **下载保护**：WebView2 `DownloadStarting` 中识别可执行扩展名即取消并发出 `DownloadBlocked`；其余下载交给默认下载路径。
- **导出安全**：文件名按标题/URL 净化并限制长度；CDP base64 解码前先按长度粗筛；元素截图裁剪到可见 viewport，拒绝零/负尺寸、NaN、超限。

## 4. 验证与证据

### 4.1 单元测试（`cargo test --locked`）

W2-08 新增模块单测覆盖：

- `browser.rs`：URL 归一化/白名单、视口偏好严格解析与响应式比例、权限判定与站点权限持久化、最近访问去重/上限/损坏容错、导出文件名净化与可执行判定、证书错误码、canonical 预览地址、元素裁剪边界、CDP base64 解码与超限。
- `browser_preview.rs`：签名/篡改/错误 scheme/越界/隐藏文件/非 HTML/UNC/方法拒绝、映射形态请求、响应头。
- `browser_design.rs`：事件解析与截断、页面信息/信号解析、桥消息来源校验（含 wry 映射形态）、撤销快捷键、命令构造。
- `browser_design_source.rs`：HTML 字节偏移解析（隐式 html/head/body、raw text、属性范围）、元素/CSS 变量定位改写、样式合并、陈旧内容/stale/越界拒绝、撤销重做栈、原子写。
- `browser_data.rs`：Chrome 安装/profile 发现与选择（含歧义与锁定错误）、Cookie 行映射、v10 CBC 与 v11 GCM 加解密往返、SQLite 快照读取、v20 原子跳过、LocalStorage origin 发现与完成结果合并、清理模式与权限过滤。

2026-12-21 本地结果：`cargo test --locked` → 406 passed / 0 failed / 3 ignored；fake-kernel 契约 7 passed；`cargo clippy --locked --all-targets -- -D warnings` 通过；`cargo fmt` 已执行；`node scripts/check-public-repo.mjs` 通过（17847 文件）。

### 4.2 Windows WebView2 运行时探针（临时隐藏窗口，不进仓）

在本机 Windows 10 + WebView2 上以隐藏 Win32 父窗口驱动真实 `BrowserHost`（临时 `examples/webview_probe.rs`，验证后删除），实测：

- `nibi-html://` 本地签名预览导航成功，`NavigationStarted`/`NavigationCompleted` 均还原为规范 `nibi-html://` URL，标题事件到达（`Probe Title`）。
- 注入的 `window.__nibiDesignHost` 存在且 `install()` 返回 `ok:true`，运行时对象已创建。
- 页面 `window.ipc.postMessage` 经 wry IPC 转发到宿主，`DesignEvents [ModeChanged { mode: "off" }]` 被解析入队（该探针同时暴露并修复了映射来源 URL 未还原导致桥消息被拒的缺陷）。
- `export_page_png` 返回 `ok=true`，产出 5624 字节合法 PNG（`89 50 4E 47 0D 0A 1A 0A`）。
- 本地 HTTP 页面加载并写入 `localStorage`；以该 WebView2 profile 构造 Chrome profile 后，`import_chrome_local_storage` 返回 `origins_imported:1, entries_imported:1, error:None`；新 profile 打开只读检查页读到导入值 `probe_ls_value`（同时暴露并修复了自定义协议后续导航未应用 wry 映射以及 WebView2 不支持 `DOMStorage.getDOMStorageItems` 的问题，改用 Fetch 拦截隔离页方案）。
- 探针还验证了初始 `about:blank` 事件与 `nibi-html` 导航失败时的错误事件形态；应用层对初始 `about:blank` 已完成事件做了忽略。

### 4.3 未在本轮实测/未完成项

- **真实 GPUI 主窗口人工点验未做**：没有在完整应用窗口逐项点击浏览器面板、权限弹窗、设计检查器、设置页与文件树入口；以上仅由纯逻辑单测、编译/clippy 与隐藏窗口 WebView2 探针覆盖。
- **PDF 导出与元素截图 CDP 运行时未单独探针**：代码走同一 CDP 通道，base64/裁剪/命名有单测，但未在真实 WebView2 上实测 `Page.printToPDF` 与 `Page.captureScreenshot` 裁剪路径。
- **Chrome Cookie 真实安装未实测**：Cookie 数据库读取/解密以合成 fixture 单测覆盖；v20 App-Bound 需要 Windows App-Bound 原生 helper，本轮未实现，遇到 v20 行会整体原子跳过并返回 `chrome_cookie_elevation_required`/`chrome_cookie_app_bound_decryption_failed`；macOS 钥匙串/Linux keyring 的 Chrome helper 未移植（无保护密钥时按不支持失败）。
- **设计写回完整 UI 流程未实测**：源文件定位/改写/撤销重做/原子写有单测，但“页面选中元素 → 宿主写回 → 热更新”未在真实 GPUI 窗口点验。
- **非 Windows 宿主未实现**：macOS/Linux 的 `create_tab`/导入/导出均返回 `unsupported` 或空统计，UI 提示仅 Windows 可用。
- **JS alert/confirm/prompt 桥**：旧壳的 `embeddedBrowserJavaScriptDialog` 未在本轮接入（WebView2 默认弹窗行为保留）。
- **下载保护范围**：只按文件名后缀拦截可执行文件；未做下载确认弹窗/来源信誉判断/下载历史管理；已下载文件在系统文件管理器中打开的执行保护不在浏览器面板内。
- **站点权限/快捷键**：站点权限页可管理已保存项，但没有独立快捷键命令（仅侧栏/顶栏按钮）。

## 5. 设置与 i18n

- `setting.json` 新增/消费字段：`embeddedBrowserAllowInsecureCertificates`（默认 false）、`fileTreeHtmlClickOpensBrowser`（默认 false）、`embeddedBrowserViewportPreference`（严格解析，默认 `{mode:"normal",viewport:{width:393,height:852},zoom:"fit"}`）。
- 浏览器数据位于配置目录 `browser/`：`site-permissions.json`、`recent-visits.json`、`permissions`/`profile` 等；损坏文件按缺失处理，不覆盖坏文件。
- i18n zh-CN / en-US 各新增 132 键（浏览器面板/工具栏/视口/权限/站点/导出/下载/设计检查器/设置浏览器分区）；`catalogs_complete_and_consistent` 测试通过。

## 6. 验证命令

```bash
cd apps/nibi-desktop-gpui
cargo fmt
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```
