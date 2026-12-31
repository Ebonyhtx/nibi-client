# GPUI 原生壳完整化（W2-01）

> 分支：`feat/gpui-desktop`  
> 对应计划：`W2-01`（原生壳完整），承接 `W0-04`/`W0-05`/`W0-06` 与 `W1-12`，后续多窗口协调归 `W3-06`，完整设置分区归 `W2-02`。

## 1. 范围与结论

W2-01 在 `apps/nibi-desktop-gpui` 落地原生壳系统集成：

- Windows 系统托盘（Win32 `Shell_NotifyIconW` 隐藏窗口 + 嵌入式 ICO 图标 + 右键菜单 + 左键/双击唤回 + `TaskbarCreated` 重建）、关闭到托盘策略与 Linux 首次启动迁移标记；macOS/Linux 无托盘宿主时 fail-closed。
- 应用菜单：macOS 原生菜单栏（App 菜单 + Services 子菜单）与 Windows/Linux 窗口内 `AppMenuBar`（`GlobalState::set_app_menus`），File/Edit/View/Window/Help 本地化菜单与快捷动作。
- 25 条快捷键命令表：绑定串解析/序列化、用户覆盖解析、保留键与物理等价冲突检测、抢绑/追加/替换/删除/清除/恢复默认、平台按键标签、GPUI `Keystroke` 互转与设置面板录制/冲突确认；动态重建 keymap 并保留 gpui-component 内置绑定。
- 窗口尺寸/缩放：`desktopWindowSize`（默认 1200×800、最小 480×640、按工作区 clamp、最大化只存恢复尺寸、250 ms 防抖与陈旧定时器取消）与 `desktopZoomLevel`（-3..=5、步进 1.1），缩放作用于壳内全部 `px` 字面量、`ui_px`/`code_px` 与 `rem` 基准。
- `powerSaveBlocker` 等价能力：`keepAwakeWhileRunning` 经 `App::prevent_idle_sleep` 持有 `ActivityGuard`，关闭/退出/失败安全释放。
- 任务通知：终态跃迁与阻塞交互（permission / userInput / plan approval）通知编排、3 秒去重、最多 100 个活动通知上限、3 秒声音路由（完成/确认/出错）、通知总开关与声音子开关、窗口聚焦抑制系统通知但保留声音、系统通知点击唤回并打开会话。
- Windows 任务栏未读角标（`ITaskbarList3::SetOverlayIcon`）：未读数量取当前工作区未归档未读任务数，通知总开关关闭时清零；抗锯齿预乘 BGRA 红点（4× 超采样，Win10/Win11 落点按系统 build 切换）。
- 关于（版本/版权/构建信息/Apple Silicon 优化说明）、帮助菜单导出日志、检查更新入口（当前仅给出本地化版本提示，不联网、不伪称已检查）。
- 设置面板新增「系统与通知」与「键盘快捷键」区域（托盘/保活/通知/提示音/缩放/快捷键录制与恢复）。

**说明**：旧 Electron 的 `desktopWindowLifecycle` 多窗口协调、macOS Dock 角标、Linux LauncherEntry 角标与 Linux StatusNotifierItem 托盘宿主本轮未接平台桥，均保守 fail-closed 并在 §10 列出边界。

## 2. 托盘与关闭到托盘（`src/native_shell.rs`）

### 2.1 关闭决策

纯策略 `resolve_window_close_action` 的优先级：

1. `explicit_quit`（托盘退出/菜单退出）或 `worktree_quit_allow`（用户已确认退出）→ `Quit`。
2. 受管 worktree 正在创建（`worktree_service.creating_count() > 0`）→ `ShowWorktreeQuitConfirm`（沿用 W1-08 确认浮层）。
3. 平台支持关闭到托盘且设置开启 → `HideToTray`；否则 `Quit`。

平台支持判定 `resolve_close_to_tray_supported`：Windows = 托盘创建成功；Linux = 托盘就绪且能力探测通过（GPUI 尚未接入 StatusNotifierItem 宿主，运行时恒为 false）；macOS/其他 = false。`effective_close_to_tray_setting` 在 Linux 未完成迁移时返回 false（旧桌面迁移口径）。

`install_worktree_quit_guard` 的唯一 `on_window_should_close` 回调改为调用 `handle_window_close_request`：

- `HideToTray`：`ShowWindowAsync(SW_HIDE)` 隐藏 GPUI 窗口、标记 `hidden_to_tray`、停止未触发的尺寸防抖、`handle_window_state_changed(false, false)` 并返回 `false` 阻止关闭；若隐藏失败则回退为真正退出（不会隐藏失联）。
- `Quit`：标记 `window_closing`、取消尺寸防抖、返回 `true` 交给 GPUI 关闭；`window_closing` 同时阻止其后任何设置写盘。

### 2.2 Windows 托盘实现

- 隐藏顶层窗口（`WS_OVERLAPPED`，不显示）：`RegisterClassW` + `CreateWindowExW`，窗口过程处理：
  - `WM_APP+1` 托盘回调：`WM_LBUTTONUP`/`WM_LBUTTONDBLCLK` → 发送 `TrayEvent::Activate`；`WM_RBUTTONUP`/`WM_CONTEXTMENU` → 弹出原生 `TrackPopupMenuEx` 菜单并把选中的 `TrayCommand` 发回 GPUI 主线程。
  - `TaskbarCreated`（`RegisterWindowMessageW`）→ explorer 重启后重新 `NIM_ADD`。
- 图标：优先用 `LoadImageW` 从可执行文件嵌入的 ICON 组资源（`build.rs` winresource 的 ID=1，系统按 DPI 选尺寸）加载；失败时解析嵌入的 `packages/desktop/build/icon.ico` 目录选最大尺寸条目 → `CreateIconFromResourceEx`（测试覆盖 ICO 解析）；再失败回退到 16×16 品牌蓝圆点 `CreateIconIndirect`。
- `NOTIFYICONDATAW`：`NIF_MESSAGE | NIF_ICON | NIF_TIP`，回调消息 `WM_APP+1`，tooltip 来自 `tray.tooltip`（`NIBI`）；语言切换时 `NIM_MODIFY` 更新 tooltip 与菜单文案。
- 托盘菜单模型 `tray_menu_entries(locale, production_flavor)`：`打开 NIBI` / 分隔 / `新建任务` / `打开工作区` / 分隔 / [`检查更新`（仅 production）] / `关于 NIBI` / `导出日志` / 分隔 / `退出`。左键点击与菜单项都先 `show_main_window`，再执行对应动作；`Quit` 走 `quit_application`（`explicit_quit=true`、`worktree_quit_allow=true`、移除窗口并 `cx.quit()`）。
- 托盘事件经 `smol::channel` 送入 GPUI 主线程，由 `spawn_tray_listener` 消费；`Drop` 时 `NIM_DELETE`、`DestroyWindow`、`DestroyIcon`。
- 托盘创建失败（Windows）只记日志并保持 `tray=None`，关闭窗口按 fail-closed 直接退出。

### 2.3 Linux 迁移与平台边界

- 启动时若平台为 Linux 且 `closeToTrayLinuxMigrationInitialized != true`：写入 `closeToTrayOnWindows=false` 与 `closeToTrayLinuxMigrationInitialized=true`（写入失败仅记录日志，内存态仍回退为不可用）。
- Linux 不创建托盘（`Tray::create` 返回 `None`），关闭窗口直接退出；没有隐藏后无法唤回的风险。

## 3. 应用菜单（`src/app/menus.rs`、`src/app/actions/native_shell.rs`）

- 菜单模型 `build_application_menus(locale, zoom_level, production)`：
  - macOS App 菜单（`NIBI`）：`关于 NIBI`、[生产包] `检查更新`、分隔、`服务`（`MenuItem::os_submenu(SystemMenuType::Services)`）、分隔、`退出 NIBI`。GPUI 没有 hide/hide others/unhide/quit 等系统角色，隐藏/显示角色项未伪造，保留退出自定义动作。
  - File：新建任务（`NewTask`）、打开工作区（`OpenWorkspace`）、分隔、关闭窗口（`CloseActiveContext`，与旧桌面「快捷键先进入 workspace 状态机」一致）。
  - Edit：撤销/重做/剪切/复制/粘贴/全选，使用 gpui-component input 的 `Undo/Redo/Cut/Copy/Paste/SelectAll` 并映射 `OsAction`。
  - View：切换全屏（`ToggleFullScreen`）、分隔、放大/缩小/实际大小（`ZoomIn/ZoomOut/ResetZoom`，根据缩放上下限禁用）。
  - Window：最小化（`MinimizeWindow`）。
  - Help：非 macOS 显示 `关于 NIBI` + [生产包] `检查更新` + 分隔，三平台均有 `导出日志`（macOS 关于/检查更新在 App 菜单）。
- 刷新入口 `refresh_application_menus`：同时调用 `App::set_menus`（macOS 原生 NSMenu）与 `GlobalState::set_app_menus` + `AppMenuBar::reload`（Windows/Linux 窗口内菜单栏），随后通知重绘。语言切换、缩放级别变化、快捷键 keymap 重建时刷新；录制快捷键时 keymap 移除壳绑定并同步刷新菜单，避免 macOS 菜单旧快捷键在录制中触发命令。
- Windows/Linux 在 `main-workspace` 顶部渲染 `AppMenuBar`（高 28 px，工具栏之上）；macOS 不渲染窗口内菜单栏。
- 生产身份 `is_production_flavor`：`NIBI_PRODUCT_FLAVOR`（production/preview）优先，否则 `NIBI_ENV == production`；开发/预览包隐藏 `检查更新` 入口（与旧桌面 Preview 口径一致）。

## 4. 快捷键（`src/shortcuts.rs`、`src/app/actions/native_shell.rs`）

### 4.1 命令表与绑定格式

25 条命令缺省绑定与旧 `packages/shared/src/shortcutCommands.ts` 一致：`openCommandCenter`（`CmdOrCtrl+k`、`CmdOrCtrl+Shift+p`）、`openSettings`、`findInTask`、`toggleSidebar`、`switchTheme`、`toggleTerminal`、`toggleSidePane`、`toggleSidePaneFullView`、`previousConversation`/`nextConversation`、`navigateBack`/`navigateForward`、`openModelMenu`（`Ctrl+m`）、`cycleSessionMode`、`cycleThoughtLevel`、`newTask`、`openWorkspace`、`closeActiveContext`、`zoomIn/Out/ResetZoom`、`composerSend`（`Enter`，Composer 作用域）、`composerInsertNewline`（`Shift+Enter`，Composer 作用域）、`toggleInterfaceMode`、`openOnboarding`。

- 解析/序列化：修饰键 `CmdOrCtrl`/`Ctrl`/`Alt`/`Shift`/`AltGr`（禁止重复/未知修饰），键为单字符白名单 `[a-z0-9[\]=\-,./;'\\`]` 或命名键 `F1–F12`/`ArrowUp|Down|Left|Right`/`Home`/`End`/`PageUp`/`PageDown`/`Delete`/`Insert`/`Enter`；`Plus`/`Equal`→`=`、`Minus`→`-`。合法绑定的规范序列化固定修饰顺序。
- 生效表 `resolve_effective_bindings`：未覆盖 → 默认；显式空数组 → 未分配（不再回退默认）；非空但全部非法 → 回退默认并记日志；部分非法 → 过滤非法项并记日志；未知命令键忽略但在写回时保留。
- 冲突 `check_shortcut_binding_conflict`：全局作用域保留键（`CmdOrCtrl+C/V/X/Z/A/Y/S/P/L`、`CmdOrCtrl+Shift+z`、`CmdOrCtrl+r/Shift+r/Shift+i/Shift+j/Shift+c`、`F1–F12`、`CmdOrCtrl+F1–F12`、`CmdOrCtrl+Shift+F1–F12`、方向键、`Enter`）；macOS 任意作用域额外保留 `CmdOrCtrl+m`；同作用域其他命令占用按平台物理等价（Windows/Linux：`CmdOrCtrl`/`Ctrl`/`AltGr` 归一为主修饰，`Alt`/`AltGr` 归一为 Alt；macOS：`CmdOrCtrl`/`AltGr` 为主修饰，`Ctrl` 独立）。
- 编辑操作：`build_overrides_after_steal`（原命令让出物理等价键，被抢命令写入显式空数组或剩余键）、`build_overrides_after_append`、`build_overrides_with_binding_at`、`build_overrides_without_binding_at`、`build_overrides_cleared`、`build_overrides_restored_default`（恢复默认前检查所有默认键是否被占用）。
- 展示：macOS 用符号 `⌃⌥⇧⌘` + 空格分隔、`=` 显示 `+`；Windows/Linux 用 `Ctrl+Alt+Shift` + `+` 分隔，单字符大写。

### 4.2 GPUI 集成与录制

- `to_gpui_keystroke` 将持久化绑定转成 `KeyBinding::load` 识别的串（`CmdOrCtrl`→`secondary`，命名键转小写 GPUI 键名）；`record_shortcut_binding` 将 `KeyDownEvent` 的 `Keystroke`（`ShortcutKeyInput::from_gpui`）转回规范绑定，长按（`is_held`）与纯修饰键返回 Pending；无修饰可打印键返回 `InvalidNoModifier`，不支持的键返回 `InvalidKey`，macOS 上 `Ctrl` 与 `Platform` 同时按下视为不支持。
- keymap 重建 `rebuild_shortcut_keymap`：先快照当前 keymap 中非壳 action 的绑定（保留 gpui-component Input/Textarea/Menu 等内置绑定），清空后重绑；录制态不注册任何壳快捷键；全局快捷键绑定不加 context（输入框内仍可用），纯 `Shift+可打印单字符` 绑定加 `!Input` 避免吞输入框大写字母；Composer 作用域命令不注册 keymap（见 §10 边界）。
- 设置面板快捷键区：25 条命令逐行显示作用域、绑定按钮（点击按该槽位重录）、移除、添加、恢复默认、清除；录制面板显示命令/预览/错误/占用者与「仍要绑定」「取消」；同命令物理等价重复在录制入口拒绝（替换时跳过目标槽位），占用冲突给出二次确认后执行抢绑；录制态 `Esc` 取消、`Backspace` 恢复默认（若默认键被占用则提示并拒绝）。根元素 `capture_key_down` 在录制时拦截按键并 `stop_propagation`。
- 命令执行映射：打开设置、聚焦会话搜索、切换侧栏、切换主题、切换底部终端、切换侧栏终端、上一个/下一个可见任务、打开模型菜单、循环会话协作模式、循环思考档位、新建任务、打开工作区、关闭当前上下文（关于 → 设置 → 侧栏终端 → 底部终端）、放大/缩小/重置缩放、切换首次引导浮层。当前原生壳尚未迁移的命令（命令中心、完整视图、前进/后退、编程/办公模式切换）显示本地化「尚未迁移」状态提示，不伪装完成。

## 5. 窗口状态与缩放（`src/window_state.rs`）

- 启动 bounds：`setting.json.desktopWindowSize`（默认 1200×800，最小 480×640）按主显示器 `visible_bounds()` 工作区尺寸 clamp；`maximized` 以 `WindowBounds::Maximized(恢复尺寸)` 启动并居中恢复 bounds；`WindowOptions` 同时设置最小窗口尺寸。
- 持久化：`observe_window_bounds` 监听；最大化状态变化立即写入 `desktopWindowSize`，普通 resize 250 ms 防抖；快速变化时用 generation 取消旧定时器；最大化/全屏只保存普通恢复尺寸，不把最大化后的工作区尺寸写回；隐藏到托盘/退出/关闭时递增 generation，取消未触发写入，退出路径不再发异步设置写。
- 缩放：级别 -3..=5（步进 1.1），持久化到 `desktopZoomLevel`；渲染前设置线程局部缩放因子，`app::px` 统一乘缩放因子（壳内全部字面量 `px(...)`、`ui_px`、`code_px` 与 `set_rem_size` 同步缩放），保存后当帧生效；菜单/设置面板禁用边界按钮。

## 6. Keep awake（`powerSaveBlocker` 等价）

- `keepAwakeWhileRunning` 为 true 且未关闭/退出时调用 `cx.prevent_idle_sleep("NIBI keep awake while running")`，等待异步结果并持有 `ActivityGuard`；重复调用由 `keep_awake_pending` 去重。
- 关闭开关、退出、`shutdown_for_quit` 时释放 guard；平台不支持或返回错误时记录日志并保持运行，不阻塞启动或设置切换。

## 7. 任务通知与声音路由（`src/task_notifications.rs`）

### 7.1 通知来源与文案

- 终态通知：首次 live `sessions-index` 快照仅建立基线；之后同一会话 `completedSuccess`/`completedInterrupted`（→ 完成）或 `error`（→ 失败）相对基线终态状态变化才触发；文案 `notification.completed` + `任务：{title}`/`notification.taskWithTitle` 或回退 `notification.completedBody`，失败同理回退 `notification.error`。
- 阻塞交互通知：conversation snapshot 首次（或切换会话）只记录 `interactionId` 基线；同会话后续新增 `interactionId` 才通知；`workspaceHookReview` 不通知；`permission` → `permission_request`（正文 `payload.summary.trim()` 或任务标题回退）；计划审批（`toolName == "ExitPlanMode"`，或 `schema.interaction == "plan_approval"` / `schema.toolName == "ExitPlanMode"`）→ `elicitation_request` + `notification.planApprovalRequired/Body`；其余 userInput → `elicitation_request`（正文 `payload.prompt.trim()` 或任务标题回退）。解析兼容顶层 `kind` 与 `payload.kind`。
- 文案必须本地化且 title/body 非空，否则拒绝展示并记日志。

### 7.2 去重、声音与展示

- 去重窗口 3 秒，键为 `status:target`；`permission_request`/`elicitation_request` 的 target 取 `requestId.trim()`（为空回退 `taskId`），其余取 `taskId`。
- 偏好存 `setting.json` 的 `taskNotificationEnabled` / `taskNotificationSoundEnabled`（默认 true）；旧桌面 localStorage 的两个键不再读取。总开关关闭时同时不展示系统通知、不播声音、未读角标清零，并清空去重表与交互基线。
- 声音映射：完成 → 短促提示、`permission_request`/`elicitation_request` → 确认提示、失败 → 错误提示、`feedback_update` → 静音。非阻塞播放：Windows `MessageBeep`（`MB_OK` / `MB_ICONASTERISK` / `MB_ICONHAND`），macOS `afplay` 系统音（Glass/Ping/Basso），Linux `canberra-gtk-play`（complete/message/dialog-error）；失败静默忽略。未引入音频解码依赖，不使用旧 mp3 资源。
- 窗口聚焦（`window_active`）时抑制系统通知但保留声音；通知标签 `nibi-task-<pid>-<seq>` 映射 `taskId`，最多保留 100 个活动通知，超出时 `dismiss_system_notification` 最旧一条并清理映射；点击通知（`on_system_notification_response`）唤回主窗口（`show_main_window`）并在会话仍存在时 `activate_session`。

## 8. 未读角标（`src/native_shell.rs`、`src/task_index.rs`）

- 计数：`TaskIndex::unread_count()` 统计当前工作区未删除任务中未归档的未读会话数（与侧栏蓝点同源）；`taskNotificationEnabled=false` 时角标按 0 处理。
- Windows：`ITaskbarList3::SetOverlayIcon`，标签 `badge_overlay_label`（0 → 移除，1–9 数字，>9 → `9+`），无障碍描述 `"{label} unread tasks"`（0 时清空）。图标为预乘 alpha BGRA 红点（RGB 229/57/53），4× 超采样抗锯齿；`RtlGetVersion` build ≥ 22000 用 Win11 居中落点（center 8、radius 3.5），否则 Win10 右下锚定（center 11.25）；原生 HICON 以 32×32 表示生成以兼顾高 DPI。
- 多窗口：当前单窗口，未读数由当前窗口上报；纯函数 `max_window_unread_count` 已按「多窗口取 max 不求和」口径保留单测，多窗口聚合随 `W3-06`。
- 边界：macOS Dock badge 与 Linux LauncherEntry 没有 GPUI 平台桥，本轮不显示；不伪造 `app.setBadgeCount` 等价行为。

## 9. 关于 / 检查更新 / 导出日志 / 设置面板

- 关于（`src/about.rs` + `render.rs` 模态浮层）：标题、`版本 {version}` / `version {version}`、版权年份（UTC 当前年份，纯函数 `current_year_from_unix_seconds` 跨年测试）、macOS arm64 才显示 Apple Silicon 优化说明、提交/构建时间/环境（缺失显示 `unknown`，来自 `NIBI_BUILD_COMMIT`/`NIBI_BUILD_TIME`/`NIBI_ENV` 编译期可选变量）；`OK` 关闭。入口：菜单/托盘 `关于 NIBI`。
- 检查更新：菜单/托盘入口（生产包）显示本地化状态提示（当前版本 + 自动更新器后续切片接入），本轮不发起网络请求、不声称已检查或下载。
- 导出日志：复用既有 `export_logs`（脱敏导出到 `<data_base>/.nibi/export-log/...`），入口在 Help 菜单与托盘。
- 设置面板「系统与通知」：关闭到托盘（带平台说明）、运行时保持唤醒、任务通知总开关、通知提示音（总开关关闭时禁用）、界面缩放（缩小/放大/重置 + 当前百分比）；「键盘快捷键」：标题、全部恢复默认、录制/冲突确认与 25 条命令行、提示文案。设置项写入 `setting.json` 并立即生效。

## 10. 边界与有意未做

- **多窗口协调**：GPUI 当前只开一个主窗口；窗口聚合、多 tab、多窗口未读 max 聚合与 per-window 状态归 `W3-06`。
- **macOS Dock / Linux Launcher 角标**：未接平台桥（不引入 gtk3/AppKit 依赖），仅完成纯逻辑计数与 Windows Taskbar overlay。
- **Linux 托盘**：未接 StatusNotifierItem/DBus 宿主，托盘恒不可用；Linux 首次启动仍按旧桌面语义写入 `closeToTrayOnWindows=false` 与迁移标记，关闭窗口直接退出。
- **macOS App 菜单系统角色**：GPUI 菜单模型只有 `Services` OS 子菜单与 Edit `OsAction`，没有 hide/hide others/unhide/quit 等角色；未伪造系统隐藏项，退出走自定义动作。
- **Composer 作用域快捷键**：25 条命令的默认值、覆盖、冲突检测与设置 UI 全部保留；但 GPUI `Textarea` 目前由 `submit_on_enter` 原生处理 `Enter`/`Shift+Enter`，未将可配置的 Composer 绑定注入输入框键位路由。
- **未迁移命令**：命令中心、侧栏面板完整视图、前进/后退、编程/办公模式切换在原生壳尚无对应 UI，快捷键触发时给出本地化提示；`OpenOnboarding` 映射到既有首次引导浮层。
- **系统声音与旧 mp3**：声音路由使用平台系统提示音而非旧桌面三段 mp3 资产，音色与旧版不同；未引入音频解码依赖。
- **检查更新**：仅入口与提示，自动更新器/下载/安装不在本轮。
- **真机 UI 点验**：本地仅完成纯逻辑单测、编译与 clippy；托盘鼠标交互、任务栏红点 DPI 观感、系统通知点击与键盘录制未在真实窗口后人工点验（无头测试未启用 GPUI `test-support`），列入真机验收项。

## 11. 验证与测试

```bash
cd apps/nibi-desktop-gpui
cargo fmt
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo deny check
cargo audit
```

结果（2026-12-20）：

- `cargo fmt`：通过。
- `cargo clippy --locked --all-targets -- -D warnings`：通过。
- `cargo test --locked`：单元测试 260 passed / 0 failed / 3 ignored；fake-kernel 契约 7 passed。较 W1-12 的 233 passed / 3 ignored 增加 27 项：shortcuts 9、window_state 3、about 2、task_notifications 5、native_shell 6（含 Windows ICO 解析）、menus 2；settings 与 task_index 既有用例扩展断言。
- `cargo deny check`：advisories/bans/licenses/sources ok（既有 duplicate 警告）。
- `cargo audit`：5 条既有 unmaintained 警告，无新漏洞。
- 依赖变更：直接依赖新增 `raw-window-handle = "0.6"` 与 Windows 目标直接依赖 `windows = "0.62"`（启用 `Wdk_System_SystemServices`、`Win32_Foundation/Graphics_Gdi/System_Com/System_Diagnostics_Debug/System_LibraryLoader/System_SystemInformation/UI_Shell/UI_WindowsAndMessaging`，复用锁文件既有 `windows 0.62.2`，未引入新 crate 版本）；`Cargo.lock` 仅新增这两条直接依赖引用。
- 本地未跑旧仓全量/受影响测试，按项目纪律交由 GitHub Actions；GPUI 三平台 CI（`gpui-desktop.yml`）核验结果见提交后的 CI 记录。
