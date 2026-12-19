# GPUI 原生壳统一路径解析（W0-02）

> 状态：已实现  
> 日期：2026-12-20  
> 适用：`apps/nibi-desktop-gpui`

## 1. 产品规则

GPUI 壳与 Electron Host / Rust 内核共用同一套本机数据布局，路径解析只有一处实现
（`apps/nibi-desktop-gpui/src/paths.rs` 的 `ShellPaths`）：

| 概念 | 解析规则（优先级从高到低） | 说明 |
|---|---|---|
| `home` | 平台家目录：Windows `USERPROFILE`，其他 `HOME` | 空串视为未设置 |
| `settings_dir` | `NIBI_SETTINGS_DIR` → `<home>/.nibi/v2` | `setting.json` 所在目录；与 Electron `settingService.getSettingsDir()`、内核固定设置路径一致，**不**跟随 `dataBaseDir` 迁移 |
| `data_base` | `NIBI_DATA_BASE_DIR` → `setting.json.dataBaseDir`（bootstrap 指针）→ `<home>` | `~` 展开；相对路径按 `home` 解析（与内核 `NibiPaths` 同口径） |
| `config_dir` | `<data_base>/.nibi/v2` | 凭据、`provider_config.json`、`tasks-index.sqlite`、壳自己的 `gpui-desktop.json` / `gpui-task-index.json` |
| `storage_root` | `NIBI_STORAGE_DIR` → `<home>/.nibi` | CLI 会话库、插件、日志的根（`<storage_root>/cli/...`），与内核 `storage.dir` 缺省一致 |

环境变量值 trim 后为空按未设置处理；`~`、`~/...`、`~\...` 展开到 `home`。

### 旧 Electron `setting.json.dataBaseDir` bootstrap

- `setting.json` 始终位于 `settings_dir/setting.json`（默认 `~/.nibi/v2/setting.json`）。
- 未设置 `NIBI_DATA_BASE_DIR` 时，壳读取 bootstrap `setting.json` 的 `dataBaseDir`
  （非空字符串），将其作为 `data_base`。这与 Electron 主进程 `applyEarlyDataBaseDirBootstrap`
  → `buildHostProcessEnv` 注入 `NIBI_DATA_BASE_DIR` 的行为等价。
- 壳拉起内核 / CLI 子进程（`nibi-rs app-server`、`login`、`logout`、`provider`）时，若
  `NIBI_DATA_BASE_DIR` 未设置且 bootstrap 解析出的 `data_base` 不等于 `home`，则向子进程注入
  `NIBI_DATA_BASE_DIR=<data_base>`，保证内核与壳读写同一个 `<data_base>/.nibi/v2`。
- `NIBI_STORAGE_DIR` / `NIBI_SETTINGS_DIR` 只从进程环境继承，壳不推导新值。

### 内核不读取 `NIBI_HOME`

壳不设置也不读取 `NIBI_HOME`；所有路径只来自上表三个环境变量与 bootstrap 映射。

## 2. 状态所有者与接口

- 所有者：`paths::ShellPaths`（`ShellPaths::resolve()` 读进程环境与 bootstrap 文件；
  `ShellPaths::resolve_with(&PathEnv, bootstrap_data_base)` 可注入测试）。
- 各模块只通过 `ShellPaths` 取路径，不得再自行拼 `~/.nibi/v2`：
  - `settings.rs` → `settings_file()`（`setting.json`，反向请求的运行时偏好也读它）
  - `kernel.rs` → `settings_file()`（`recent_workspaces` / 反向请求）、`apply_child_env()`
  - `theme.rs` → `theme_file()`（`config_dir/gpui-desktop.json`）
  - `task_index.rs` → `task_index_file()`（`config_dir/gpui-task-index.json`，后续 W1-04 迁移到 SQLite）
  - `models.rs` → `provider_config_file()`（`config_dir/provider_config.json`）
  - `account.rs` → `credentials_file()`（`config_dir/credentials.json`，只探测键，不读密钥）
- 预留：`tasks_index_sqlite()`（`config_dir/tasks-index.sqlite`）、`cli_root()`（`storage_root/cli`）。

## 3. 验收场景（单测）

1. 无环境变量：`data_base == home`，`settings_dir == config_dir == <home>/.nibi/v2`，
   `storage_root == <home>/.nibi`。
2. 三个环境变量同时设置：各自独立生效；`config_dir` 跟 `NIBI_DATA_BASE_DIR` 走；
   `settings_dir` 跟 `NIBI_SETTINGS_DIR` 走；子进程不注入 `NIBI_DATA_BASE_DIR`。
3. 空串/空白环境变量回退默认。
4. bootstrap `dataBaseDir`：仅当 `NIBI_DATA_BASE_DIR` 未设置时生效；`settings_dir` 不变；
   子进程注入映射返回该 `data_base`；`NIBI_DATA_BASE_DIR` 优先于 bootstrap。
5. `~` 与相对路径展开：`~`、`~/x`、`~\x`、`rel` 均落在 `home` 下。
6. bootstrap 文件读取：缺失 / 非 JSON / `dataBaseDir` 非字符串或空白 → `None`；超 4 MiB 忽略。
