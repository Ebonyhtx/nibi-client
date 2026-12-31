# GPUI 原生壳设置、i18n 与无障碍基础（W1-12）

> 分支：`feat/gpui-desktop`  
> 对应计划：`W1-12`（设置/i18n/无障碍基础），承接 `W0-01`/`W0-02`，为 `W2-02`（完整设置与系统集成）与 `W2-12`（多语言与外观深化）提供底座。

## 1. 范围与结论

W1-12 在 `apps/nibi-desktop-gpui` 落地以下基础能力：

- `setting.json` 的 P0 设置数据结构、默认值、旧字段兼容、未知字段保留与原子写盘；坏 JSON 隔离备份。
- 数据根迁移（`.nibi/machine`、`.nibi/v2`、`.nibi/workspace`）：暂存复制、依赖/缓存过滤、凭据真实解密校验、同安装密钥非覆盖合并、冲突拒绝、发布失败回滚、bootstrap `setting.json.dataBaseDir` 原子改写，以及设置面板中的选择 → 确认 → 复制中 → 重启生效流程。
- 四主题 + `system` 偏好（宣纸浅/雾色/墨夜深/曜石），系统外观变化监听，界面字号与代码字号设置（12–20px，默认 14/12），终端字体持久化。
- zh-CN / en-US 原生壳消息目录（W1-12 101 键；W2-01 扩至 203 键；W2-02 扩至 341 键；W2-08～W2-10 后各 486 键）、`{name}` 占位符替换、缺失键回退英文再回退键名、重复键/键集合/占位符一致性测试，以及 Windows/macOS/Linux 系统语言解析。
- 关键区域的 AccessKit `role` / 可访问名称基础：应用根、侧栏导航、主工作区、顶栏工具栏、状态提示、会话内容、首次引导对话框、设置面板、搜索框与输入框。

**边界**：旧 Electron 桌面 8000+ 键文案没有整体复制进原生壳；W1-12 的目录覆盖原生壳已接入的壳层、设置、首次引导与无障碍关键路径，其余面板文案（资源、诊断、用量、Provider、Workflow 等）仍在后续切片迁入。`setting.json` 的代理/CA、硬件加速、托盘/保活、窗口尺寸/缩放等字段已建模与持久化，但完整设置 UI、分区/搜索/跳转与系统集成归 `W2-02`；其他语言懒加载、高对比/减少动效归 `W2-12`。

## 2. 设置数据结构与持久化（`src/settings.rs`）

- 文件位置：`ShellPaths::settings_file()`（`NIBI_SETTINGS_DIR` 或 `<home>/.nibi/v2/setting.json`，bootstrap 指针，不随 `dataBaseDir` 迁移）。
- 结构：`NativeSettings` 覆盖旧桌面 P0 字段，包括：
  - 既有原生壳偏好：`memoryEnabled`、`askAutoResolution`、`fullRetentionEnabled`、`nativeSearch`、`toolSearchMode`、`dynamicWorkflowMode`、`taskAutoArchiveEnabled`、`taskAutoArchiveOlderThanDays`、`replyLanguage`。
  - 语言：`locale` / `localePreference` / `uiLocale` / `uiLocalePreference`。旧兼容口径：`uiLocale` 仅在旧 `locale` 缺失或与其一致时采信，旧 `locale` 优先；只有旧 `locale` 时迁移为显式偏好。
  - 终端与输入：`terminalInheritSystemProfile`（默认 true）、`terminalFontFamily`（空白归一为 `None`，即继承）。
  - 网络/嵌入浏览器：`httpProxyMode`、`httpProxy`、`httpProxyNoProxy`、`httpProxyCaCertPath`、`embeddedBrowserAllowInsecureCertificates`。
  - 壳行为：`fileTreeHtmlClickOpensBrowser`、`closeToTrayOnWindows`（默认 true）、`keepAwakeWhileRunning`、`desktopZoomLevel`（-3..=5）、`desktopWindowSize`（width≥480、height≥640、maximized）、`desktopChromiumHardwareAccelerationEnabled`（默认 true）。
  - 消息流/工具分组/交互：`messageStreamShowReasoning`（默认 true）、`messageStreamShowTodos`、`toolGroupingExploreEnabled`（默认 true）、`toolGroupingTerminalEnabled`（默认 true）、`toolGroupingChangesEnabled`、`nibiInteractionBehavior`（默认 `queue`）。
  - 更新与数据目录：`receivePreviewUpdates`、`autoDownloadAndInstallUpdates`、`dataBaseDir`。
- 写盘：`update_field` / `update_fields` / `update_locale` / `update_terminal_font_family` 走唯一临时文件（`setting.json.tmp-<pid>-<nanos>`）+ rename 原子替换；只改目标字段，未知字段原样保留；读取失败/超限（4 MiB）走默认值。
- 坏 JSON：`read_value` 把损坏文件重命名为 `setting.json.corrupt-<pid>-<nanos>` 隔离后返回空对象，不阻塞启动或覆盖原文。
- 既有内核联动不变：自动结束提问、完整保留模型 I/O、动态工作流开关写回后仍按既有路径通知 Rust 内核刷新偏好。

## 3. 外观与字体（`src/appearance.rs`、`src/theme.rs`）

- 外观文件：`ShellPaths::theme_file()` → `<config_dir>/gpui-desktop.json`（默认 `<dataBaseDir>/.nibi/v2/gpui-desktop.json`）。播放未知字段；同步写入 `codePreview.fontSizePx` 兼容旧读取方；唯一临时文件原子替换。
- 主题偏好 `ThemePreference`：`system` / `light` / `mist` / `dark` / `obsidian`，默认 `light`；读取兼容旧 `nibi-light` 等键与旧 `light`/`dark`。
  - `system` 浅色解析为宣纸浅，深色解析为墨夜深（与旧 `applyTheme` 一致）。
  - 窗口外观通过 `cx.observe_window_appearance` 监听，系统亮暗切换即时更新 `system` 下实际主题；显式四主题不受影响。
  - 顶栏调色板按钮与设置面板均可循环切换（含 system）。
- 字号：
  - 界面字号 `uiFontSizePx` 12–20，默认 14。渲染前 `window.set_rem_size(16 * ui_scale)`（gpui-component 文本走 rem）并把壳内 `.text_size(px(N.))` 统一改为 `ui_px(N)`，保存后当帧生效。
  - 代码字号 `codeFontSizePx` 12–20，默认 12。文件预览行高/行号/正文与 Git 差异行经 `code_px()` 按比例缩放，保存后即时生效；读取兼容旧 `codePreview.fontSizePx`。
- 终端字体：存 `setting.json.terminalFontFamily`（去首尾空白，空串表示继承系统/默认字体）；`terminal.rs` 在新建终端会话时通过 `resolve_terminal_font_family` 读取，因此已打开终端保持原字体，新建 tab/会话生效。

## 4. 数据根迁移（`src/data_root.rs`、`src/app/actions/settings.rs`）

- 清单：`machine`（`.nibi/machine`，per-install 密钥）、`v2`（`.nibi/v2`）、`workspace`（`.nibi/workspace`）。
- 计划校验（`plan_data_root_migration`）：
  - 目标不能位于源数据目录内部（`InvalidTarget`）。
  - 目标已有 `.nibi/machine/credential-v2.key` 且与源密钥不一致 → `KeyConflict`，绝不覆盖。
  - 目标非空且安装密钥不同 → `TargetNotEmpty`；同密钥允许非覆盖合并（已有文件不覆盖，源新增文件补入）。
  - 目标为 NIBI 安装目录（Program Files / LocalAppData\Programs 下的 NIBI/NIBI Preview 等，或 `NIBI_WINDOWS_APP_INSTALL_DIR`）→ `ForbiddenInstallDir`。
- 暂存与过滤：
  - 复制到 `<target>/.nibi/.migrating-<pid>-<nanos>/`，先清理陈旧 `.migrating-*` 暂存目录。
  - `v2` 跳过 bootstrap `setting.json`、`setting.json.*` 与符号链接；`workspace` 跳过符号链接及依赖/构建缓存目录（`node_modules`、`.venv`、`venv`、`__pycache__`、`.pytest_cache`、`.mypy_cache`、`.ruff_cache`、`.cache`、`.next`、`.nuxt`、`target`），但保留 `workspace` 内的 `setting.json` 等工作区文件；复制递归深度上限 128。
- 凭据校验（`credentials.rs::verify_credentials_file`）：用暂存区自己的 `v2/credentials.json` 与暂存区 `machine/credential-v2.key`（或 `NIBI_CREDENTIAL_SECRET`，再回退 v1 派生密钥）真实解密代表键，仅报告键名/计数/跳过原因，不输出明文或密文；失败 fail-closed（`CredentialVerificationFailed`）。
- 发布顺序：`machine` → `v2` → `workspace`。目标缺失目录通过 rename 发布；空目录删除后 rename；非空同密钥目录非覆盖合并。发布/合并过程记录本次新建目录与文件，任何一步失败调用 `PublishUndo::rollback()` 撤销新建部分，保留目标原有数据；暂存区最后清理。
- 完整切根 `migrate_data_base_dir`：发布成功后原子改写 bootstrap `setting.json` 的 `dataBaseDir`；写设置失败也会回滚本次发布，`setting.json` 保持旧指针。错误码映射 `DataRootErrorCode::message_key()` 到 i18n `settings.data_base_dir.error.*`。
- UI 流程：设置面板「数据存储路径」显示当前路径 → 原生目录选择 → 二次确认条（目标路径 + 迁移说明 + 开始复制/取消）→ 后台线程执行迁移、界面显示「正在复制数据，请勿关闭应用…」→ 成功显示「数据已保存，重启应用后生效」；运行中/停止中禁止迁移；失败显示对应本地化错误且路径不变。迁移期间 `data_base_dir_busy` 禁用确认/取消/重新选择。

## 5. i18n（`src/i18n.rs`）

- 语言 `Locale`：`ZhCn`（`zh-CN`）、`EnUs`（`en-US`）。其他语言在 W1-12 一律回退英文；系统语言解析 `resolve_locale_from_language_tag`：`zh` 前缀（含 `zh-Hant-TW`）→ 中文，其余/缺失 → 英文。
- 偏好 `LocalePreference`：`System` / `ZhCn` / `EnUs`；`next()` 循环 `System → ZhCn → EnUs → System`；`resolve(system_locale)` 解析生效语言。写回时同时写 `locale`/`localePreference`/`uiLocale`/`uiLocalePreference` 四个字段兼容旧桌面。
- 系统语言探测：Windows 调 `windows_sys::Win32::Globalization::GetUserDefaultLocaleName`（Cargo 新增 `windows-sys` 的 `Win32_Globalization` feature）；Unix 读 `LC_ALL` → `LC_MESSAGES` → `LANG`。
- 目录：`ZH_CN` / `EN_US` 各 486 键（W1-12 基线 101 键，W2-01 增加菜单/托盘/关于/通知/快捷键/系统设置 102 键，W2-02 增加分区/搜索/网络/引导等 138 键，后续 W2-08～W2-10 增浏览器/设计模式/CUA/观测入口等键）（`a11y.*`、`common.*`、`onboarding.*`、`settings.*`、`sidebar.*`、`topbar.*`、`menu.*`、`tray.*`、`about.*`、`notification.*`、`shortcuts.*`）；`t` 回退顺序：目标语言 → 英文 → 键名；`format` 按 `{name}` 替换，缺参保留占位符使缺失可见。
- 键检查（`validate_catalogs`）：重复键、zh/en 键集合差异、占位符集合差异都判失败；单测 `catalogs_are_complete_and_consistent` 锁住。
- 已接入范围：顶栏按钮与主题提示、侧栏工具提示/原生壳副标题/工作区标题、首次引导、设置面板全部控件与错误/状态提示、无障碍区域名称。其余旧面板文案按后续切片迁移。

## 6. 无障碍基础（AccessKit）

- 区域角色与名称：
  - 根容器：`Role::Application` + `aria_label("NIBI Desktop")`；
  - 侧栏容器：`Role::Navigation` + `a11y.sidebar`；
  - 主工作区：`Role::Main` + `a11y.main`；
  - 顶栏：`Role::Toolbar` + `a11y.topbar`；
  - 状态胶囊：`Role::Status`，名称取当前状态文本；
  - 会话滚动区：`Role::Document` + `a11y.conversation`；
  - 首次引导浮层：`Role::Dialog` + `onboarding.title`；
  - 设置面板：`Role::Region` + `a11y.settings`。
- 控件名称：按钮可见标签直接作为可访问名；纯图标按钮以 tooltip 作为名称回退，主题切换按钮额外显式设置 `accessibility_label(a11y.theme_toggle)`；会话搜索、Composer、终端字体、回复语言输入框设置 `aria_label`。
- GPUI 由 AccessKit 映射到平台无障碍树（Windows UIA / macOS AX / Linux AT-SPI）；`accessibility_id` 在按钮 API 可用，用于后续稳定标识。
- 验证边界：W1-12 通过编译与静态角色/标签接线验证，未加入自动化无障碍树断言（无头 GPUI 测试未启用 `test-support`）；真机 UIA/AX 冒烟留给人工/后续测试切片。

## 7. 验证与测试

本地执行：

```bash
cd apps/nibi-desktop-gpui
cargo fmt
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo deny check
cargo audit
```

结果（2026-12-20）：

- `cargo clippy --locked --all-targets -- -D warnings`：通过。
- `cargo test --locked`：单元测试 233 passed / 0 failed / 3 ignored（较 W1-11 的 217 增加 16 项：i18n 3、appearance 3、settings 新增 4、data_root 5、theme 新增 1）；fake-kernel 契约 7 passed。
- `cargo deny check`：advisories/bans/licenses/sources ok（仅有既有 duplicate 警告）。
- `cargo audit`：5 个既有 unmaintained 警告（paste、ttf-parser、zbus_names、zvariant、zvariant_derive），无新漏洞；依赖只增加 `windows-sys` 的 `Win32_Globalization` feature，`Cargo.lock` 未变化。
- 本地未跑旧仓库全量/受影响测试，按项目纪律交由 GitHub Actions。未进行真实窗口 UI 人工点验（数据目录选择框、系统主题切换、字体缩放观感），相关行为由纯逻辑单测与代码路径保证，真机验收列入后续验证项。

## 8. 后续（W2-02 / W2-12）

- W2-02：已完成完整设置分区/搜索/跳转、代理/CA、硬件加速兼容开关、托盘/保活/自动归档/通知、窗口尺寸/缩放 UI、两步引导与数据迁移入口（见 `docs/desktop/gpui-settings-system.md`）；设置同步的外部 Agent 导入与六类数据同步仍归 W2-07，真机取消/中断恢复演练待做。
- W2-12：ja/ko/ru/es/pt/hi/id/tr 懒加载与回退、快捷键录制/系统缩放、系统外观细节/减少动效/高对比、菜单/托盘/通知本地化；把旧桌面 8000+ 键消息表按模块迁入原生目录。
- i18n：持续把剩余壳层文案替换为目录键，并对新增键运行 key-check。
- 无障碍：补充无障碍树自动化测试或人工 UIA/AX 检查清单，完善列表项/菜单项/交互卡片角色与焦点顺序。
