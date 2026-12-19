# GPUI 原生壳终端 PTY（W1-09）

实现位置：`apps/nibi-desktop-gpui/src/terminal.rs`（Shell/CWD/环境探测、按键编码、HTTP 链接、ANSI 行模型、`TerminalService` PTY 后端与 `TerminalTab`）、`src/app/actions/terminal.rs`（底部多 tab 终端、侧栏终端、焦点/键盘/粘贴/复制/滚动/链接点击、尺寸同步、面板拖拽与视图渲染）、`src/app/state.rs` + `src/app/render.rs`（状态与入口）、`src/worktree_service.rs`（删除占用检查与终端创建门禁）。

## 1. PTY Host 服务

- 引擎：`portable-pty 0.9`（Windows 走系统 ConPTY，Unix 走 Unix PTY）与 `vt100 0.18.1`（屏幕状态/回滚/单元格样式）。两者均为 MIT，`cargo deny check` 与 `cargo audit` 已通过（仅保留既有 5 条已允许的 unmaintained 警告）。
- 生命周期：`TerminalService::create(cols, rows, cwd?)` 返回 `{ id, shell, cwd, font_family, windows_pty }`；`write`/`resize`/`dispose`/`drain_output`/`list_ids_under_path`/`has_terminals_under_path`/`dispose_all`。`Drop` 时同样 `dispose_all`，避免残留子 shell。
- 输出：每终端有 1,048,576 字节有界队列（超出丢弃最旧字节）；读取线程推送输出并用 `AtomicBool` 合并通知（同一时刻至多一个 `Data` 事件在途，避免 `yes` 类输出引发事件风暴）；`Exit` 事件在 `dispose` 前发出，窗口层收到退出事件后先排空最后输出再移除 tab。
- ConPTY 设备状态查询：Windows ConPTY 启动时会发出 `ESC[6n`，未回复会阻塞 shell 启动。`TerminalTab::process` 跨分片检测 `ESC[6n`（含拆分到两个读取块的序列），窗口层按 `vt100` 当前光标位置回复 `ESC[{row};{col}R`；`TerminalService` 真实 PTY 测试在 stdout 实测到该查询并验证回复后 `echo` 生效。
- `dispose`：标记 `disposed/alive=false`、从表移除、`kill()` 子进程并释放 writer/master；已退出终端在 `dispose` 前不会再被 `list_ids_under_path` 统计或接受输入。
- 字体：读取 `setting.json` 的 `terminalFontFamily`，非空时去重补全等宽回退栈（`SFMono-Regular`、`SF Mono`、`Menlo`、`Monaco`、`Consolas`、`Cascadia Mono`、`JetBrains Mono`、`monospace`），否则使用默认栈。`terminalInheritSystemProfile` 对应的系统终端 profile 探测（iTerm2/Terminal.app/Windows Terminal）尚未移植，字号固定 13px。

## 2. Shell / CWD / 环境探测

- Shell（对齐 `resolveTerminalShell`）：
  - Windows：`pwsh.exe` → `powershell.exe` → `ComSpec` → `cmd.exe`，逐个检查可执行；找不到报 `No usable Windows shell found for terminal startup`。
  - Unix/macOS：`$SHELL` → `/bin/zsh` → `/bin/bash` → `/bin/sh`，先校验可执行（坏 `$SHELL` 不会让启动失败）；找不到报 `No usable shell found for terminal startup`。
- CWD（对齐 `resolveTerminalCwd`）：传入的 `cwd` → `HOME`（Windows 追加 `USERPROFILE`）→ `/`，取首个存在的目录；找不到报 `No usable working directory found for terminal startup`。
- 环境（对齐 `resolveTerminalEnv`）：
  - `TERM=xterm-256color`；`COLORTERM` 非空保留否则 `truecolor`；仅当原 `TERM=dumb` 且 `CI=1` 时移除 `CI`；
  - `LANG`/`LC_CTYPE` 缺失或为 `C`/`POSIX` 时补 UTF-8（macOS `en_US.UTF-8`，其他 `C.UTF-8`）；`LC_ALL` 存在且为 `C`/`POSIX` 时同样替换，缺失不新增；已有任意 UTF-8 locale（`LC_ALL`/`LC_CTYPE`/`LANG`）时沿用；
  - macOS 在 `PATH` 末尾补 `/opt/homebrew/bin`、`/opt/homebrew/sbin`、`/usr/local/bin`、`/usr/local/sbin`、`/usr/bin`、`/bin`、`/usr/sbin`、`/sbin`，保留原顺序并去重；
  - Windows 设置 `POWERSHELL_UPDATECHECK=Off`（避免 PowerShell 7.6 交互式更新提示在 ConPTY 下崩溃）。

## 3. 终端模型、输入与链接

- `TerminalTab`：持有 `vt100::Parser`（1,000 行回滚（对齐 xterm 默认量级））、行列数、启动 cwd/shell/字体、滚动偏移与退出码；`resize` 同步 parser 尺寸；`scroll_by` 在 `0..=scrollback_len` 内钳制并重应用；`row()` 把单元格解析为带字节 range 的文本/样式段与列到字符映射。
- ANSI 样式：解析默认/16 色/256 色（16–231 颜色立方体、232–255 灰阶）/24 位 RGB；`bold` 对 0–7 前景提亮为 bright；`inverse` 交换前景/背景；保留 `bold/dim/italic/underline`；光标格用 `cursor`/`cursor_accent`；宽字符跳过续格并映射到同一字符。
- 主题：`ThemeKind::Light`/`Mist` → 浅色终端 token，`Dark`/`Obsidian` → 深色终端 token（取值与 `packages/ui/src/styles.css` 的 `--color-terminal-*` 一致，含 ANSI 16 色与光标色）；主题切换后下一帧即按新主题重绘全部单元格。
- 键盘编码（`encode_terminal_key`）：`Enter`/`Tab`/`Shift+Tab`/`Backspace`/`Esc`/`Insert`/`Delete`/`Home`/`End`/`PageUp`/`PageDown`/方向键/F1–F12；方向键/Home/End 支持应用光标模式（`ESC O x` vs `ESC [ x`）与 Ctrl/Alt/Shift 修饰参数（如 Ctrl+↑ → `ESC[1;5A`）；`Ctrl+字母` 控制字符与 `Alt` 前缀；`key_char` 优先（Shift/Option/AltGr 与 `prefer_character_input`）；平台修饰键组合不发送给 shell。
- 粘贴/复制：`Cmd/Ctrl+V` 读取剪贴板文本，终端开启 bracketed paste 时包裹 `ESC[200~…ESC[201~`；`Ctrl+Shift+C`（macOS 另有 `Cmd+C`）把当前屏幕文本写入剪贴板；`Shift+PageUp/PageDown` 按屏滚动回看。
- 链接：`extract_http_links` 对齐旧 `findHttpLinksInTerminalText`（`\bhttps?://` 忽略大小写，遇空白/`<>"'\`` 终止，去掉尾部 `.,;:!?` 并在闭合 `)]}` 多于对应开括号时循环剥离）；`terminal_link_at` 跨折行拼接屏幕行并按单元格定位；渲染时对命中的链接加下划线；左键点击经 `account::open_url` 打开系统浏览器（仅允许 http/https）。

## 4. 窗口层与交互

- 底部终端面板（顶栏「终端」按钮切换）：
  - 多 tab：首次打开懒创建；新 tab 取当前最小空位编号（关闭后复用空位）；标题 `项目名`/`项目名 N`（编号 1 不加后缀）；关闭非最后 tab 会 `dispose` 并回退到相邻 tab；手动关闭最后一个 tab 或「收起」只隐藏面板并保活 PTY（与 Node 旧行为一致）；tab 数 >1 时显示关闭 `×`。
  - 面板顶部 5px 拖拽条调整高度（120px 起，窗口高度 −180px 上限）；内容区固定 8px padding，按可用宽高与 8px/18px 单元格估算 `cols/rows` 并调用 `tab.resize` + `service.resize`；焦点在终端时顶边高亮。
  - PTY `Exit`：多 tab 时移除退出 tab 并按需回退 active；最后一个 tab 退出则关闭面板并清除 tab（与手动关闭不同，不保活）；退出前最后输出先送入解析器。
  - 错误（如 `worktree.removing`、无可用 Shell）显示在面板内错误条，可关闭提示并用 `+`/「新建终端」重试。
- 侧栏终端（侧栏底部终端图标切换）：
  - 单会话右侧浮层（396px 宽，覆盖窗口右侧全高）；隐藏不 dispose，再次打开复用；`新会话`/`重新启动` dispose 旧会话并新建；`关闭` dispose 并收起；进程退出时保留最后画面并在底部显示退出码与「重新启动」按钮。
- 工作区隔离：切换工作区（`switch_workspace`）时关闭面板/浮层并 `dispose` 当前工作区全部底部/侧栏终端，清空 scrollback 与边界缓存；新工作区按需新建终端。与 Node 在仍打开的 workspace tab 间保活隐藏终端不同，GPUI 当前无 workspace tab 概念，采用切走即释放以避免残留 PTY 占用旧目录。
- 退出清理：`shutdown_for_quit` 调用 `terminal_service.dispose_all()` 并清空 tab；`TerminalService::drop` 兜底。
- 焦点与事件：内容区 `track_focus`；点击内容区聚焦终端并做链接命中；键盘事件在终端聚焦时优先消费；滚轮以像素余量累计（`ScrollDelta::Pixels`）或按行滚动，偏移上限为回滚行数。

## 5. 与受管 Worktree 的联动

- 删除 worktree（`remove_worktree`）：在任务占用检查之后、dirty 预检之前调用终端占用检查（`TerminalService::has_terminals_under_path`，按启动 cwd 比较并走 realpath 别名归一）；有终端时返回 `worktree-in-use/terminal`（中文提示「worktree 中仍有打开的终端，已保留。」），不卸载会话、不改动目录。
- 终端创建门禁：`TerminalService::create` 解析 cwd 后调用 `WorktreeService::is_removing_path`（删除租约，词法 + realpath 归一）；命中时返回 `worktree.removing`，窗口层映射为「worktree 正在删除中。无法在此目录启动终端。」。
- 窗口装配用 `Weak` 互持，避免 `WorktreeService ↔ TerminalService` 引用环。

## 6. 验证

- `cargo fmt`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked` 通过：**192 passed / 3 ignored**；fake-kernel 契约 **6 passed**。
- `cargo deny check`：advisories/bans/licenses/sources 全部 ok；`cargo audit`：0 漏洞，5 条既有已允许 unmaintained 警告。
- 新增/覆盖测试：
  - `terminal::tests` 10 项：四主题/ANSI 16 色与 256 色立方体/灰阶/bold 提亮/inverse/RGB；Shell 优先级与回退（Windows/Unix）、坏 `$SHELL`、CWD 回退；环境探测（TERM/COLORTERM/CI+TERM=dumb/locale/LC_ALL 存在性/macOS PATH 去重/Windows `POWERSHELL_UPDATECHECK`）；字体栈与 Windows build 解析；HTTP 链接裁剪与括号平衡（含中文前缀字符下标）；按键编码表（特殊键/应用光标/修饰参数/Ctrl/Alt/AltGr/平台键）；vt100 行样式、光标、回滚、链接命中、DSR 跨分片检测与响应；输出缓冲上限；真实 PTY 端到端（ConPTY/Unix PTY 创建、写入 `echo` 输出、DSR 启动握手、resize、`exit` 产生退出事件、按 cwd 查询占用、退出后不再统计、dispose 后写入失败）；受阻 cwd 拒绝且不产生终端记录。
  - `app::actions::terminal::tests` 1 项：链接范围内下划线高亮分段且不污染普通文本。
  - `worktree_service::tests::new_task_creates_worktree_reserves_row_and_sends_trusted_payload` 增加终端占用断言：`remove_worktree` 返回 `worktree-in-use/terminal` 且 worktree 目录保留，清除占用后可继续原有删除流程。
- 尚未自动化/边界：
  - 无头 GPUI 测试尚未覆盖真实窗口的按钮点击、拖拽调高、焦点切换、侧栏浮层几何与滚动行为，需后续无头 GPUI 或真机验收；
  - 未实现鼠标上报（vim/htop 鼠标模式）、终端选区/行选择复制（当前复制为整屏文本）、OSC 8/OSC 52 序列、终端标题上报、搜索、链接悬停手型光标、其他 DSR 查询（仅 `ESC[6n`）；
  - `windows_pty.buildNumber` 未探测（结构保留 `backend: "conpty"`，`buildNumber: null`；GPUI 无 xterm ConPTY 版本分支，不消费该值）；
  - 系统终端字体/配色 profile 探测（iTerm2/Terminal.app/Windows Terminal）与 `terminalFontSize` 配置未移植；
  - 侧栏终端为独立右侧浮层，尚未并入完整 Side pane tab 体系（AC-P1-08 的 Side pane 全 tab 仍归 W1-10/后续）；
  - 远端工作区（SSH/WSL/Docker/Source Server）终端属 W3-01，未在本切片实现。
