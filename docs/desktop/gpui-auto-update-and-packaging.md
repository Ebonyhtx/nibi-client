# GPUI 原生壳自动更新与打包流程（W2-11）

> 分支：`feat/gpui-desktop`
> 对应计划：`W2-11`（自动更新与打包流程），验收项 `AC-P1-12`；前置依赖 `W0-03`（内核随包布局）、`W0-05`（单实例与深链）、`W0-06`（退出屏障）。

## 1. 目标与边界

本模块在 `apps/nibi-desktop-gpui` 落地完整的 Rust 自动更新引擎、强制升级门禁、更新安装交接、遵循 `DESIGN.md` 与渐进式披露原则的更新 UI，以及 Windows NSIS 与 Linux（AppImage / deb / rpm / pacman）打包配置、暂存脚本和 CI 打包流水线。

### 明确边界（不伪装实现）

- **macOS 安装包与 Squirrel.Mac 自动替换**：按既定范围（`gpui-desktop-migration-plan.md` §0）暂延期；macOS 支持服务端 manifest 检查、下载与 SHA-512 校验，并在点击安装时在 Finder 中定位已校验的安装包以供手动升级，不伪造原生自动替换。
- **Windows 代码签名**：沿用预收入阶段 unsigned beta 决策；打包脚本预留 `NIBI_WINDOWS_SIGN_SCRIPT` / 签名钩子，不提交证书或密钥。更新包完整性强制依赖 SHA-512（或 SHA-256）校验，不可跳过。
- **真实 GUI 窗口人工点验与真实安装器覆盖升级**：在无头 Linux 环境中完成纯逻辑/状态机/下载取消/校验/LKG/交接/打包与 `.deb`/`.pkg.tar.zst` 产物 smoke 验证；真实 Windows NSIS 覆盖安装与完整 GUI 窗口视觉点验作为发版前真机验证项记录。

## 2. 状态所有者与时序

```text
┌────────────────────────────────────────────────────────────────────────┐
│ UI Layer (app/update_view.rs + app/actions/update.rs + topbar + menu) │
│   仅持有视图状态：浮层开关、展开折叠状态、运行中任务确认态、Hover 预览 │
└───────────────────────────────┬────────────────────────────────────────┘
                                │ 显式动作 & 订阅事件
                                ▼
┌────────────────────────────────────────────────────────────────────────┐
│ Update Engine (src/updater.rs + src/force_update.rs)                   │
│   唯一权威：UpdateStateMachine（remote target / download / ready）      │
│   唯一安装锁：InstallHandoffState (Idle→Preparing→Installing→Recover)  │
│   LKG 落盘：<config_dir>/force-update-lkg.json（7 天 TTL，仅 code=0）   │
│   设置持久：setting.json（receivePreviewUpdates / autoDownload /        │
│            skippedElectronUpdateVersions / pendingPostUpdateReleaseNotes）│
└───────────────────────────────┬────────────────────────────────────────┘
                                │ 取消/校验/退出屏障/交接
                                ▼
┌────────────────────────────────────────────────────────────────────────┐
│ Install Handoff (src/update_install.rs)                                │
│   1. 停止调度器/终端/插件/登录进程，优雅关闭 nibi-rs 内核               │
│   2. Windows: 扫描 resources 锁占用(fail-open) → taskkill → 750ms grace │
│      → 启动已校验 NSIS 安装器 (--updated) → 退出                        │
│   3. Linux: AppImage 原子替换并重启；deb/rpm/pacman pkexec 或定位文件   │
└────────────────────────────────────────────────────────────────────────┘
```

### 状态迁移与并发约束

```text
启动 → Hydrate setting.json pendingPostUpdateReleaseNotes
     → 后台并行：
        1. Force Update Gate (GET /api/v1/client/configs, 2s 超时, 1 MiB 上限)
           ├─ code=0 解析成功 → 写 force-update-lkg.json
           │    └─ current < minimalVersion → Blocking Force Update Modal（自动触发下载）
           └─ 网络/超时/异常 → 读新鲜 LKG（≤7 天）→ 若要求强更则拦截，否则 fail-open
        2. Auto-Update Check (仅打包态或 NIBI_AUTO_UPDATE_DEV=1，且非 preview flavor 禁用)
           ├─ Idle / Checking → UpdateAvailable（发现不自动下载，除非 autoDownload 或强更）
           ├─ UpdateAvailable → DownloadProgress（流式下载 + 可立即取消）→ SHA-512 校验 → UpdateDownloaded
           ├─ DownloadProgress 取消 → UpdateAvailable（保留同版本信息，不等同跳过）
           ├─ DownloadProgress 失败 → UpdateAvailable + 错误提示 + 复查（强更不复查）
           └─ UpdateDownloaded → 复查到更高版本替换 target；安装前校验 ready == target
```

轮询节律：

- 无可见更新目标（`Idle`）：每 15 分钟复查。
- 已有可见更新（`UpdateAvailable` / `UpdateDownloaded`）：每 2 分钟复查，且后台复查不把当前可见入口覆写为 `Checking`。
- 下载中（`DownloadProgress`）：暂停轮询，避免并发下载。
- 下载完成或取消后，若无检查在途则立刻复查一次。

## 3. 版本单一来源

- `apps/nibi-desktop-gpui/build.rs` 在编译期解析产品版本：`NIBI_RELEASE_VERSION` 环境变量 → 仓库根 `package.json` 的 `version`（当前 `4.3.0`）→ 回退 `CARGO_PKG_VERSION`，通过 `cargo:rustc-env=NIBI_PRODUCT_VERSION=...` 注入，并声明 `cargo:rerun-if-env-changed=NIBI_RELEASE_VERSION` 与 `cargo:rerun-if-changed=../../package.json`。
- `about.rs`、`updater.rs`、`force_update.rs`、`logging.rs`、`feedback_archive.rs` 统一读取 `product_version()`。
- 开发调试覆盖：当 `NIBI_AUTO_UPDATE_DEV=1`（或 `--nibi-auto-update-dev`）开启时，允许通过 `NIBI_AUTO_UPDATE_DEV_VERSION`（或 `--nibi-auto-update-dev-version`）覆写当前用于比较的版本号，且安装阶段改为受控重启/模拟交接而不覆盖开发工作树。

## 4. Manifest 协议、Linux 严格格式过滤与校验（`src/updater.rs`）

### 4.1 服务端 Manifest 请求

- 默认接口：`<endpoint_origin>/api/v1/releases/electron/manifest`（`endpoint_origin` 复用 `NIBI_BASE_URL` / `NIBI_ENDPOINT_ORIGIN` / `NIBI_ENV` 规则）。
- 覆盖入口：`NIBI_UPDATE_FEED_URL` 或 `--nibi-update-feed-url=<url>`，仍由客户端强制覆盖 query 与 header：
  - `platform` / `X-Platform`：`windows-x86_64`、`windows-aarch64`、`darwin-aarch64`、`darwin-x86_64`、`linux-x86_64`、`linux-aarch64`（可通过 `TEST_UPDATER_ARCH` 覆盖架构）。
  - `channel` / `X-Release-Channel`：`1`（stable）/ `3`（preview）。
  - `device_mid` / `X-Device-Mid`：来自 `onboarding_record::ensure_device_mid`。
  - `Accept: application/x-yaml,text/yaml,text/plain,*/*`。
- 日志中对 manifest URL 脱敏（隐藏 query/userinfo/hash）。

### 4.2 YAML 清单解析与多语言 Release Notes

- 解析 `latest*.yml` 格式：`version`、`files[]`（`url`、`sha512`、`sha2`、`size`）、legacy `path`/`sha512`/`sha2`、`releaseDate`、`releaseName`、`releaseNotes`、`releaseNotesByLocale`（支持 `zh-CN` / `en-US` 嵌套映射、引号字符串、`|`/`|-`/`|` 块标量与 `>` 折叠标量）。
- 本地化选择规则与 Electron `updateReleaseNotes.ts` 保持一致：`zh-CN` 优先 `releaseNotesByLocale["zh-CN"]` 再回退默认正文；非中文优先当前 locale → `en-US` → 默认正文（禁止落回中文）。
- `releaseDate` 按 UTC 日历日期格式化（避免跨时区显示成前一天）。

### 4.3 Linux 安装形态严格匹配

- Linux 安装形态判定：`LinuxPackageKind`（`AppImage` / `Deb` / `Rpm` / `Pacman` / `Standalone`）：
  1. 显式 `NIBI_LINUX_PACKAGE_TYPE`（调试/测试用）；
  2. `APPIMAGE` 环境变量非空 → `AppImage`；
  3. 可执行文件同目录或随包 `resources/package-type` 标记文件（由 `.deb`/`.rpm`/`.pkg.tar.zst` 打包脚本写入）；
  4. 无上述信号时为 `Standalone`（检查更新仅按 `.appimage` 匹配，安装时打开已下载文件所在目录）。
- 严格后缀过滤（按 URL pathname 忽略大小写与 query）：
  - `AppImage` → `.appimage`
  - `Deb` → `.deb`
  - `Rpm` → `.rpm`
  - `Pacman` → `.pkg.tar.zst` 或 `.pacman`（缓存文件名取 basename，不把完整 URL 拼入路径）
- 缺少当前安装形态的文件时在解析边界显式报错，**禁止跨格式回退**。

### 4.4 流式下载、立即取消与完整性校验

- 下载写入 `<config_dir>/updates/pending/<safe-version>/<filename>.part`，通过纯 Rust `reqwest`/`rustls` 流式传输执行（继承 `network` 代理/No Proxy/自定义 CA 配置，零 `Command::new("curl")`），后台按流式块回报真实 `transferredBytes / totalBytes` 进度。
- 取消令牌（`Arc<AtomicBool>`）触发时立即中止流式读取并清理 `.part`，状态回退到 `UpdateAvailable` 并保留同一份 manifest 与 release notes，不等同于跳过版本。
- 下载完成后逐块计算 SHA-512（支持 base64 与 hex 编码；无 sha512 但有 `sha2` 时校验 SHA-256），全部校验通过后才原子重命名为最终缓存文件并发布 `UpdateDownloaded`；校验失败删除临时文件、回退 `UpdateAvailable` 并给出明确错误。

## 5. 强制升级与 LKG（`src/force_update.rs`）

- 请求 `GET <endpoint_origin>/api/v1/client/configs?app_version=<ver>&platform=<platform>`，2 秒超时、1 MiB 响应上限，仅 `code == 0` 才采信，读取 `data.configs.forceUpdate.minimalVersion`（回退顶层 `forceUpdate.minimalVersion`）。
- Semver 比较兼容简写（`"45"` → `45.0.0`、`"4.5"` → `4.5.0`）与预发布比较，与 `packages/shared/src/forceUpdate.ts` 一致。
- 磁盘 LKG：`<config_dir>/force-update-lkg.json`（`version: 1`、`minimalVersion`、`fetchedAt`），仅在成功解析 `code == 0` 时原子写入（Unix `0600`）；仅在本次网络失败或超时后读取，7 天（`604_800_000 ms`）内且要求强更时阻断启动，否则 fail-open。

## 6. 更新安装交接（`src/update_install.rs`）

- 安装锁定：`InstallHandoffState` 从 `Idle` → `Preparing` 后拒绝新的检查/下载/状态覆写；所有后台服务（自动化调度器、终端 PTY、插件宿主、登录进程、`nibi-rs` 内核）通过统一退出屏障回收。
- **Windows**：
  - 优先调用随包 `resources/tools/runtime-host/nibi-installer-process-helper.exe --terminate --wait-ms 5000 --json`（精准按随包次级可执行文件路径清理 `nibi-rs.exe` 等，不含自身 exe）；缺失时回退 fail-open PowerShell `Win32_Process` 扫描（排除自身与 `$PID`）+ `taskkill /T /F` + 750ms 句柄释放窗口。
  - 启动已校验 NSIS 安装器（`<installer.exe> /S --updated` 或非静默交接）后正常退出。
- **Linux**：
  - `AppImage`：校验权限（`0755`），备份当前 `$APPIMAGE` 为 `.bak`，原子替换（跨文件系统时同目录临时文件拷贝后 rename，失败回滚 `.bak`），启动新 AppImage 并退出。
  - `Deb` / `Rpm` / `Pacman`：拒绝 shell 字符串拼接，按包类型构造直接参数列表（`pkexec dpkg -i <file>` / `pkexec rpm -Uvh <file>` / `pkexec pacman -U --noconfirm <file>`），若无 `pkexec` 则在文件管理器中定位安装包并提示手动安装命令。
  - AppImage `.desktop` 共存（`src/update_install.rs`）：探测 `XDG_DATA_DIRS` 是否已存在普通文件 `nibi.desktop`；存在时 AppImage 不写入用户级遮蔽文件，系统安装形态仅清理带 `Comment=NIBI Desktop App` 归属标记的遗留用户条目。

## 7. 前端 UI 与渐进式披露设计（`src/app/update_view.rs`）

严格遵循 [`DESIGN.md`](../../DESIGN.md) 与 Folio Desk 四主题（`nibi-light` / `nibi-mist` / `nibi-dark` / `nibi-obsidian`）：

1. **顶栏紧凑更新胶囊（第一层披露）**：
   - `Idle` / `Checking` 不占位；仅在 `UpdateAvailable` / `DownloadProgress` / `UpdateDownloaded` 出现。
   - 使用语义色 `palette.success` 胶囊样式，`text-ui-xs` 尺度与自适应最小高度（大字号不裁切）。
   - Hover 或点击说明图标展开轻量 **Release Notes 悬浮卡**（第二层披露，仅在非下载中且有日志时展示），含本地化标题、UTC 发布日期与 Markdown 正文。
2. **更新状态弹窗（第二 → 第三层披露）**：
   - 中性纸墨卡片（`palette.card` + `palette.border`），头部为简洁产品徽标 + 标题 + 发布日期，不暴露 stable/preview 通道 badge。
   - **下载前**：默认收起更新日志（提供「查看更新内容」折叠展开，避免弹窗臃肿），底部按钮上方左对齐「以后自动下载并安装更新」复选框，底部左「跳过此版本」、右「稍后」「下载更新」。
   - **下载中**：仅展示进度标题、右侧等宽 `1.0MB / 10.0MB`（缺字节时不显示伪 `0%`）、平滑进度条与「取消下载」按钮，隐藏跳过与稍后。
   - **已就绪**：展示 SHA-512 校验通过状态与可折叠日志；存在运行中任务时先内联展示二次确认（列出运行任务数，防止误中断），底部「稍后」「重启以更新」。
3. **设置页「软件更新」卡片**：
   - 展示当前版本、更新通道、实时状态与主操作按钮，直接提供「接收预览版更新」（切换即时重查 manifest）与「自动下载更新」开关。
   - 「更新详情」默认折叠，展开后显示平台标识、安装形态、当前通道已跳过版本（可一键清除）与脱敏 feed 来源。
4. **强制升级阻断弹层**：不可关闭遮罩（`.occlude()` 防点击穿透且全局仅放行缩放快捷键），清晰对比当前版本与最低要求版本，自动下载并给出下载进度、运行中任务内联二次确认、「重启以更新」、「手动升级」与「退出」。
5. **安装后更新说明横幅**：当 `pendingPostUpdateReleaseNotes.version == current_version` 时以轻量非打断横幅提示「已更新至 vX.Y.Z」，可展开查看完整更新日志或确认关闭（写入 ack 不重复出现）。
6. **Airspace 兼容**：`browser_modal_blocks_webview` 纳入更新弹窗、悬停更新说明浮层、强制升级弹层、安装后说明弹层及 W2-09/W2-10 全窗浮层，避免 Windows WebView2 穿透遮挡。

## 8. 打包配置、合规门禁与流水线

- **Windows NSIS**：[`apps/nibi-desktop-gpui/packaging/windows/installer.nsi`](../../apps/nibi-desktop-gpui/packaging/windows/installer.nsi)
  - 打包 `nibi-desktop-gpui.exe`、顶层 `LICENSE` / 统一 `THIRD-PARTY-NOTICES.txt`、`resources/rust-kernel/nibi-rs.exe`、`resources/rust-kernel/{LICENSE,THIRD-PARTY-NOTICES.txt}`、可选 `resources/nibi/nibi.cjs` 与 `.nibi-install-manifest`。
  - 实现安装/卸载双侧 ownership cleanup（仅删清单声明文件，逐级校验 `$INSTDIR` 及全部祖先目录 reparse point 并拒绝目录叶节点，卸载绝不使用 `RMDir /r`）、升级及手动覆盖安装均尊重用户已删快捷方式（不偷偷重建，仅原位刷新已存在快捷方式）、注册表记录 `AppUserModelId`（与运行时 `App::set_app_identity` 一致）+ `SHChangeNotify`、`nibi://` 协议与目录右键注册、数字 PID 阶段日志（不写 `$CMDLINE`）、完成页直接启动 `$INSTDIR\nibi-desktop-gpui.exe`。
- **Linux**：[`apps/nibi-desktop-gpui/packaging/linux/`](../../apps/nibi-desktop-gpui/packaging/linux/)
  - `nibi.desktop.in`（含 `MimeType=x-scheme-handler/nibi;` 与 `Comment=NIBI Desktop App`）、`deb/`、`rpm/`、`pacman/`（含 `.INSTALL` 触发 `update-desktop-database` 与 `root:root` 归档属主）、`AppImage/AppRun`；写入 `resources/package-type` 标记文件以支持客户端精确格式匹配。
- **打包与合规脚本**：[`scripts/gpui-desktop/package.mjs`](../../scripts/gpui-desktop/package.mjs) 与 [`scripts/gpui-desktop/compliance.mjs`](../../scripts/gpui-desktop/compliance.mjs)（单测 `package.test.mjs` / `compliance.test.mjs`，零新增 npm 依赖）
  - 统一暂存发布目录（含顶层 `LICENSE` 与统一 `THIRD-PARTY-NOTICES.txt`）、生成 `.nibi-install-manifest`、执行 Windows 两段式 Authenticode 签验钩子（`NIBI_WINDOWS_SIGN_SCRIPT` / `NIBI_WINDOWS_SIGN_VERIFY_SCRIPT`：`nibi-desktop-gpui.exe` + `nibi-rs.exe` pre-NSIS，`*-setup.exe` post-NSIS）、生成确定性 CycloneDX 1.5 SBOM `gpui-desktop-sbom.cdx.json`（仅入 `SHA256SUMS.txt`，不入 `latest.yml` `files[]`）、从 `CHANGELOG.md`（及可选 `CHANGELOG.en.md`）提取发布说明并生成 `latest.yml` / `latest-linux.yml` 与 `SHA256SUMS.txt`，最后执行 `verifyGpuiReleaseCompliance` 三层同源与哈希门禁。详见 [`gpui-phase4-release-compliance.md`](./gpui-phase4-release-compliance.md)。
- **CI 工作流**：[`.github/workflows/gpui-desktop-package.yml`](../../.github/workflows/gpui-desktop-package.yml)
  - 所有 action 钉到完整 40 位 commit SHA；在 `windows-latest`（先确保 NSIS 入 `PATH`）与 `ubuntu-latest` 构建 `nibi-rs` + `nibi-desktop-gpui`、打包、执行 `compliance.mjs --verify-dist` 与 `smoke-prepare-storage.mjs` 并上传安装包、更新清单、`SHA256SUMS.txt` 与 `gpui-desktop-sbom.cdx.json`。

## 9. 验收标准

- 单测覆盖：
  - `updater.rs`：manifest URL/header 构造、子目录相对路径解析、YAML 解析（含多语言块标量与 `files[]`）、路径穿越 `version: ".."` 与非法缓存文件名拒绝、非 ASCII `releaseDate` 零 panic、URL 脱敏、Linux 四种安装形态严格过滤与缺失格式报错、semver 比较与简写（非法版本 fail-closed）、完整状态机（发现不自动下载、autoDownload 自动下载、手动检查+autoDownload 反馈、跳过按通道持久化与手动检查清除、取消下载回退发现态、下载失败回退发现态并复查、已就绪包被更高版本替代/回滚清空/锁定安装防旧包安装、通道切换在途丢弃旧通道结果与已下载态即时重查、SHA-512 校验通过/篡改拒绝、pending release notes 启停 hydrate 与伪 ready 隔离）。
  - `force_update.rs`：client config 解析、`code != 0` 拒绝、响应大小/超时保护、semver 简写比较、LKG 原子读写（Unix `0600`）/7 天过期/损坏容错/网络失败降级与成功刷新。
  - `update_install.rs`：Windows 锁进程匹配与自身排除、Linux AppImage 原子替换与失败回滚、deb/rpm/pacman 命令行构造（无 shell 注入）、Linux AppImage `.desktop` 共存/归属清理及参数与路径防注入转义。
  - `menus.rs` / `i18n.rs` / `settings.rs`：动态菜单状态文案、中英键完整与占位符一致、`skippedElectronUpdateVersions` 与 `pendingPostUpdateReleaseNotes` 原子读写并保留未知字段。
  - `scripts/gpui-desktop/{package,compliance}.test.mjs`：顶层与内核许可暂存布局、`.nibi-install-manifest` 生成（含顶层许可、无自引用）、Windows 两段式签验钩子顺序与 fail-closed、确定性 CycloneDX 1.5 SBOM、`THIRD-PARTY-NOTICES.txt` 合成、三层发布说明同源与篡改拦截、`resolveMakensisPath`、真实 `makensis` 编译 NSIS、Linux `.deb` 与 `.pkg.tar.zst`（含 `.PKGINFO`/`.INSTALL`/`root:root`）真实构建 smoke、`latest.yml` 中英 release notes 与 sha512/size 校验。
- 门禁：`cargo fmt --check`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked`、`cargo build --locked`、`pnpm lint`、`pnpm check:release-notes`、`pnpm test:release-tooling`、`node scripts/check-public-repo.mjs` 与独立审查至 ACCEPT。
