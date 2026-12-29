# GPUI 原生壳启动、单实例与深链（W0-05）

实现位置：`apps/nibi-desktop-gpui/src/launch.rs`（纯解析/校验）、`src/single_instance.rs`（单实例锁与本地 IPC）、`src/main.rs`（入口接线）、`src/app/actions/launch.rs`（窗口路由）。

## 1. 单实例锁与第二实例转交

- **Windows**：命名互斥量 `Local\NIBI.Desktop.GPUI.<config_dir 哈希>`（`CreateMutexW`；`GetLastError == ERROR_ALREADY_EXISTS` 判定为第二实例）。
- **macOS / Linux**：`<config_dir>/gpui-desktop.lock` 文件锁（`File::try_lock`），进程退出自动释放。
- **本地 IPC**：主实例监听 `127.0.0.1` 随机端口，把 `{port, token}` 写入 `<config_dir>/gpui-desktop-ipc.json`；token 每进程随机生成（128 bit 十六进制），请求必须携带相同 token。
- **第二实例**：解析自身 argv 得到 `LaunchRequest { deepLinkUrl?, openWorkspacePath? }`，通过端点文件在 3 s 内重试连接并发送一行 JSON，收到 `{"ok":true}` 后立即退出，不创建窗口、不写内核状态。
- **主实例**：后台线程接收请求经 `smol::channel` 交给窗口层；窗口层先激活/置前窗口，再按下面的规则路由。主实例退出时由 `LaunchGuard` 删除自己的端点文件并释放锁。
- 锁名称由 `config_dir` 派生，不同数据目录（dev/测试/自定义 `NIBI_DATA_BASE_DIR`）互不干扰；GPUI 壳使用独立名称，可与并行分发的 Electron 4.3.0 同时运行。

## 2. 启动参数与 `nibi://` 解析口径

与 `packages/desktop/src/main/desktopDeepLinkUrl.ts` 对齐：

| 输入 | 规则 |
|---|---|
| `nibi://...` / `nibi:/...` / `nibi:...` | 大小写不敏感的 `nibi:` scheme；支持拆分成相邻 argv（最多 5 个拼接候选）、最多 3 轮 xdg 百分号解码、`--open-url=nibi://...`、`&amp;` 与 `\&` `\=` `\?` `\:` `\/` 转义 |
| `--open-workspace <path>` / `--open-workspace=<path>` | 路径保持 argv 字面值，不做 URL 解码；去除成对引号；修正 Windows Explorer 把 `"%1"` 代入盘符根时产生的 `C:"` → `C:\` 形态 |
| 完整深链优先 | 采集所有候选，优先返回“完整”深链（OAuth 需 `state`；支付需 `provider`+`channel`+`status`；工作区需 `path`；分享需合法 `code`），否则回退首个匹配 |
| 路由顺序 | 深链优先于 `--open-workspace`（与 Electron 第二实例转交一致） |

深链路由：

| 路由 | 识别 | 处理（当前阶段） |
|---|---|---|
| OAuth 回调 | `oauth` + `/callback`（含 `nibi:/oauth/callback`、`nibi:oauth/callback` 无主机形态） | 暂存 `pending_oauth_callback` 并提示；待 H18 消费 |
| 支付回调 | `payment` + `/callback`（含无主机形态） | 暂存 `pending_payment_callback` 并提示；待 H18 消费 |
| 打开工作区 | `workspace` + `/open?path=...`（含无主机形态） | 校验本机绝对目录后切换工作区；冷启动时直接作为初始工作区启动内核 |
| 分享导入 | 仅 `nibi://share/import?code=...`；`code` 为 1–512 位 `[A-Za-z0-9._~-]` | 加入 `pending_share_imports` 队列（去重、最多 8 条）并提示；待 H13 消费 |
| 其他 | 其余 `nibi:` URL | 提示“无法识别的 NIBI 链接” |

工作区校验（`is_valid_local_workspace_directory`）：非空、无 NUL、拒绝 UNC/网络路径（`\\`/`//`，在文件系统探测之前）、绝对路径、目录存在。深链/`--open-workspace` 直接切换到校验通过的目录；原生目录选择、首次启动引导与最近项目持久化见 `docs/desktop/gpui-workspace.md`（W1-06）。

## 3. 安装器注册项（W2-11 已落地 Windows NSIS 与 Linux）

GPUI 打包与安装器注册项（W2-11）已落地于 `apps/nibi-desktop-gpui/packaging/` 与 `src/update_install.rs`，与 Electron 现行行为对齐：

- **Windows 协议**：`apps/nibi-desktop-gpui/packaging/windows/installer.nsi` 在安装时写入 `HKCU\Software\Classes\nibi`（默认值 `URL:nibi Protocol`、`URL Protocol` 空值、`shell\open\command` 为 `"$INSTDIR\nibi-desktop-gpui.exe" --open-url "%1"`），并在 `Uninstall` 段清理。
- **Windows 文件夹右键**：`installer.nsi` 在安装时写入 `HKCU\Software\Classes\Directory\shell\NIBI.OpenInNIBI` 与 `Drive\shell\NIBI.OpenInNIBI`（`command` 为 `"$INSTDIR\nibi-desktop-gpui.exe" --open-workspace "%1"`，含图标），并在 `Uninstall` 段清理。
- **macOS**：`Info.plist` 的 `CFBundleURLTypes` 与 Finder Quick Action 随 macOS 安装包策略延期（见 `docs/desktop/gpui-desktop-migration-plan.md` §0）。
- **Linux**：`apps/nibi-desktop-gpui/packaging/linux/nibi.desktop.in` 含 `MimeType=x-scheme-handler/nibi;` 与 `Exec={{EXEC_PATH}} %U`，deb/rpm/pacman 打包模板安装到 `/usr/share/applications/` 并执行 `update-desktop-database`；AppImage 启动时经 `src/update_install.rs::reconcile_linux_desktop_entry` 维护用户级 `~/.local/share/applications/nibi.desktop` 并与系统安装共存对账。
- **文件关联**：与 Electron 4.3.0 一致，不注册按扩展名的文件关联，只解析显式 `--open-workspace` 与上述深链。

## 4. 验证

- `cargo test --locked launch::`：5 项（路由形态、拆分/多轮编码、完整深链优先、`--open-workspace` 与盘符修正、本地目录/UNC 校验）。
- `cargo test --locked single_instance::`：4 项（第二实例转交与主实例 Drop 后重获锁、JSON 往返、token 唯一性、坏端点拒绝）。
- 主实例 IPC 监听的并发与异常输入（缺 token/非 JSON）在 `single_instance.rs` 内处理并拒绝。
