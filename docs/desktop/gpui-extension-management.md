# GPUI 原生壳扩展管理 CRUD / 市场（W2-03）

> 分支：`feat/gpui-desktop`  
> 对应计划：`W2-03`（扩展管理 CRUD/市场），依赖 `W0-01` 与 W2-02 的设置分区/搜索基础。

## 1. 范围与结论

W2-03 在 `apps/nibi-desktop-gpui` 把旧 Electron/Node Host 的扩展管理面按现有磁盘契约移植为纯 Rust 的本地 CRUD：

- **插件**：发现/读取插件清单与权限（`plugin.json` / `.claude-plugin/plugin.json` / `.codex-plugin/plugin.json` / `.zcode-plugin/plugin.json`，展开 `extensions["com.nibistudio.nibi"]`），启停、首次启用/社区安装的权限风险确认、卸载（安装记录写 `removed` 墓碑并清理受控缓存/数据目录；内置插件写 `suppressedBuiltins`）、恢复内置插件；每次启停/同意/卸载/恢复/市场操作写 `plugin-audit.ndjson`。
- **插件市场**：市场源增删（仅本地目录或 `marketplace.json` 文件源；官方 `nibi-official` 不可删除）、本地源刷新、从已缓存/本地清单安装、已安装旧版本显示「更新」并升级（版本变化需重新确认权限）。`installed_version` 来自 `installed_plugins.json`。
- **MCP**：用户/工作区 `mcp.servers` 增改删、启停与配置校验（stdio/http/sse/streamableHttp、url/http(s)、command/args/env/headers/oauth/timeoutMs）；保留未知字段，读取时 NIBI 配置优先、空则回退 `.agents/mcp.json`。
- **Skills / Commands / Subagents / Hooks**：受控根目录内 Markdown/配置 CRUD 与启停，写回现有 `config.json` 开关（`skills[path]`、`command[path]`、hooks 事件数组）与 `v2/agents-state.json` 的 `disabledAgentIds`；工作区子代理始终启用。
- **Memory / Output Style / Personalization**：用户级 `MEMORY.md`、项目记忆文件（workspace id 目录）、`~/.nibi/AGENTS.md`（100 KB 上限）、`~/.claude/output-styles/*.md` 与 `~/.claude/settings.json` 的 `outputStyle` 激活/CRUD。
- **UI 接线**：设置页 Plugin / MCP / Skill / Commands / Hooks / Subagents / Personalization / Memory 分区由占位改为 `render_extension_manager`；切分区、打开设置与手动刷新时异步读取快照并刷新编辑器；删除/卸载/删市场/卸载插件均需二次点击确认；保留跳转会话资源面板与运行中子代理面板入口。

未在本轮覆盖的边界（明确留给后续任务）：网络市场源抓取/下载/刷新、插件包签名与撤销/付费门禁、插件执行宿主/UI bridge/沙箱、工作区 MCP trust 与共享开关、MCP OAuth 运行时授权流、Hook 工作区信任评审流、资源面板中的扩展编辑入口（当前编辑全部在设置分区完成）。

> W2-04 已在此基础上补齐：签名撤销快照、包 hash 同意绑定、付费 License `plugins` 门禁、工作区 MCP trust、Node 扩展宿主/能力授权与 `mcp/ui*` 桥接；建议以 [`plugin-security-and-runtime.md`](plugin-security-and-runtime.md) 为准了解现行行为（网络市场刷新、WebView 页面沙箱渲染等剩余边界见该文 §7）。

## 2. 事实源与磁盘契约（`src/extensions.rs`）

扩展数据直接复用旧客户端与 Rust 内核的现有文件位置，不另建存储：

| 数据 | 路径/键 |
|---|---|
| 用户配置 | `<storage_root>/cli/config.json`（`plugins.dirs/enabledPlugins/suppressedBuiltins/options`、`mcp.servers`、`skills[path].enable`、`command[path].enable`、`hooks.enabled/events`） |
| 工作区配置 | `<workspace>/.nibi/config.json`（插件覆盖、MCP、Hooks） |
| 插件安装状态 | `<cli>/plugins/installed_plugins.json`（`plugins` 数组或对象；`state=="removed"` 为墓碑）、`known_marketplaces.json`、`marketplaces/<id>/marketplace.json`、`cache/<marketplace>/<name>/<version>` |
| 插件权限/审计 | `<cli>/plugins/plugin-consents.json`（`{version:1, plugins:{id:{grantedAt,permissions,version}}}`）、`plugin-audit.ndjson`（事件类型白名单，W2-03 新增 `plugin_installed` / `plugin_uninstalled` / `plugin_restored` / `marketplace_added` / `marketplace_removed` / `marketplace_refreshed` 等） |
| Skills | `~/.nibi/skills`、`~/.agents/skills`、`<ws>/.nibi/skills`、`<ws>/.agents/skills` 下 `SKILL.md`（frontmatter `name`/`description`） |
| Commands | `~/.nibi/commands`、`~/.agents/commands`、`<ws>/.nibi/commands`、`<ws>/.agents/commands` 下 `.md`（`description`/`argument-hint` + 正文） |
| Subagents | `<storage_root>/agents/*.md`、`<ws>/.nibi/agents/*.md`；状态 `<storage_root>/v2/agents-state.json` 的 `disabledAgentIds`（仅 `user:user:<lower>` 生效） |
| Hooks | 用户/工作区 `config.json` 的 `hooks.events.<Event>[].hooks[]`（`type`/`command`/`enabled`/`matcher` 等既有字段） |
| Memory | 用户 `~/.claude/memory/MEMORY.md`；项目 `<cli>/memories/projects/<workspaceId>/memory/*.md` |
| Output Style / Personalization | `~/.claude/output-styles/*.md`（`name:`/`description:` 头部 + 正文）、`~/.claude/settings.json` 的 `outputStyle`；`~/.nibi/AGENTS.md` ≤ 100 KB |

基元纪律：

- 所有 JSON 写入走同目录唯一临时文件 + 原子重命名，保留未知字段；坏 JSON 返回错误而不覆盖。
- 路径/标识符校验：`is_valid_identifier`、`is_valid_path_segment`、`canonical_parent_inside`/`path_is_inside` 阻断裂表、路径越界与符号链接逃逸；插件目录复制不跟随符号链接并跳过 `.git`/`node_modules`。
- 插件权限集合 `filesystem.read/write/network/process/code/full-access`；hooks/MCP/runtime 分别推导 `process`/`network`/`code`；`community`/`local` 移除 `full-access`；`consent_covers(permission, version)` 按版本与权限集合判断。

## 3. 代码结构

- `src/extensions.rs`：数据模型、路径解析（`ExtensionPaths::resolve` 复用 `ShellPaths`）、各资源加载/CRUD、审计与 `load_snapshot`；内嵌 5 组临时目录单测。
- `src/app/actions/extensions.rs`：`refresh_extensions` 后台读取 + 编辑器填充（Memory/Personalization 自动载入）、新建/编辑/保存/启停/删除（二次确认）、插件同意/卸载/恢复、本地市场添加/刷新/删除/安装/更新；保存与删除后刷新快照，MCP/插件变更后通知资源面刷新。
- `src/app/extensions_view.rs`：设置分区内 8 个管理器视图（插件+市场+审计、MCP、Skills、Commands、Subagents、Hooks、Memory、Personalization+Output Styles），以及作用域切换、编辑器动作与刷新按钮。
- `src/app/state.rs`：新增 `extension_snapshot/loading/error/notice/scope/editing_id/editor_key/event/confirm` 与 6 个 `TextareaState` 输入实体；`settings_view.rs` 将 8 个分区路由到扩展管理器，导航点击传 window 并在切换分区时重置编辑器与刷新；`toggle_settings_menu` 打开设置时刷新。

## 4. 交互与确认口径

- 插件启用/社区来源安装：若权限未被当前版本同意，第一次点击返回 `ConsentRequired`，界面显示权限/能力声明与「同意并启用 / 同意并安装」按钮；确认后写入 `plugin-consents.json` + `consent_granted` 审计并写 enabled 配置。停用直接写 `enabledPlugins=false`；工作区 override 在启用时被清除。
- 卸载安装插件：写墓碑 + 清理 `cache`/`data`（受控根内）；内置插件卸载写 `suppressedBuiltins`，列表中保留为「已卸载（可恢复）」，可一键恢复并审计。
- 删除类操作（MCP/技能/命令/子代理/Hook/项目记忆/输出样式、删除市场、卸载插件）统一二次点击确认，状态键 `delete:<Kind>:<id>` / `uninstall:<id>` / `marketplace-remove:<id>` 等。
- 市场条目：已安装且 `installed_version != version` 且本地可安装时显示「更新」，安装/更新成功后给出「已安装」或「已更新（old → new）」提示；不可本地安装的网络/签名/付费源显示后续任务边界。
- Worktree/工作区切换不改变用户级开关；工作区级子代理禁用按钮隐藏（始终启用）；内置保留名 `general-purpose`/`Explore`（大小写不敏感）禁止创建。

## 5. 边界（未在本轮完成）

- **网络市场源**：`source` 为 url/git 的添加、联网刷新、下载与缓存更新返回明确边界错误（W2-04/W2-11）；当前仅支持本地目录或 `marketplace.json` 文件源。
- **签名/撤销/付费门禁**：不校验市场包签名、不消费付费 License `plugins` 字段；`paid` 仅展示标注（W2-04）。
- **插件执行**：不改动插件执行宿主、UI bridge、sampling/app tools；启停/安装只写配置与磁盘，运行时生效仍由后续宿主任务接线（W2-04）。
- **MCP OAuth/trust/共享**：`oauth` 字段可配置并原样保存；交互式 OAuth 登录、工作区 MCP trust 审核与跨设备共享开关归后续（W2-04/W2-07/W2-11）。
- **Hook trust**：可编辑/启停/删除 hooks 配置，但工作区 Hook 信任评审流仍由内核既有流程处理，不在设置 UI 伪造绕过。
- **i18n**：W2-03 新增管理器文案暂为中文原地字符串，未扩充 zh/en 键表（全量文案归 W2-12，沿用 W1-12/W2-02 的目录边界）。
- **真实窗口人工点验**：本轮未在真实 GPUI 窗口逐项点击验证；由编译/clippy、核心单测与状态动作接线覆盖。

## 6. 验证与测试

本地执行：

```bash
cd apps/nibi-desktop-gpui
cargo fmt
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

结果（2026-12-20）：

- `cargo fmt`：已格式化。
- `cargo clippy --locked --all-targets -- -D warnings`：通过（Windows）。
- `cargo test --locked`：281 passed / 0 failed / 3 ignored；fake-kernel 契约 7 passed。W2-03 新增 5 个扩展单测：
  - `plugin_toggle_consent_restore_and_audit`
  - `local_marketplace_add_refresh_install_and_remove`（含版本升级与重新同意）
  - `mcp_crud_validates_and_preserves_config`
  - `skills_commands_subagents_crud_and_config_overrides`
  - `hooks_memory_personalization_and_output_styles_crud`
- 未变更依赖（`Cargo.toml`/`Cargo.lock` 无变化）；本地只跑 GPUI Rust 门禁，其余由 `gpui-desktop.yml` 4 job 验证。
