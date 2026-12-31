# GPUI 原生壳工作区选择与最近项目（W1-06）

实现位置：`apps/nibi-desktop-gpui/src/workspace.rs`（解析、持久化、原生目录选择）、`src/settings.rs`（`update_if_changed` 原子读改写）、`src/app/state.rs`（启动解析）、`src/app/actions/workspace.rs`（选择/打开/移除/跳过引导）、`src/app/actions/kernel.rs`（切换工作区校验与持久化）、`src/app/render.rs`（工作区菜单、最近项目移除、首次启动引导浮层）。

## 1. 启动解析

`workspace::resolve_startup_workspace(settings, requested, fallback)` 按以下顺序决定初始工作区：

1. **显式启动路径**：`--open-workspace <path>`、`nibi://workspace/open?path=...` 深链、`NIBI_WORKSPACE` 环境变量中通过 `launch::is_valid_local_workspace_directory` 的目录（非空、无 NUL、非 UNC/网络路径、绝对路径、存在目录）。
2. **上次活动工作区**：`setting.json.lastActiveWorkspace`（`kind:"local"`）仍存在时恢复。
3. **旧字段回退**：
   - 缺少 `lastActiveWorkspace` 时，按 `lastWorkspaceSession` 的本地条目与 `lastActiveTabIndex` 恢复；索引缺失时依次回退到其余有效本地条目；
   - 再回退 `recentProjects` 中第一个有效本地目录。
   - 远端条目（`kind:"remote"`）在当前 GPUI 壳中不打开，但仍保留在文件里，不删除。
4. **首次启动 / 无有效历史**：回落到 `fallback` 并置 `onboarding = true`。`fallback` 优先为 Electron 同款 app-managed conversation 工作区 `<dataBaseDir>/.nibi/workspace/default`（自动创建，不写入最近项目），构造失败才退回旧的 `default_workspace()`。

非首次启动时会把当前工作区写回 `setting.json`；不展示引导的启动不会产生无效路径探测副作用（UNC 在文件系统探测前拒绝）。

## 2. 原生目录选择

- `workspace::pick_workspace_directory(Some(current))` 调用 `rfd::FileDialog::new().set_title("选择工作区文件夹").set_directory(current).pick_folder()`，选择结果再经 `valid_workspace` 校验并规范为绝对路径；取消或无效路径不改变当前工作区与设置。
- 依赖 `rfd = { version = "0.18", default-features = false, features = ["xdg-portal"] }`：
  - Windows：现代 `IFileOpenDialog`（`FOS_PICKFOLDERS`，内部 `CoInitializeEx` STA）；
  - macOS：`NSOpenPanel`（`canChooseDirectories=true`、`canChooseFiles=false`，默认 `canCreateDirectories=true`，与 Electron `createDirectory` 对齐）；
  - Linux：XDG Desktop Portal（`xdg-portal` 特性；无 portal 时回退 zenity）。
- 选择器入口：首次启动引导主按钮「选择文件夹…」、左下角工作区菜单首项「打开文件夹…」。

## 3. 首次启动引导

- 仅在无有效本地工作区历史（且没有显式启动路径）时，在窗口最上层渲染绝对定位欢迎浮层：说明选择一个本地文件夹作为工作区，提供「选择文件夹…」主按钮与「暂不选择（本次使用默认目录）」跳过项。
- 跳过只关闭本次引导并使用 fallback 工作区，**不写入** `recentProjects`/`lastWorkspaceSession`；下次启动若无任何已选工作区仍会提示。
- 选择目录后关闭引导并切换到新工作区。

## 4. `setting.json` 持久化

`settings::update_if_changed` 读取 `setting.json`（≤4 MiB，对象），仅当纯变换产生变化时写临时文件并原子重命名替换；单实例锁保证同一时间只有一个 GPUI 写者。打开/切换工作区调用 `record_workspace_opened_value`：

- `recentProjects`：当前工作区去重后置顶（按绝对路径规范化比较），最多保留 10 条（与 `MAX_RECENT_PROJECTS` / Electron `settingService` 对齐）；
- `lastWorkspaceSession`：首部插入 `{kind:"local", workspacePath, workspacePurpose:"project"}`；同路径旧本地条目移除，其余本地条目最多 10 条，**保留所有远端条目**原样不动；
- `lastActiveWorkspace` 写入同一本地条目，`lastActiveTabIndex = 0`；
- 其余字段（记忆开关、回复语言、Provider 配置等）原样保留。

工作区菜单中非当前条目的「移除」按钮调用 `remove_recent_workspace_value`：只从 `recentProjects` 与 `lastWorkspaceSession` 删除该本地路径；若 `lastActiveWorkspace` 指向它则置 `null`；不删除目录、会话或远端条目。当前工作区不提供移除按钮。

## 5. 验证与边界

- `cargo fmt`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked` 通过：142 passed / 3 ignored（`workspace::tests` 6 项覆盖启动优先级、旧字段回退、首次引导、最近列表去重/过滤、持久化保留远端与 10 条上限、移除语义、路径校验）；fake-kernel 契约 4 passed。
- `cargo deny check` 通过（advisories/bans/licenses/sources ok）；`cargo audit` 仅 5 条已允许的 unmaintained 警告（无新增漏洞）。新增 `rfd 0.18`（MIT）与 `windows-sys 0.61`（锁文件已有版本）。
- 未自动化的部分：原生模态目录选择框无法在无头测试中点击验证，三平台手工验收需在实际桌面会话进行；不包含多窗口、远端工作区连接、项目 CRUD/分组（W1-04/W1-05）与 `workspacePurpose:"conversation"` 的完整模型（当前仅用作首次启动 fallback 目录，不写入最近项目）。
