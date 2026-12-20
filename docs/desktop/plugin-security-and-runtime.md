# GPUI 原生壳插件安全、扩展宿主与 UI bridge（W2-04）

> 分支：`feat/gpui-desktop`  
> 对应计划：`W2-04`（插件沙箱与付费门禁），依赖 `W2-03` 的扩展管理 CRUD / 本地市场基础。  
> 验收映射：`AC-P1-04` 的 Host/协议面在本轮落地；真实 WebView 页面沙箱渲染由 W2-08 接管，网络市场源与联网撤销刷新仍归后续阶段。

## 1. 范围与结论

W2-04 在 `apps/nibi-desktop-gpui` 把插件安全门禁、工作区 MCP 信任、插件扩展宿主与 `mcp/ui*` 协议桥接落到纯 Rust Host，与 Node 既有实现及 Rust 内核门禁共用同一批磁盘契约与判定口径：

- **签名与撤销**：移植 Ed25519 内容签名验证（detached `.sig`、裸 128 hex 或 `<kid>:<hex>`、未知 `kid`/坏格式 fail-closed），并在发现、启用、安装/更新三个入口校验已签名的 `plugin-revocations.json`（`block` 优先于 `warn`，支持精确版本/比较区间/包 `sha256`）。
- **包内容 hash 与同意绑定**：安装/更新时按 Node `computePluginPackageHash` 口径计算 `sha256:` 包 hash 并写入 `installed_plugins.json`；`plugin-consents.json` 记录 `packageHash`，同版本内容变化时同意失效并要求重新确认（旧记录无 `packageHash` 仍兼容视为覆盖）。
- **付费 License `plugins` 门禁**：从 v2 `credentials.json` 读取 `nibi:license:token`、`nibi:device:id`、`nibi:license:state`、`oauth:nibi:user_info`，按 Node 同序判定（`lastRefusal` → 无 token → 验签失败 → 设备不匹配 → 账号不一致 → 过期 → `plugins` 不覆盖）；发现、启用、安装/更新全部拦截，任何凭据读取/解密失败按空事实 fail-closed；会员登录/刷新仍由 `nibi-rs login` 写回凭据，每次扩展快照/操作重新读取评估。
- **工作区 MCP 信任**：计算声明摘要 v1、严格读写 `<storage_root>/security/workspace-mcp-trust-v1.json`（损坏整份作废且拒绝覆盖），设置页可逐条信任/撤销并展示脱敏后的归一化声明、摘要与失效原因；与 Node Host 唯一写入、Rust 内核只读执行同源。
- **插件扩展宿主（`src/plugin_runtime.rs`）**：Node 子进程按信任分 T1（内置/官方共享）、T2（社区共享）、T3（本地每插件独立）三层；逐行 JSON 协议；支持 `--permission` 时限制子进程只读插件根/可写数据目录并设 `--max-old-space-size=256`；能力调用全部在 Rust 父进程裁决并审计；敏感能力（`nibi.sessions.read` / `nibi.workspace.files.read`）按版本逐项授权到 `plugin-grants.json`，支持撤销、同版本/升级重新确认与 `grants_updated`/`grants_revoked`/`capability_invoked`/`capability_denied` 审计。
- **插件 UI bridge（`src/plugin_ui_bridge.rs`）**：封装内核 `mcp/uiOpenInstance` / `uiValidateInstance` / `uiCloseInstance` / `readResource` / `uiReadResource` / `uiListResources` / `uiListResourceTemplates` / `uiSubscribeResource` / `uiUnsubscribeResource` / `uiCallTool` / `uiCancelCall` / `uiRegisterAppTools` / `uiUnregisterAppTools` / `uiClaimAppToolCall` / `uiResolveAppToolCall` / `uiSampling` / `uiCancelSampling`；解析并投影插件清单 `ui.surfaces[]`（`ui://`、已声明 MCP server、`session` 可用性、合法 slot、图标/多语言标题），实例 `token` 仅留内存并脱敏 Debug。
- **UI 与生命周期**：插件/MCP 设置分区展示撤销/付费/许可证错误、包 hash 摘要、runtime 入口与运行状态、敏感能力授权状态、撤销能力授权（二次确认）、重启运行时与 UI 面板入口；MCP 分区展示工作区声明 trust 状态/脱敏声明/信任与二次确认撤销；内核启动后异步加载插件列表并对账扩展宿主，安装/启停/授权变更刷新快照后自动重启/收敛宿主（市场安装后即运行），旧宿主交给后台线程关闭。

## 2. 磁盘契约（事实源）

| 数据 | 路径/键 |
|---|---|
| 签名撤销名单 | `<cli>/plugins/plugin-revocations.json` + `plugin-revocations.json.sig`（可被公开公钥表验签；缺失/验签失败/解析失败视为无撤销，不阻断离线可用） |
| 安装记录 | `<cli>/plugins/installed_plugins.json` 的 `packageHash`（`sha256:` + 64 hex）、`paid`、`version`、`installPath` |
| 权限同意 | `<cli>/plugins/plugin-consents.json` 的 `permissions`、`version`、`packageHash` |
| 能力授权 | `<cli>/plugins/plugin-grants.json`（`{version:1, plugins:{<id>:{capabilityGrants:[{id,scope}], consentedAt, consentedVersion, epoch}}}`）；Unix 0600 原子写；坏 JSON 按无授权处理 |
| 插件审计 | `<cli>/plugins/plugin-audit.ndjson`（新增事件白名单：`plugin_revoked`、`plugin_revocation_warning`、`plugin_membership_denied`，连同既有 `capability_*`、`grants_*`、`consent_*`）；30 天保留由现有读取层约束 |
| 付费门禁凭据 | v2 `credentials.json` 的 `nibi:license:token`、`nibi:device:id`、`nibi:license:state`（`lastRefusal`）、`oauth:nibi:user_info`（`id`）；只经 `credentials::load_credential_at` 读取，任何失败视为空事实 |
| 工作区 MCP 信任 | `<storage_root>/security/workspace-mcp-trust-v1.json`，strict schema `{schemaVersion:1, records:[{workspaceIdentity, serverName, declarationDigest, grantedAt}]}`；重复三元组/多余键/坏日期/坏摘要整份损坏 |
| 插件数据/设置 | `<cli>/plugins/data/<sanitized-plugin-id>/settings.json`（目录 0700；`nibi.settings.own` 顶层浅合并原子写） |
| 插件清单 UI 面板 | 插件根 `plugin.json` 等既有清单路径内的 `ui.surfaces[]`（扩展字段 `extensions["com.nibistudio.nibi"]` 优先） |

## 3. 门禁顺序与判定口径

- **内容签名**：`verify_content_signature(payload, signature)` 支持裸 128 hex（默认 `k1`）与 `<kid>:<hex>`，按公钥表查 kid；未知 kid、签名长度/字符集非法一律拒绝。撤销快照同时要求正文与 `.sig` 配对且验签通过，再用严格解析器解析整份文档（任一坏条目整份作废）。
- **撤销评估**：匹配 `pluginId` + 版本表达式（精确/`=`/`<`/`<=`/`>`/`>=`，semver coerce 口径，含 prerelease）+ 可选包 `sha256`；同一插件多条命中时 `block` 优先返回，否则返回 `warn`。
- **发现层**：`PluginRecord.enabled = configured_enabled && !suppressed && !revoked_block && license_allowed && capability_consent_granted`；`revoked_action`/`revoked_reason`/`license_error`/`package_hash`/`paid`/`runtime_entry`/`sensitive_capabilities`/`capability_consent_granted` 都投影给 UI。`block` 与会员拒绝在 UI 上显示并禁用启用按钮。
- **启用**：先复核 `block` 撤销（列表内与重新读取签名快照）、付费插件重新读取凭据评估并写 `plugin_membership_denied` 审计；再检查社区/本地插件当前版本的权限同意与敏感能力授权，任一缺失返回 `PluginMutation::ConsentRequired { permissions, capabilities }`（`capabilities` 为需授权的敏感能力），用户确认后分别写 `plugin-consents.json`（含包 hash）与 `plugin-grants.json`。
- **安装/更新（本地市场源）**：先做付费门禁（市场条目标记 `paid` 或清单 `paid:true`），复制到 staging 后计算包 hash，再按 `pluginId + version + sha256` 评估撤销快照（`block` 清理 staging 并写 `plugin_revoked`，`warn` 写 `plugin_revocation_warning` 继续）；社区插件权限同意与敏感能力授权任一缺失且未确认时清理 staging 返回 `ConsentRequired`；确认后同意记录写 `packageHash`，安装记录写 `packageHash`；随后替换缓存、写入 `installed_plugins.json` 与启用配置并审计。
- **付费 License 判定顺序**：`lastRefusal`（refusal 文案）→ token 为空（`no_license`）→ 验签失败（`bad_license`）→ 设备缺失/不等（`device_mismatch`）→ 账号身份不匹配 → `exp*1000 <= now` 过期 → `plugins` 既不含 `*` 也不含插件名（`not_covered`）；`plugins` 元素必须是字符串数组。
- **工作区 MCP 声明摘要**：归一化执行字段（`alwaysLoad`/`oauth`/`protocolVersion`/`timeoutMs`/`type` + stdio `command/args/env/cwd` 或 http/sse `url/headers`；别名 `environment→env`、`remote→http`、`http_headers→headers`；忽略 `enabled/enable/timeout/startup_timeout_sec`；`timeoutMs` 向上取整；stdio 不允许 oauth；OAuth 字段按 Node 子集归一化），摘要为 `sha256(JSON.stringify(sorted({version:1, workspaceIdentity, serverName, config})))`。不可归一化的声明按未信任/不可审核展示；受理决定前重新读取磁盘声明核对精确摘要，存储损坏返回 `workspace_mcp_trust_store_corrupt` 且保留原文件字节。

## 4. 扩展宿主能力面与隔离

- **进程分层**：T1 = `builtin`/`official` 共享进程，T2 = `community` 共享进程，T3 = `local`/`inline` 每插件独立进程；子进程异常退出会拒绝所有待激活等待者。激活超时 15s，失败/超时记录在运行时状态与日志环（最多 100 条、每条截断 500 字符），不阻断其它插件或 App。
- **子进程启动**：优先 `NIBI_NODE_BINARY`，否则 `node`；探测 `process.allowedNodeEnvironmentFlags.has("--permission")`，支持时追加 `--permission`、每个插件根只读、每个数据目录读写；Windows `canonicalize` 的 `\\?\` 前缀在传给 Node 前还原为普通绝对路径（否则权限白名单与 `pathToFileURL` 会 `ERR_ACCESS_DENIED`）。T3 的 cwd 为插件根，其余为工作区；环境继承当前进程。
- **能力裁决（父进程）**：
  - 先核对当前插件规格的 `granted` 集合；未授权直接拒绝并写 `capability_denied`。
  - `nibi.sessions.read`：宿主回调缺省返回 `capability_unavailable`；GPUI 注入回调时经内核 `session/list` 只投影 `id/parentId/title/createdAt/updatedAt`（不含提示词、文件路径、游标），`limit` 夹取 1..=100、缺省 50。
  - `nibi.workspace.files.read`：拒绝空路径、绝对路径、盘符/UNC、`..` 弹出工作区之外与 NUL；规范化后 realpath 必须仍在工作区根内（防符号链接逃逸）；拒绝 `.ssh`/`.aws`/`.nibi`、`.env`/`.env.*`、`*.pem`/`*.key`、`.git/config`（请求路径与 realpath 相对路径双重检查）；必须是文件；默认/上限 1 MiB，返回 `{content,size,truncated}`（UTF-8 替换非法序列）。
  - `nibi.ui.view`：无 `openView` 宿主回调时返回 `capability_unavailable`（WebView 面板渲染归 W2-08）；校验非空 `surfaceId`。
  - `nibi.settings.own`：读/浅合并写插件数据目录 `settings.json`；坏文件按空对象读取；写失败按 Node 捕获路径记 `capability_denied`。
  - `nibi.notifications.show`：每 1 分钟最多 1 条、24 小时最多 20 条限流（`rate_limited` 不记 denied 审计）；标题去空白后必须非空；无宿主回调时按 Node logger fallback 视为成功。
  - 其它未知能力返回 `capability_unavailable`。
- **授权存储**：`write_plugin_grants` 仅接受已知能力 id 与 `workspace/project/host` scope，去重、`epoch` 递增、写 `grants_updated`；`revoke_plugin_grants` 清空授权、保留 `consentedVersion`、`epoch+1`、写 `grants_revoked`；`plugin_grants_cover` 要求版本相同且逐项 id+scope 覆盖；官方/内置插件自动获得清单声明能力，社区/本地插件仅将非敏感能力直接授予，敏感能力必须显式授权。
- **关闭**：`shutdown` 发逐行 `{"type":"shutdown"}`，3 秒内未退出则 kill 并 wait；`Drop` 兜底。应用替换/清空宿主时把旧宿主移到后台线程 drop，避免阻塞 UI 线程。

## 5. UI bridge 与 surfaces 投影

- **实例凭证**：`PluginUiInstance` 解析 `runtimeId/generation/appIdentity(64 位小写 hex)/token`；`token` 不参与日志/展示，`Debug` 输出 `<redacted>`；请求参数严格对齐内核 `mcp_rpc.rs` 的字段名与可选字段省略规则（如 `onlyIfIdle` 仅在 true 时携带、`accountContext` 仅非空携带、list 的 `cursor` 仅存在携带）。
- **参数前置校验**：`scopeId`/`resourceUri`/`uri`/`cursor`/`callId`/`toolName`/`operationId` 非空与长度上限；`ownerWebContentsId > 0`；`arguments` 必须是对象；`resolve_app_tool_call` 的 `result` 与 `error` 必须恰有一个（error 1..=4096 字符）；sampling request 必须是对象。
- **`ui.surfaces[]` 解析**：与 Node `parsePluginUiSurfaces` 对齐——id 需匹配 `[A-Za-z0-9][A-Za-z0-9_.-]*`（≤128 字符）；title 为非空字符串或非空 locale→字符串 map（去空白、截断 200 字符）；`server` 必须出现在该插件已解析的 `mcpServers` 键中，投影为 `plugin:<pluginName>:<declaredServer>`；`resourceUri` 必须以 `ui://` 开头且 ≤2048 字符；`availability` 必须为 `session`；`slot` 仅接受 `composer.status`/`nav.primary`；`icon` 截断 2048 字符；重复 id 丢弃后者。只有已启用插件会进入快照 `ui_surfaces`。
- **设置页展示**：插件分区列出已启用插件 UI 面板入口（标题、插件 id、surface id、namespaced server、可选 slot），并明确说明页面沙箱渲染由 W2-08 接管。

## 6. 原生壳接线

- 新增 `src/plugin_security.rs`、`src/mcp_trust.rs`、`src/plugin_runtime.rs`、`src/plugin_ui_bridge.rs`；`src/credentials.rs` 暴露 `load_credential_at` 供付费门禁按指定凭据路径读取；`src/extensions.rs` 接入安全字段/门禁、能力授权、MCP trust 审核、`ui_surfaces` 快照与 `load_plugin_list`；`src/kernel.rs` 新增 `plugin_sessions_metadata`。
- `src/app/actions/extensions.rs`：刷新/启用/安装/删除后按快照对账插件运行时（fingerprint 覆盖工作区、启用插件的 id/版本/信任/包 hash/能力/runtime 入口）；新增 `restart_plugin_runtime_action`、`revoke_plugin_grants_action`、`decide_workspace_mcp_trust_action`。
- `src/app/actions/kernel.rs`：内核启动后异步加载插件列表并对账运行时，不阻塞首屏；工作区切换/内核重启时旧宿主由后台线程关闭。
- `src/app/extensions_view.rs`：插件行新增撤销/警告、付费 License、包 hash、扩展入口与运行状态、敏感能力授权状态与撤销能力授权按钮（二次确认）、禁用被阻止的启用按钮；市场说明更新；UI 面板入口列表；MCP 行新增 trust 状态/脱敏归一化声明/信任与撤销（撤销二次确认）/损坏与不可审核提示。

## 7. 未覆盖边界与风险

- **WebView UI 沙箱/扩展面板渲染（W2-08）**：GPUI 原生壳尚无 WebView 宿主，本轮只落 Host 侧 `mcp/ui*` 协议封装、实例凭证生命周期与 `ui.surfaces[]` 元数据；`nibi.ui.view` 能力在无宿主回调时返回 `capability_unavailable`，真实页面沙箱/渲染需 W2-08 接入。`AC-P1-04` 的「扩展面板/UI 沙箱」页面渲染部分因此仍归 W2-08 完成验收。
- **网络市场源与联网刷新**：URL/git 市场源抓取、官方清单 `.sig` 联网校验、撤销名单后台定时/联网刷新（含 revision 防回滚与 TTL）尚未接入（归后续 W2-11/安全刷新任务）；当前只验证本地已落盘的签名撤销快照并提供内容签名验证原语。
- **通知展示**：`nibi.notifications.show` 已做授权、参数与限流并通过能力审计，但 GPUI 尚未把插件通知弹成系统通知（无回调时按 Node logger fallback 成功）；系统通知接线随扩展面板/宿主任务补齐。
- **Node 运行时来源**：宿主默认使用 PATH 上的 `node` 或 `NIBI_NODE_BINARY`；GPUI 尚未捆绑 Node sidecar（W2-05/W3-08）。无 Node 时运行时状态显示启动失败及诊断日志，不阻断 App 与声明式扩展。
- **原生模块/ABI 门禁**：Host 侧能力与授权门禁已按 Node 口径实现，但 Node 发现层的原生模块 ABI 检查/`codeBlockedReason` 未在 GPUI 发现层重写；运行含原生模块的插件前仍需该门禁补齐（与 W2-11/插件发现深化一起）。
- **真实窗口人工点验**：本轮未在真实 GPUI 窗口逐项点击验证新增按钮/状态展示；由编译、clippy、核心单测（含真实 Node 子进程端到端能力用例）与状态动作接线覆盖。

## 8. 验证与测试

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
- `cargo test --locked`：304 passed / 0 failed / 3 ignored；fake-kernel 契约 7 passed。W2-04 新增 23 个核心单测：
  - `plugin_security`（6）：内容签名 hex/kid 与篡改拒绝；撤销严格解析/评估；签名快照验签；包 hash 确定性/跳过噪声；付费 License 顺序与文案；无凭据 fail-closed。
  - `mcp_trust`（4）：声明摘要 golden 与别名归一化；http/oauth 归一化；严格存储解析；写入/审核/撤销/损坏 fail-closed。
  - `plugin_runtime`（4）：授权存储往返/覆盖/撤销/审计；T1/T2/T3 与敏感能力门禁；工作区文件/设置/通知限流/能力审计；真实 Node 子进程端到端（若本机有 `node`）。
  - `plugin_ui_bridge`（3）：surfaces 解析校验/扩展字段；启用过滤与清单读取；17 个 `mcp/ui*` 方法参数形状/结果解析/token 脱敏与本地校验。
  - `extensions` 增 5 项：包 hash 同意绑定与同版本内容变化；敏感能力授权/撤销与启用门禁接线；付费市场安装 fail-closed；工作区 MCP trust 决定/撤销/声明变化/损坏保护；runtime entry 不越出插件根。
  - `kernel` 增 1 项：`nibi.sessions.read` 仅暴露承诺的会话元数据字段。
- 未变更依赖（`Cargo.toml`/`Cargo.lock` 无变化）；本地只跑 GPUI Rust 门禁，其余由 `gpui-desktop.yml` 4 job 验证。
