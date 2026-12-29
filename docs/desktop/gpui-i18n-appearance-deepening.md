# GPUI 多语言懒加载与宣纸书案外观深化规格（W2-12）

> 状态：规格先行（待实现）  
> 分支：`feat/gpui-desktop`  
> 对应计划：`W2-12`（承接 `W1-12`、`W2-01`、`W2-02`、`W2-11`；后续 UI 拆分见 `gpui-folio-desk-ui-overhaul.md`）  
> 真源约束：  
> - 语言契约真源：[`packages/shared/src/protocol.ts`](../../packages/shared/src/protocol.ts)、[`packages/shared/src/locale.ts`](../../packages/shared/src/locale.ts)  
> - 设计与 token 数值真源：[`DESIGN.md`](../../DESIGN.md)、[`docs/design/folio-desk-themes.md`](../design/folio-desk-themes.md)、[`packages/ui/src/styles.css`](../../packages/ui/src/styles.css)（本文不复制任何色值）

## 1. 背景与现状缺口（基于当前源码）

| 模块 | 当前源码事实 | 需收口缺口 |
| --- | --- | --- |
| [`i18n.rs`](../../apps/nibi-desktop-gpui/src/i18n.rs) | 仅定义 `Locale::{ZhCn, EnUs}`，静态数组 `ZH_CN`（555 键）与 `EN_US`（555 键，键集合一致，`validate_catalogs` 已在 `i18n.rs:163` 存在），`lookup` 为线性扫描；`resolve_locale_from_language_tag` 仅识别 `zh*` 其余全回退 `en-US` | 扩展为 10 语种、改为 `OnceLock` 按语种懒加载哈希索引、补齐 `resolveLocaleFromLanguageTag` 语义并扩展 `validate_catalogs` 覆盖 10 语种 |
| [`settings.rs`](../../apps/nibi-desktop-gpui/src/settings.rs) | `parse_locale_fields` 直接比较 `ui == legacy`，`update_locale` 将 `resolved.key()` 直接写入旧字段 `locale` | 扩展 10 语种后若不按降级兼容双写，NIBI 4.1 及更早版本的严格 `z.enum(["zh-CN","en-US"])` 会 `safeParse` 失败并重置整份 `setting.json` |
| [`theme.rs`](../../apps/nibi-desktop-gpui/src/theme.rs) / [`appearance.rs`](../../apps/nibi-desktop-gpui/src/appearance.rs) | 主题中文名为「宣纸浅 / 雾色 / 墨夜深 / 曜石」，与 [`folio-desk-themes.md`](../design/folio-desk-themes.md) 的「宣纸浅 / 石膏灰 / 暖墨暗 / 冷曜石」不一致；`AppearanceSettings` 仅含 `theme`/`ui_font_size_px`/`code_font_size_px` | 统一五卡名称；新增高对比度与减少动效偏好及 OS 状态监听；色板语义对齐 `packages/ui/src/styles.css` |
| [`shortcuts.rs`](../../apps/nibi-desktop-gpui/src/shortcuts.rs) | `is_gpui_modifier_key` 仅过滤 `shift`/`control`/`alt`/`platform`/`function` | 需覆盖纯修饰键别名（含 `meta`/`ctrl`/`super`）并确保录制态不会将纯修饰键误判为非法键或提交绑定 |
| 穷举 `match` 消费方 | `force_update.rs`（`resolve_force_update_download_url`）、`updater.rs`（`format_release_date_utc`）、`app/share_view.rs`（`access_mode_label`）、`app/settings_view.rs`（`locale_pref_key`）、`app/actions/feedback.rs` | 扩展 `Locale` / `LocalePreference` 变体后必须分别迁至 `to_zh_or_en_locale`、`Locale::key()` 或 `LocalePreference` 本名/键方法 |

> 注：[`apps/nibi-desktop-gpui/src/i18n.rs`](../../apps/nibi-desktop-gpui/src/i18n.rs) 在 `HEAD` 基线中 `ZH_CN` 与 `EN_US` 均为 555 键且键集合完全对齐（`ZH - EN` 与 `EN - ZH` 均为空集）；后续扩展至 10 语种时继续沿用 `validate_catalogs` 门禁。

## 2. 十语种模型、`OnceLock` 懒加载与回退链

### 2.1 支持语种与本名

顺序严格对齐 `SUPPORTED_LOCALES`（[`packages/shared/src/protocol.ts`](../../packages/shared/src/protocol.ts)）与 `LOCALE_NATIVE_NAMES`（[`packages/shared/src/locale.ts`](../../packages/shared/src/locale.ts)）。语言选择器固定显示各语言本名，不随当前界面语言翻译。

| `Locale` 键 | Rust 变体 | 本名（`LOCALE_NATIVE_NAMES`） | 系统语言标签映射规则 |
| --- | --- | --- | --- |
| `zh-CN` | `ZhCn` | 中文简体 | `zh*`（含繁体） |
| `en-US` | `EnUs` | English | 默认兜底，及非巴西地区的 `pt-*` |
| `ja-JP` | `JaJp` | 日本語 | `ja*` |
| `ko-KR` | `KoKr` | 한국어 | `ko*` |
| `es-ES` | `EsEs` | Español | `es*` |
| `pt-BR` | `PtBr` | Português (Brasil) | `pt` 无两位字母地区子标签（跳过 4 位书写系统子标签）或地区为 `br` |
| `ru-RU` | `RuRu` | Русский | `ru*` |
| `id-ID` | `IdId` | Bahasa Indonesia | `id*` 或历史码 `in*` |
| `hi-IN` | `HiIn` | हिन्दी | `hi*` |
| `tr-TR` | `TrTr` | Türkçe | `tr*` |

- `resolve_locale_from_language_tag(tag)` 与 TS 版 `resolveLocaleFromLanguageTag` 完全等价：去空白、转小写、`_` 换 `-`、按 `-` 分词匹配主子标签；`pt` 额外查找首个 `/^[a-z]{2}$/` 地区子标签。
- `to_zh_or_en_locale(locale)` 规则：`ZhCn` → `ZhCn`，其余 9 语种一律映射 `EnUs`。**仅**用于官网/文档链接、仅返回中英内容的服务端契约、Bot 消息等双语场景；HTTP `X-Client-Language` 等请求头**必须**传递真实 `Locale::key()`。

### 2.2 `OnceLock` 懒加载与查找回退链

- **加载时机**：启动阶段仅初始化当前解析语种与兜底基准 `en-US`；其余 8 语种通过各自的 `static OnceLock<CatalogMap>`（内部为 `HashMap<&'static str, &'static str>` 或解码后的只读索引）在首次调用 `t(locale, key)` 时经 `get_or_init` 懒加载，避免冷启动一次性解析全部 10 套文案表。
- **并发与只读性**：`OnceLock` 初始化后全程无锁并发读取，菜单、托盘、通知与 GPUI 渲染线程可安全共享同一只读引用。
- **回退链（唯一语义）**：
  1. 命中目标语种索引表 → 返回对应译文；
  2. 未命中目标语种 → 查找 `en-US` 基准表；
  3. 仍未命中 → 原样返回键名 `key`（便于开发期与验收期显性发现缺键，禁止静默返回空串）。
- **占位符规则**：延续 `i18n::format(locale, key, args)` 按 `{name}` 替换；未提供的占位符原样保留，不静默吞掉。
- **目录校验（`validate_catalogs`）**：
  - `zh-CN` 与 `en-US` 必须键集合完全一致、无重复键、占位符集合完全一致。
  - 其余 8 语种允许渐进补全缺键（运行时回退 `en-US`），但**不得**出现重复键，**不得**包含未在 `en-US` 定义的幽灵键，且所有已存在键的 `{name}` 占位符集合必须与 `en-US` 完全一致。

## 3. `setting.json` 降级兼容双写契约

背景：NIBI 4.1 及更早版本的设置校验 schema 使用严格枚举 `locale: z.enum(["zh-CN","en-US"])` 与 `localePreference: z.enum(["system","zh-CN","en-US"])` 且无 `catch`。一旦旧字段写入 `ja-JP` 等新值，旧版本 `safeParse` 失败时会把**整份设置**退回默认值并在下次写入时覆盖磁盘。

### 3.1 落盘双写规则（对齐 `packages/shared/src/locale.ts`）

| 内存真实 `localePreference` | 内存解析 `locale` | 旧字段 `locale` | 旧字段 `localePreference` | 新字段 `uiLocale` | 新字段 `uiLocalePreference` |
| --- | --- | --- | --- | --- | --- |
| `system` | `zh-CN` | `"zh-CN"` | `"system"` | `"zh-CN"` | `"system"` |
| `system` | `ja-JP` | `"en-US"` | `"system"` | `"ja-JP"` | `"system"` |
| `zh-CN` | `zh-CN` | `"zh-CN"` | `"zh-CN"` | `"zh-CN"` | `"zh-CN"` |
| `en-US` | `en-US` | `"en-US"` | `"en-US"` | `"en-US"` | `"en-US"` |
| `ja-JP`（及其余 7 语种） | `ja-JP` | `"en-US"` | `"en-US"` | `"ja-JP"` | `"ja-JP"` |

- 写盘约束：
  - `locale` = `to_zh_or_en(resolved)`（只写 `"zh-CN"` / `"en-US"`）。
  - `localePreference` = `system` 时写 `"system"`，否则 `to_zh_or_en(preference)`；**非中文非英文绝不降级成 `"system"`**，否则中文系统上的旧版会解析出中文并回写 `locale`，偏离用户选择非中文语言的意图。
  - `uiLocale` / `uiLocalePreference` 保存真实 10 语种值（旧版 schema 默认 strip 未知字段，会忽略它们）。
  - 写盘沿用 `settings::update_if_changed`：保留未知字段、唯一临时文件原子替换。

### 3.2 读取裁决与迁移流程

```mermaid
flowchart TD
    Raw["setting.json 原始 JSON"] --> CheckLegacy{"legacy 字段是否含非中英/system 新值?"}
    CheckLegacy -- 是 --> MarkMigrate["标记需尽快迁移写盘 (对照 TS hasLegacyIncompatiblePersistedLocale，Rust 拟新增同名 snake_case 函数)"]
    CheckLegacy -- 否 --> CheckUiLocale
    MarkMigrate --> CheckUiLocale{"uiLocale 合法 且 (locale 缺失 或 toZhOrEn(uiLocale) == locale)?"}
    CheckUiLocale -- 是 --> UseUiLocale["采信 uiLocale"]
    CheckUiLocale -- 否 --> UseLegacyLocale["采信 locale (缺失则回退默认)"]
    Raw --> CheckUiPref{"uiLocalePreference 合法 且 (localePreference 缺失 或 toLegacyPref(uiLocalePreference) == localePreference)?"}
    CheckUiPref -- 是 --> UseUiPref["采信 uiLocalePreference"]
    CheckUiPref -- 否 --> UseLegacyPref{"localePreference 合法?"}
    UseLegacyPref -- 是 --> TakeLegacyPref["采信 localePreference"]
    UseLegacyPref -- 否 --> OnlyLocale{"旧文件仅含 locale?"}
    OnlyLocale -- 是 --> InferExplicit["推断为显式偏好 (zh-CN / en-US)"]
    OnlyLocale -- 否 --> DefaultSystem["回退 system"]
```

- **防回盖规则**：若用户或旧版写入者手动修改了旧字段 `locale` / `localePreference`，导致其与新字段的降级值不一致，读取时**以旧字段为准**，避免新字段覆盖外部修改。
- **兼容性迁移**：内部测试期写入旧字段的 `ja-JP` 等新值在读取时仍可识别，并在启动/下次保存时经双写入口收敛为兼容格式。

### 3.3 语言切换状态所有者与同步时序

```mermaid
sequenceDiagram
    participant UI as "设置页 / 语言选择器"
    participant State as "NibiDesktopApp (唯一内存态)"
    participant Settings as "settings.rs (setting.json)"
    participant I18n as "i18n.rs (OnceLock 目录)"
    participant Shell as "Menus / Tray / Notifications"

    UI->>State: 选择 LocalePreference (如 ja-JP / system)
    State->>I18n: resolve_locale_from_language_tag / 触发对应 OnceLock 懒加载
    I18n-->>State: 返回解析后的 Locale
    State->>Settings: update_locale(preference, resolved) 双写四字段
    Settings-->>State: 原子落盘成功
    State->>Shell: refresh_application_menus + Tray::set_locale
    State->>UI: cx.notify() 重绘界面与 AccessKit 标签
```

## 4. 宣纸书案五卡画廊、高对比度与减少动效

### 4.1 五卡主题画廊

设置页外观分区由单一循环按钮升级为五张主题单选卡画廊，名称与 [`docs/design/folio-desk-themes.md`](../design/folio-desk-themes.md) 完全对齐（修正当前 `theme.rs` 与 `i18n.rs` 中的「雾色 / 墨夜深 / 曜石」旧称）：

| 偏好值（兼容别名） | 设置页规范名称 | i18n 键 | 气质与强调色角色 |
| --- | --- | --- | --- |
| `system` | 跟随系统 | `settings.theme.system` | 按 OS 明/暗解析为 `nibi-light` 或 `nibi-dark` |
| `nibi-light`（`light`） | 宣纸浅（默认） | `settings.theme.light` | 暖纸面 + 海军蓝墨 + 陶土橙 |
| `nibi-mist`（`mist`） | 石膏灰 | `settings.theme.mist` | 冷雾纸面 + 墨青字 + 石青 |
| `nibi-dark`（`dark`） | 暖墨暗 | `settings.theme.dark` | 中性炭黑 + 奶油金 |
| `nibi-obsidian`（`obsidian`） | 冷曜石 | `settings.theme.obsidian` | 曜石蓝黑 + 冷白字 + 海沫青 |

- **Token 唯一真源**：所有色彩、表面层级、纸面光晕与阴影 token 数值**只**以 [`packages/ui/src/styles.css`](../../packages/ui/src/styles.css) 为准；本文及 GPUI 外观文档不复制任何十六进制色值。主题缩略卡色板仅作装饰性预览，不是 token 真源。
- **语义对齐**：GPUI `ThemeKind` 渲染消费语义角色（`paper` / `sidebar` / `card` / `ink` / `ink_subtle` / `accent` / `border` / `primary` / `primary_foreground` / `brand` / `success` / `error` / `error_bg`），与 `styles.css` 的 `.theme-nibi-*` 一一对应。

### 4.2 高对比度与减少动效联动

扩展 `AppearanceSettings`（持久化于 `<config_dir>/gpui-desktop.json`，保持未知字段与 `codePreview.fontSizePx` 同步）：

- `highContrast`: 布尔值（对应 Rust 字段 `high_contrast: bool`，默认 `false`），与 OS `prefers-contrast: more` 取逻辑或生效。
- `reducedMotion`: 布尔值（对应 Rust 字段 `reduced_motion: bool`，默认 `false`），与 OS 减少动效设置取逻辑或生效。

```mermaid
flowchart LR
    File["gpui-desktop.json"] --> Merge["AppearanceSettings 解析"]
    OS["OS 外观监听 (明暗 / 高对比 / 减少动效)"] --> Merge
    Merge --> Resolved["ResolvedAppearance (ThemeKind + high_contrast + reduced_motion)"]
    Resolved --> Tokens["语义 token 角色 (对照 packages/ui/src/styles.css)"]
    Resolved --> Motion["动画与过渡门控"]
    Resolved --> UI["GPUI 窗口与无障碍重绘"]
```

- **高对比度契约**：
  - 常规模式：所有文本与表面组合（含 `*-surface`）对比度 `>= 4.5:1`（对齐 [`DESIGN.md`](../../DESIGN.md) L68/L165）。
  - 高对比模式（OS `prefers-contrast: more` 或 `highContrast == true`）：`>= 7.0:1` 与卡片/输入边线强化属**本规格新增目标**（现行 `DESIGN.md` 仅要求 `4.5:1`，现行 [`packages/ui/src/styles.css`](../../packages/ui/src/styles.css) 的 `@media (prefers-contrast: more)` 仅覆盖滚动条变量 `--color-scrollbar-thumb`、`--color-scrollbar-thumb-hover`、`--color-scrollbar-track`）。后续需同步补齐前景、次要文案、边框、焦点环及卡片/输入边线在高对比下的语义 token 强化。
  - 状态表达禁止仅依赖颜色，必须同时配文字符号或图标语义。
- **减少动效契约**：
  - 当 OS 减少动效开启或 `reducedMotion == true` 时：
    - 主题切换跳过过渡动画，直接应用目标语义角色；
    - 顶栏工作指示器（四阶段羽阵，i18n 键统一为 `chat.workingPhase.starting|thinking|tooling|generating`）改为静态可辨识阶段形态，不运行连续呼吸或旋转动画；
    - 侧栏、居中模态抽屉与悬停浮层取消位移动画与淡入淡出延迟。
  - 与窗口隐藏降频（见 `gpui-phase3-zero-node-rustification.md` 及 `styles.css` 的 `html[data-document-hidden]`）叠加生效：任一条件成立即暂停动画。

## 5. 快捷键录制与系统缩放深化

### 5.1 纯修饰键过滤（基于 [`shortcuts.rs`](../../apps/nibi-desktop-gpui/src/shortcuts.rs)）

- 纯函数 `record_shortcut_binding` 处理 `ShortcutKeyInput` 时按以下顺序判定：
  1. `is_held == true` → 返回 `ShortcutRecordResult::Pending`（忽略按住连发）。
  2. `key` 为空，或属于纯修饰键 → 返回 `ShortcutRecordResult::Pending`，界面保持「按下新组合…」等待主键。
     - 过滤清单（大小写不敏感）：`shift`、`ctrl`、`control`、`alt`、`meta`、`platform`、`super`、`function`（补齐现有 `is_gpui_modifier_key` 对 `meta`/`ctrl`/`super` 的覆盖）。
  3. `escape` / `backspace` → 纯函数（`shortcuts.rs:903-905`）统一返回 `ShortcutRecordResult::InvalidKey`；由上层录制状态机分别拦截执行「取消录制」与「恢复默认（默认键被同作用域其他命令占用时拒绝并提示）」。
  4. 按键归一化后若无修饰键且非命名键 → `InvalidNoModifier`；不支持键或 macOS 同时按下 `Ctrl`+`Platform` → `InvalidKey`。
- 冲突检测维持现有 `ShortcutScope::{Global, Composer}` 隔离与平台物理等价口径（`Apple` vs `Other`），25 条命令表与 `setting.json.shortcutBindings` 格式不变。

### 5.2 系统缩放协同

- `desktopZoomLevel`（`-3..=5`，步进 `1.1`）、`uiFontSizePx`（`12–20`，默认 `14`）、`codeFontSizePx`（`12–20`，默认 `12`）三者正交叠加，不互相覆盖。
- 系统 DPI / 显示器切换或缩放级别变更时：同步更新 GPUI `rem` 基准与布局缩放系数，并触发 `sync_browser_host_layout` 重新计算嵌入 WebView2 子 HWND 物理 bounds；界面字号缩放严禁改变非界面代码/终端独立字号设置。

## 6. 菜单、托盘与通知全本地化

| 原生壳入口 | 现有文件 | 本地化要求与切换时机 |
| --- | --- | --- |
| 应用菜单栏 | [`app/menus.rs`](../../apps/nibi-desktop-gpui/src/app/menus.rs)、[`app/actions/native_shell.rs:342`](../../apps/nibi-desktop-gpui/src/app/actions/native_shell.rs#L342) | `build_application_menus(locale, zoom_level, production, update_item)` 全部标题/项/动态更新文案走 `i18n::t` 与 `i18n::format`；切换语种时调用 `app/actions/native_shell.rs:342` 的 `refresh_application_menus` 同步更新 macOS 原生菜单与 Windows/Linux `AppMenuBar` |
| 系统托盘 | [`native_shell.rs`](../../apps/nibi-desktop-gpui/src/native_shell.rs) | `tray_menu_entries(locale, production_flavor)` 全部条目（打开、新建任务、打开工作区、production 检查更新、关于、导出日志、退出）与 `tray.tooltip` 在语种变更时通过 `Tray::set_locale` 实时刷新 |
| 系统任务通知 | [`task_notifications.rs`](../../apps/nibi-desktop-gpui/src/task_notifications.rs) | 终态与阻塞交互通知在生成时读取当前解析 `Locale`，走 `i18n::t` / `i18n::format`；`has_localized_copy()` 拒绝空标题/空正文并记日志；所有 10 语种经回退链保证非空 |

## 7. 验收场景

1. **10 语种懒加载与回退**：单测验证 `OnceLock` 惰性初始化（仅访问目标语种与 `en-US`）；缺失键依次回退 `en-US` → 键名；`resolve_locale_from_language_tag` 覆盖 `zh-TW`、`in-ID`、`pt-BR`、`pt-PT`、`ja_JP`、空值等样例与 TS 端完全一致。
2. **目录校验门禁**：`validate_catalogs` 断言 `zh-CN` / `en-US` 键集合完全对齐、10 语种无重复键、无幽灵键、占位符集合与 `en-US` 严格一致。
3. **4.1 降级兼容双写**：单测验证写入 `ja-JP` / `ko-KR` 等偏好后，`setting.json` 的 `locale` 为 `"en-US"`、`localePreference` 为 `"en-US"`，`uiLocale` / `uiLocalePreference` 为真实语种；手改旧字段后读取优先采信旧字段；启动检测到旧字段含非法新值时触发迁移写盘。
4. **五卡画廊与偏好解析**：UI 可切换全部 5 张卡片（跟随系统/宣纸浅/石膏灰/暖墨暗/冷曜石），兼容读取 `light`/`mist`/`dark`/`obsidian` 与 `nibi-*`；高对比开启时关键文本/表面满足 `>= 7.0:1`（常规 `>= 4.5:1`）；减少动效开启时主题切换/指示器/模态无过渡动画。
5. **快捷键纯修饰键过滤**：依次输入单独的 `Shift`、`Ctrl`、`Control`、`Alt`、`Meta`、`Platform`、`Super`、`Function` 以及 `is_held=true` 均返回 `ShortcutRecordResult::Pending`，不报错不落盘。
6. **原生壳全本地化**：切换为 `ja-JP` / `en-US` / `zh-CN`（及缺键语种）后，应用菜单、动态更新菜单项、托盘 tooltip 与右键菜单、新触发的系统通知文案立即更新，无硬编码中文残留。
7. **穷举 `match` 编译检查**：扩展 10 语种后 `force_update.rs`、`updater.rs`、`app/share_view.rs`、`app/settings_view.rs`、`app/actions/feedback.rs` 与全仓 `cargo clippy --locked --all-targets -- -D warnings` 及 `cargo test --locked` 全部通过。
