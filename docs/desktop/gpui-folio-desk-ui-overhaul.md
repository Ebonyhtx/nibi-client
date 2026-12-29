# GPUI 宣纸书案（Folio Desk）UI 重构与 `render.rs` 模块化规格

> 状态：规格先行（待实现）  
> 分支：`feat/gpui-desktop`  
> 排期定位：紧随 `W2-12`（`gpui-i18n-appearance-deepening.md`），前置服务于 Phase 3 `W3-01`（远程工作区）与 `W3-06`（多窗口）  
> 真源约束：  
> - 设计规则与 token 数值真源：[`DESIGN.md`](../../DESIGN.md)、[`docs/design/folio-desk-themes.md`](../design/folio-desk-themes.md)、[`packages/ui/src/styles.css`](../../packages/ui/src/styles.css)（本文不复制任何色值）  
> - 现行实现参照：[`apps/nibi-desktop-gpui/src/app/render.rs`](../../apps/nibi-desktop-gpui/src/app/render.rs)、[`apps/nibi-desktop-gpui/src/app/browser_view.rs`](../../apps/nibi-desktop-gpui/src/app/browser_view.rs)

## 1. 现状诊断（基于源码实测）

1. **单文件巨型渲染器**：[`app/render.rs`](../../apps/nibi-desktop-gpui/src/app/render.rs) 共 `13,335` 行（1-indexed 含末尾空行 13,336 行），单个 `impl Render for NibiDesktopApp` 承载顶栏、侧栏、会话流、Composer、20+ 个内联面板、多组浮层以及 5 个末尾辅助函数（`render_organization_panel`、`render_artifact_chart`、`render_artifact_preset_model`、`render_attachment_preview_body`、`render_workflow_debugger_panel`）。增量编译开销大，模块所有权不清。
2. **顶栏过载**：`topbar-region`（`render.rs:10295-10738`）平铺了 34 个交互或条件按钮条目（含 `SidebarToggleButton`、`automations-view-topbar-toggle`、会话生命周期/整理/反馈/分叉操作、互斥的 `goal_action` `pause-goal`/`resume-goal`、11 个面板切换钮、设置/重连/更新胶囊/主题切换），常见会话态同时可见 28+ 个按钮，右侧还附加最宽 `420px` 的 `status-notice` 胶囊。
3. **纵向挤压会话区**：`settings_panel`、`provider_panel`、`usage_panel`、`debug_panel`、`plans_panel`、`resources_panel`、`context_panel`、`account_panel`、`subagent_panel`、`attachment_panel`、`storage_panel`、`artifact_panel`、`workflow_panel`、`organization_panel` 等以条件块纵向插入主工作列，打开后直接压缩 `conversation-scroll` 阅读高度。
4. **硬编码中文与零星双语分支**：顶栏按钮文案（如 `"压缩"`、`"重试"`、`"编辑上一条"`、`"引用选区"`、`"复制回复"`、`"导出"`、`"分享"`、`"分叉到 worktree"`、`"置顶"`、`"归档"`、`"重命名"`、`"删除"`、`"自动化"` 等）及 `render.rs:97` 的 `self.locale == Locale::ZhCn` 条件分支尚未全部接入 `i18n.rs`。

## 2. `app/render.rs` 模块化拆分与状态所有权

### 2.1 目标目录与迁移映射

将单一 `src/app/render.rs` 拆分为 `src/app/render/` 目录下的 8 个内聚子模块：

| 新模块 | 职责边界 | 现有 `render.rs` 主要迁移来源 |
| --- | --- | --- |
| `src/app/render/mod.rs` | `impl Render for NibiDesktopApp` 根编排：Windows/Linux `AppMenuBar`、三栏主框架（侧栏 + 中央列 + 可拖拽右侧检查器）、全局 OS 拖放热区、居中模态抽屉宿主、顶层浮层 Z-order 装配及 `sync_browser_host_layout` 协调 | 根布局装配、`10220-10292`、顶层覆盖物挂载 |
| `src/app/render/topbar.rs` | 6 组精简顶栏、四阶段运行指示器、`会话 ⋯` 分组弹出菜单、`工作台 ⊞` 弹出菜单、更新语义胶囊槽位、紧凑状态点 | `topbar-region`（`10295-10738`） |
| `src/app/render/sidebar.rs` | 可折叠侧边栏、项目/分组/置顶/归档/搜索列表、`GroupNodeDrag` 拖拽落点、worktree 创建记录、footer（终端/浏览器/账号/工作区切换） | `sidebar-region`（`9601-9849`、`10256-10261`） |
| `src/app/render/conversation.rs` | 宣纸书案草稿欢迎台、`conversation-scroll`、行级 `MarkdownCache` 消息流、工具分组、轻提示条（rename/delete 确认或移交 modals）及 goal/plan/queue/background 状态带 | `goal_panel`（`787`）、`plan_panel`（`815`）、`queue_panel`（`871`）、`background_panel`（`1049`）、`conversation-scroll`（`11104`）、`10740-10850` |
| `src/app/render/composer.rs` | 立体器物感 Composer 输入卡、附件上传 chips、引用/批注条、`slash_panel`、`mention_panel`、提示历史按键拦截、worktree 起点选择、模型/模式/思考深度与 CUA 四层门入口 | `model_picker_panel`（`446`）、`slash_panel`（`8424`）、`mention_panel`（`8491`）、输入卡（`11243-11630`） |
| `src/app/render/inspector.rs` | 右侧可拖拽分隔检查器面板（4px 透明热区 + 2px 指示条，五分段容器：文件/Git/变更/浏览器/终端），托管检查器内部视图与宽度 clamp | `file_panel`（`4213`）、`git_panel`（`4870`）、`changes_panel`（`8013`）、`terminal_panel`（`62`）、`side_terminal_overlay`（`66`）、调用 `browser_view.rs::render_browser_panel`（`72`） |
| `src/app/render/modals.rs` | 统一居中 `rounded-2xl` 模态抽屉宿主（强制 `.occlude()`）与全部低频/管理类模态路由，统一挂载独立浮层视图（share/import/preinstalled_tools/resource_manager/trajectory/feedback/update/onboarding/about/worktree） | `deletion_panel`（`127`）、`settings_panel`（`1466`）、`resources_panel`（`1471`）、`usage_panel`（`1757`）、`provider_panel`（`1945`）、`context_panel`（`2342`）、`account_panel`（`2428`）、`subagent_panel`（`2722`）、`attachment_panel`（`3087`）、`debug_panel`（`3248`）、`storage_panel`（`3796`）、`plans_panel`（`5911`）、`workflow_panel`（`6177`）、`organization_panel`（`9595`/`11719`）、`onboarding_overlay`（`9850`）、`about_overlay`（`10095`）、`10201-10228` |
| `src/app/render/artifacts.rs` | 产物面板内容、图表/预设模型可视化、附件预览正文与实时工作流调试器渲染辅助 | `artifact_panel`（`6078`）、`render_artifact_chart`（`12379`）、`render_artifact_preset_model`（`12662`）、`render_attachment_preview_body`（`12958`）、`render_workflow_debugger_panel`（`13069`） |

### 2.2 状态所有权与依赖方向

```mermaid
flowchart TD
    State["NibiDesktopApp (src/app/state.rs — 唯一窗口状态所有者)"]
    Actions["src/app/actions/* (唯一状态变更与异步派发入口)"]
    Root["render/mod.rs (根编排与 Z-order)"]
    Topbar["render/topbar.rs"]
    Sidebar["render/sidebar.rs"]
    Conv["render/conversation.rs"]
    Composer["render/composer.rs"]
    Inspector["render/inspector.rs"]
    Modals["render/modals.rs"]
    Artifacts["render/artifacts.rs"]
    BrowserGate["browser_view.rs::browser_modal_blocks_webview"]

    State -->|只读借用| Root
    Root --> Topbar
    Root --> Sidebar
    Root --> Conv
    Root --> Composer
    Root --> Inspector
    Root --> Modals
    Modals --> Artifacts
    Inspector --> Artifacts
    Topbar -.->|cx.listener 触发| Actions
    Sidebar -.->|cx.listener 触发| Actions
    Conv -.->|cx.listener 触发| Actions
    Composer -.->|cx.listener 触发| Actions
    Inspector -.->|cx.listener 触发| Actions
    Modals -.->|cx.listener 触发| Actions
    Actions -->|"原子更新 + cx.notify()"| State
    Modals --> BrowserGate
```

- **单向规则**：`render/*` 只读借用 `&NibiDesktopApp`（除根 `mod.rs` 按 GPUI 签名接收 `&mut self` 并调用 `sync_browser_host_layout`）并通过 `cx.listener` 调用 `app/actions/*`；严禁在渲染层缓存业务副本、严禁直接做文件/网络 IO 或调用内核客户端。
- 独立子视图文件（`settings_view.rs`、`browser_view.rs`、`update_view.rs`、`share_view.rs` 等）保留在 `src/app/`，分别由 `inspector.rs` 或 `modals.rs` 装配，不在本轮做无谓搬移。

## 3. 顶栏收敛：从 28+ 按钮到 6 组清晰控件

### 3.1 六组布局与现有 34 项功能零丢失映射

| 组号 | 位置 | 控件构成 | 承接的现有顶栏 ID / 能力 |
| --- | --- | --- | --- |
| 1 | 左侧 | 侧栏折叠按钮 + 工作区/会话面包屑 + 轻量状态胶囊（置顶 / worktree / 远程身份）+ 四阶段运行指示器（`starting` / `thinking` / `tooling` / `generating`） | `SidebarToggleButton`、面包屑标题、`selected_pinned`、worktree/远程标记 |
| 2 | 中右 | 右侧检查器分段胶囊：`文件` / `Git` / `变更` / `浏览器` / `终端`（单选切换，再点收起） | `file-panel-toggle`、`git-panel-toggle`、`changes-panel-toggle`、`browser-panel-toggle`、`terminal-panel-toggle` |
| 3 | 右侧主操作 | `分享`（高频协作唯一主动作按钮） | `share-conversation` |
| 4 | 右侧 `会话 ⋯` | 分组弹出菜单（`rounded-lg`，项 `rounded-md`）：<br/>• 回合：压缩、重试、编辑上一条、引用选区、复制回复、导出、赞/踩反馈<br/>• 运行与分支：目标暂停/恢复、重启、分叉、分叉到 worktree<br/>• 整理与危险区：置顶、标记已/未读、归档/取消归档、重命名、删除 | `compact-session`、`retry-last-turn`、`edit-last-query`、`quote-selection`、`copy-latest-reply`、`export-conversation`、`assistant-feedback-like/dislike`、`pause-goal`/`resume-goal`、`restart-session`、`fork-assistant`、`fork-assistant-worktree`、`pin-session`、`unread-session`、`archive-session`、`rename-session`、`delete-session` |
| 5 | 右侧 `工作台 ⊞` | 分组弹出菜单：自动化、Provider、用量、诊断、历史计划、插件/MCP、工作流、子代理、附件、产物、存储、项目与分组；内核异常时追加「重连」 | `automations-view-topbar-toggle`、`provider-panel-toggle`、`usage-panel-toggle`、`debug-panel-toggle`、`plans-panel-toggle`、`resource-panel-toggle`（以及既有侧栏低频面板直达）；`reconnect-kernel`（故障态另在组 6 可见重连入口） |
| 6 | 最右侧 | 更新语义胶囊（复用 [`app/update_view.rs:106`](../../apps/nibi-desktop-gpui/src/app/update_view.rs#L106) `render_update_topbar_entry`，原 `render.rs:10222` 调用）、主题/设置快捷入口、紧凑状态点（故障态显性提示并可触发重连） | `update_topbar_entry`、`theme-toggle`、`settings-toggle`、`reconnect-kernel`、`status-notice` |

- **四阶段运行指示器**：语义与 [`docs/design/folio-desk-themes.md`](../design/folio-desk-themes.md) 的 `NibiWorkingIndicator` 一致，仅在会话运行期渲染，阶段枚举为 `starting` / `thinking` / `tooling` / `generating`，文案走 i18n 键 `chat.workingPhase.*`。开启减少动效时退化为静态形态，严禁仅靠颜色区分状态。
- **紧凑状态点**：替代现 `max_w(px(420.))` 长文本胶囊；常态仅显示圆点 + 极短状态徽标，完整 `status_text` 通过 tooltip 与 AccessKit `aria_label` 暴露，避免挤占面包屑与操作区。
- **响应式宽度退化**（本规格新增断点约束）：
  - `>= 1280px`：完整显示 6 组与检查器分段文字标签；
  - `960px–1279px`：面包屑省略工作区前缀、分段胶囊可收为图标+`tooltip`/`aria_label`；
  - `480px–959px`（最小窗口 `480px`）：保留侧栏折叠、面包屑、`分享`、`会话 ⋯`、`工作台 ⊞` 与状态点，检查器切换改为覆盖式抽屉，不挤碎顶栏。

## 4. 右侧 4px 可拖拽分隔检查器面板

### 4.1 尺寸与交互契约

- **宽度边界**（本规格新增约束；[`DESIGN.md`](../../DESIGN.md) 仅约定 `4px` 热区与 `2px` 指示条）：默认 `420px`，最小 `320px`，最大 `680px`；窗口宽度不足时动态 clamp 为 `min(680px, max(320px, viewport_width - central_min_width))`（窄屏 `480px–959px` 改走临时抽屉）。
- **分隔手柄**：对齐 [`DESIGN.md`](../../DESIGN.md)「Workspace layout」，在中央列与检查器之间渲染 `4px` 透明点击/拖拽热区（`cursor: col-resize`）；仅在 hover、focus 或 drag 态于热区中央显现 `2px` 高亮指示条（颜色语义对应 [`packages/ui/src/styles.css`](../../packages/ui/src/styles.css) 的 `--color-resize-handle`，不写死色值）。
- **键盘与快捷键**：`toggleSidePane`（默认 `CmdOrCtrl+Alt+b`）开关检查器，`toggleSidePaneFullView`（默认 `CmdOrCtrl+Shift+f`）进入/退出完整视图，`toggleTerminal`（默认 `CmdOrCtrl+j`）切换终端面板。
- **保活策略**：切换检查器分段（文件 / Git / 变更 / 浏览器 / 终端）不销毁正在运行的终端 PTY 或已导航的浏览器标签；关闭检查器时按 `browser_webview_should_show()` 隐藏 WebView2 子 HWND。

### 4.2 拖拽与 WebView2 同步时序

```mermaid
sequenceDiagram
    participant User as "用户指针"
    participant Handle as "inspector.rs (4px 拖拽热区)"
    participant State as "NibiDesktopApp (inspector_width)"
    participant Layout as "render/mod.rs (布局帧)"
    participant WebView as "browser_view.rs::sync_browser_host_layout"

    User->>Handle: mouse_down 开始拖拽
    Handle->>State: 记录 drag_start_x + 初始宽度
    loop 拖拽移动
        User->>Handle: mouse_move
        Handle->>State: clamp(320..=680) 更新 inspector_width
        State->>Layout: cx.notify() 触发重排
        Layout->>WebView: 按新几何重算 WebView2 子 HWND bounds
    end
    User->>Handle: mouse_up 结束拖拽
    Handle->>State: 清理拖拽态并持久化宽度（防抖）
```

## 5. 居中 `rounded-2xl` 模态抽屉层与 WebView2 Airspace 防护

### 5.1 布局与视觉规则

- **不挤压会话区**：原本纵向插入主工作列的所有低频/管理面板（设置、Provider、用量、诊断、历史计划、插件/MCP、上下文、账号、子代理、附件、存储、产物、工作流、项目与分组）统一改为居中 `rounded-2xl` 模态抽屉层叠加在主工作区之上，会话滚动位置与高度完全保持不变。
- **视觉分层**：背景使用半透明遮罩层，对话框容器遵循 [`DESIGN.md`](../../DESIGN.md)（`rounded-2xl`、边框分离、浮层投影语义引用 `packages/ui/src/styles.css` 的 `--nibi-shadow-popover` / `--nibi-shadow-panel`），提供标题栏、可选顶部搜索框、内部独立滚动体（`min-h-0`）与关闭按钮。
- **点击穿透与键盘隔离**：所有模态根元素**必须**调用 GPUI `.occlude()`，防止鼠标事件穿透到底层消息流或侧栏；支持 `Esc` 关闭、蒙层点击关闭与 `Role::Dialog` 无障碍语义。

### 5.2 `browser_modal_blocks_webview` 单一门禁

Windows 嵌入 WebView2 为子 HWND，受 airspace 限制会绘制在 GPUI 浮层之上。因此 [`app/browser_view.rs`](../../apps/nibi-desktop-gpui/src/app/browser_view.rs) 的 `browser_modal_blocks_webview(&self)` 作为唯一隐藏门禁，必须覆盖**全部**浮层、弹出菜单与迁移后的居中模态：

- **既有已覆盖**：`workspace_onboarding`、`share_panel_open`、`external_import_open`、`about_open`、`updater_ui.has_blocking_overlay()`、`preinstalled_tools_open`、`resource_manager.open`、`trajectory_viewer.open`、`feedback_center.open`、`worktree_panel_open`、`worktree_quit_confirm`、`worktree_active_creation.is_some()`、`delete_confirm`、`delete_archived_confirm`、`settings_menu_open`、`model_menu_open`、`workspace_menu_open`、`worktree_ref_menu_open`。
- **本次重构必补**：`session_menu_open`（`会话 ⋯` 弹出菜单）、`workbench_menu_open`（`工作台 ⊞` 弹出菜单），以及迁移至居中模态层的所有面板开关（`provider_panel_open`、`usage_panel_open`、`debug_panel_open`、`plans_panel_open`、`resource_panel_open`、`context_panel_open`、`account_panel_open`、`subagent_panel_open`、`attachment_panel_open`、`storage_panel_open`、`artifact_panel_open`、`workflow_panel_open`、`projects_panel_open`）。推荐收口为单一枚举 `active_modal: Option<ActiveModal>`，消除多个布尔值并发冲突。

```mermaid
flowchart TD
    Base["底层主布局: Sidebar + Conversation + Composer + Inspector"]
    WebView{"browser_webview_should_show()?"}
    Popovers["顶栏弹出层: 会话 ⋯ / 工作台 ⊞ (.occlude())"]
    Modal["居中 rounded-2xl 模态抽屉层 (.occlude())"]
    System["强制更新 / 更新说明 / 关于 / 首次引导 / CUA 横幅"]
    Block["browser_modal_blocks_webview() == true"]

    Base --> WebView
    Popovers -.->|任一打开| Block
    Modal -.->|任一打开| Block
    System -.->|任一打开| Block
    Block -->|隐藏子 HWND| HideWV["隐藏 WebView2 (防 airspace 穿透)"]
    WebView -->|false| HideWV
    WebView -->|true| ShowWV["按 inspector 几何显示 WebView2"]
```

## 6. 宣纸书案草稿欢迎台与立体器物感 Composer 输入卡

### 6.1 草稿欢迎台（`conversation.rs`）

- 在新建任务或无历史消息时呈现宣纸书案欢迎台：顶部轻量纸面光晕（语义引用 `styles.css` 的 `--nibi-paper-wash`），使用 `--font-display` 衬线展示标题（字号严格沿用 `text-ui-*` 体系），下方排列精炼的快捷起手卡（编码/分析/文档等，文案全部走 i18n）与当前工作区/远程连接摘要。
- 避免营销式大留白与装饰性渐变，在最小窗口与短高度屏幕上仍保证 Composer 完整可见且无需滚动即可输入。

### 6.2 立体器物感 Composer 输入卡（`composer.rs`）

- 表面层级引用 `DESIGN.md` 与 `styles.css` 的 `--nibi-shadow-composer`（常态）、`--nibi-shadow-composer-focus`（聚焦环）、`--nibi-shadow-input-inset`（输入内凹）及 `--nibi-shadow-primary-btn`（发送主按钮），禁止在组件内手写多层散装阴影或硬编码色值。
- 结构维持从上到下：
  1. 附件/引用/编辑态 chips 条（保留上传状态机进度、失败重试与取消 `abort`）；
  2. 多行 `Textarea` 输入区（`Enter` 发送、`Shift+Enter` 换行、`↑↓` 提示历史、`Ctrl+V` / `Cmd+V` 即 `modifiers.control || modifiers.platform` 剪贴板长文本粘贴，见 [`app/actions/composer.rs:1042-1046`](../../apps/nibi-desktop-gpui/src/app/actions/composer.rs#L1042-L1046)、`@` mention 与 `/` slash 浮层锚定）；
  3. 底部紧凑工具行：附加文件/图片、worktree 起点切换、模型/模式/思考深度合并入口、受四层门控制的 CUA 常驻入口、发送/停止主按钮。

## 7. 零硬编码中文验收标准与门禁

1. **零硬编码中文门禁**：在 `apps/nibi-desktop-gpui/src/app/render/` 全部 8 个文件（含迁移后的视图代码）内执行扫描（排除注释行与 `#[cfg(test)]` 测试模块），要求面向用户的 UI 字符串中 CJK 硬编码命中数为 **0**；禁止新增 `if self.locale == Locale::ZhCn` 双语内联分支，所有文案统一走 `self.tr(...)` / `i18n::format(...)`。
2. **模块体量与所有权**：原单体 `app/render.rs` 移除或退化为 `render/mod.rs`；各子模块职责单一，无业务 IO 或重复状态副本；`cargo clippy --locked --all-targets -- -D warnings`、`cargo fmt --check`、`cargo test --locked` 全部通过。
3. **顶栏与交互验收**：
   - 6 组顶栏清晰呈现，34 个原条目（含互斥的 `pause-goal`/`resume-goal`）全部有可达入口且功能等价；
   - 四阶段工作指示器随会话状态正确切换 `starting` / `thinking` / `tooling` / `generating`；
   - 拖拽检查器手柄可在 `320px–680px` 平滑缩放（默认 `420px`），hover/focus/drag 显现 `2px` 指示条；
   - 打开任意居中 `rounded-2xl` 模态时，`conversation-scroll` 高度与滚动位置不变，`.occlude()` 拦截下层点击；
   - 嵌入浏览器打开期间弹出 `会话 ⋯`、`工作台 ⊞` 或任意模态抽屉，单测与 Windows 实机均验证 `browser_modal_blocks_webview() == true` 且 WebView2 子 HWND 不穿透；
   - 四套主题 + 高对比 + 减少动效逐项视觉点验（`480px` / `960px` / `1280px+` 宽度无截断破版）。
