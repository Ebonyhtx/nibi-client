# GPUI 原生壳分享 / 同步 / 导入 / 引导记录（W2-07）

> 分支：`feat/gpui-desktop`  
> 对应计划：`W2-07`（分享/同步/导入），覆盖 `H13`、`H19`（数据同步/外部导入/插件创建器）、`H23`（project-sync/onboarding）、`H02`（onboarding-record）。  
> 依赖：`W0-01` 设置/状态基础、`W1-01` 顶部动作/会话订阅、`W2-02` 设置分区、`W2-03/W2-04` 扩展管理与插件安全、`nibi-rs` 内核共享上下文导入路径。

## 1. 范围与结论

W2-07 把旧 Electron 4.3.0 的分享 / 同步 / 导入链路落到纯 Rust 原生壳：

1. **会话分享（H13）**：已完成轮次选择、标题与权限模式（private / public_readonly / public_importable）、能力发现、公开投影预检（allow-list 行 kind、闭合 ID、剥离本地路径/私有引用/工具展示载荷与内联图片展示、附件与 artifact 字节读取与 sha256 校验、体积/数量上限）、准备 → 产物上传（带 `1/n` 阶段进度）→ 确认发布，结果面板展示 `localize_share_url` 链接、分享码、过期时间并支持复制链接/打开浏览器/复制分享码。导入支持手工输入分享链接/分享码与深链 `nibi://share/import?code=`（队列最多 8 条、内核就绪后消费），拉取 continuation → staging 下载校验产物（Content-Length/字节数/SHA-256/路径净化）→ `shared-conversation.json`（V1 格式化器 `formatSharedContextV1` 同口径，含 `rows`/camelCase artifact 别名兼容）→ 内核 `session/create`（`importedHistory.source="sharedContext"` + `contextId`/`shareUrl`/`markdownSha256`/`installedArtifacts` provenance）→ 写 `.nibi-share-imports.json` 索引并切到新会话；会话顶部横幅展示待附加共享上下文，首条 `sendText` 携带 `context_refs` 由内核附加为只给模型看的 Meta 消息，或「忽略」置 discarded。
2. **项目云同步（H23）**：`.nibi-project.json` 工作副本清单、工作区扫描（排除缓存/临时/提交目录、不跟符号链接、单文件 50 MiB）、对象去重上传、快进提交与 `baseVersion` 冲突（409 不写清单、不改本地文件）、拉取前把将被覆盖/删除的本地文件备份到 `.nibi-project-backups/<时间>/`、冲突草稿逐文件选边（ours=本地 / theirs=云端）。设置「项目」分区提供登录提示、项目列表/创建/加入、工作区 manifest、项目状态、版本说明、上传/拉取、冲突列表与逐项切换/提交。
3. **六类数据同步（H19）**：Settings「数据同步」分区对 Skills / MCP / Commands / Hooks / Subagents / Plugins 做多选、`createOnly`/`overwrite` 冲突策略、原生保存/打开对话框导出/导入 `.nibi-sync.zip`，展示逐类计数与逐项结果，导入后刷新扩展管理快照。
4. **外部 Agent 导入（H19）**：扫描 16 家 Agent 的 Skills / Commands / Plugins 路径与 12 类 MCP 来源（含 `.agents/mcp.json`），插件/命令管理器标题栏提供「外部导入」；浮层可按类别切换、目标作用域（跟随来源/全局/项目）、导入方式（复制/软链）、全选/逐项勾选，展示不可导入原因与导入结果列表。
5. **插件创建器**：插件/技能管理器提供「创建插件」入口；只信任官方 `plugin-creator@nibi-official` 且启用且无冲突的插件技能，读取 `plugins/referenceCatalog` 与 `skills/referenceCatalog`，新建任务草稿并预填 `[$plugin-creator](path) `（`buildSkillMentionMarkdown` 同口径转义），不自动发送；不可用时给出提示。
6. **Onboarding Record（H02）**：设备级 `<config_dir>/onboarding-record.json` v2（`deviceMid` 复用 `telemetry-state.json`、每身份至多一条 entry、decisions、损坏按缺失），保留旧桌面 `claimAnonymousRecord → shouldOnboard → dismiss/append/sync/updateRecordPreferences` 全链路与 `NIBI_ONBOARDING_DISABLED=true` 口径（自动判定链路运行但不自动弹问卷）；完成引导写 `onboardingOccupation`/`memoryEnabled`/`proactiveSuggestionsEnabled` 并追加记录，关闭写 dismissed，设置「记忆/主动任务推荐」反向回写记录偏好；登录/登出按身份切换认领/回填设置。

## 2. 事实源与接口

| 模块 | 职责 |
|---|---|
| `src/http.rs` | `HttpTransport`/`HttpRequest`/`HttpResponse`/`CurlTransport`（系统 curl、凭据仅 stdin 配置、代理/CA 环境复用） |
| `src/share.rs` | 分享契约、canonical JSON、完整性、`ShareApi`、`build_public_projection`、`publish_projection_with_progress`、V1 格式化器 `format_shared_context_v1`、`.nibi-share` staging/索引、完整 provenance 的 `import_create_params` |
| `src/external_import.rs` | 16 Agent 来源表、frontmatter/manifest/MCP 配置解析、发现与导入（复制/软链/Windows junction、目标配置原子合并、失败回滚、`targetExists`/`sameNameExists` 去重） |
| `src/onboarding_record.rs` | record 文件解析/序列化/原子写、`ensure_device_mid`、append/dismiss/claim/should_onboard/latest/settings patch/update preferences、本机任务证据（tasks-index/agent session db/legacy sessions） |
| `src/project_sync.rs` | manifest、工作区扫描、`ProjectSyncClient`（create/join/list/status/getVersion/upload/pull/resolveConflicts）、`HttpProjectTransport`、登录令牌读取 |
| `src/app/actions/share.rs` | 分享发布预检/投影/上传进度/结果、手工与深链导入、阶段进度通道、`extract_share_code` |
| `src/app/actions/data_sync.rs` | 六类同步导出/导入与扩展快照刷新 |
| `src/app/actions/project_sync.rs` | 项目列表/状态/创建/加入/上传/拉取/冲突选择与 UI 状态同步 |
| `src/app/actions/importing.rs` | 外部导入扫描/勾选/导入、插件创建器预填、引导记录完成/关闭/回写 |
| `src/app/actions/onboarding_identity.rs` | 登录认领匿名记录与换号回填 settings、退出清空当前身份 |
| `src/app/share_view.rs` | 分享/导入浮层（轮次多选、权限循环、进度、结果链接/码操作、手工导入） |
| `src/app/import_view.rs` | 外部导入浮层、数据同步分区、项目同步分区 |
| 内核（另仓内 `kernel/crates`） | `kernel-api` `SharedContextAttach` + `Command::AttachSharedContext`；`runtime` `create_session_with_shared_context`/`shared_context_attach` 写 `v4/shared_context_import` 记录并驱动 pending/reserved → attached；`protocol-nibi` `session/create` 共享上下文路由、`sendText.context_refs` 附加、`state.updated.sharedContextImport`；`session` actor 追加 `UserOrigin::Meta{source:"shared_context"}`；`node-store` hydrate 识别该来源 |

关键契约：

- **分享**：`ShareApi` 端点 `/shares/capabilities`、`/shares/preparations`、产物上传、`/shares/confirm`、`/shares/{code}/preview`、`/shares/{code}/continuation`；canonical `share_url = {origin}/cn/share/{code}`；`localize_share_url` 在 zh/en 间切换 `/cn/share/` 与 `/share/`。失败按业务 code / HTTP 状态映射稳定 `kind` 并显示中文原因。
- **导入会话**：`session/create` 参数带 `workspace.workspacePath` 与 `importedHistory {source:"sharedContext", title:"来自分享：…"/"From Share: …", markdown, provenance}`；`provenance` 含 `shareId/contextId/shareUrl/status:"pending"/projectionSha256/artifactSetSha256/formatterVersion:1/markdownSha256/installedArtifacts[{artifactId,workspaceRelativePath}]`。空白 `sessionId` 时不提交该字段，由内核生成。
- **项目同步**：`HttpProjectTransport` 走 `Authorization: Bearer` 与 `X-Nibi-Object-Sha256`；`ProjectSyncClient::with_server_url` 把 API origin 写入清单 `server_url`；拉取先读 head 状态/版本再逐文件校验 sha 后原子替换，删除/覆盖前备份。
- **引导记录**：`onboarding-record.json` `{version:2, deviceMid, entries:[{userId|null, occupation?, interfaceMode?, memoryEnabled?, proactiveSuggestionsEnabled?, completedAt, uploadState:"pending"}], decisions:[{userId|null,status,reason,decidedAt}]}`；`onboardingOccupation` 非枚举值回填 `other`。

## 3. 交互口径

- 顶栏会话操作区新增「分享」按钮（选择会话后可见）：打开浮层默认选中最近一个已完成轮次，预检前不会上传；发布需要登录（缺令牌给出「需要登录 NIBI 账号后才能发布分享」）。
- 深链导入由 `handle_launch_request` 入队 `pending_share_imports`（去重、上限 8），在 `handle_sessions_loaded` 与空闲结束时继续消费下一条；失败时打开分享面板显示错误并写 `status_notice`。
- 外部导入：不可导入项（目标已存在/同名项已存在）显示原因并禁用；导入完成后保留结果列表、清空选择、重新扫描刷新可用性，并触发扩展管理刷新。
- 数据同步：默认全选六类；未勾选任何类时按全部处理；导出文件名默认 `nibi-sync-<YYYY-MM-DD>.nibi-sync.zip`。
- 项目同步：未登录时仅显示登录提示与「打开账号面板/刷新」；上传/拉取/解决冲突期间显示阶段文本并禁用操作；409 冲突显示草稿版本与逐文件选择（默认保留本地，可切换保留云端）。
- 引导：设置「打开引导」与 `openOnboarding` 快捷键进入两步向导（工作区选择 → 初始偏好：职业/角色、记忆、主动建议、通知/保持唤醒/关闭到托盘），预填记录最近作答；「开始使用」写 settings 与 record，右上角关闭写 dismissed；不自动弹出（对齐旧桌面 `NIBI_ONBOARDING_DISABLED=true`）。

## 4. 边界与风险

- **旧桌面真网络/真窗口未手工点验**：本轮无真实 GPUI 窗口逐项点击证据；分享发布/导入与项目同步只通过引擎/动作单测与编译/clippy 覆盖，生产 `CurlTransport` 需真实 `curl` 与在线服务。
- **产物发现范围**：公开投影覆盖会话 `artifact` 行与用户附件（`conversation_attachment_read`）；旧 `conversationShareArtifactDiscovery` 的额外预览卡候选发现（非 artifact 行的预览结果文件）未移植，此类文件不会自动加入分享清单。
- **六类数据同步形态**：设置分区实现的是单文件 `.nibi-sync.zip` 导出/导入（沿用暂停前 `data_sync.rs` 切片）；旧 Electron 基于 Source Server / 远程设备的配对式实时数据同步与迁移弹窗不在本轮（依赖远程工作区 W3-01）。
- **Project Sync**：依赖 API 端点与登录凭据；`server_url` 写入清单；不提供项目成员管理 UI（仅展示成员数）。冲突草稿需通过上传/解决流程获取 `draftRevision`，只读 head 冲突仅展示摘要。
- **Onboarding Record**：不实现上传服务器（`uploadState:"pending"` 保留）；interfaceMode 字段保留写入能力但当前引导不采集（GPUI 暂无办公/编程界面模式开关）；自动问卷按旧产品口径禁用。
- **i18n**：新增浮层/分区文案为 zh/en 条件本地化与新增 zh/en 键（`onboarding.occupation_label/memory_label/proactive_label`、`settings.proactiveSuggestions*`）；未把全部新增文案收进静态目录（W2-12 统一收口）。
- **分享发布前旧附件读取**：附件通过内核分块读取（上限 64 MiB 硬保护），空附件/读取不完整会阻断投影；artifact 必须位于当前工作区 canonical 路径内，越界/协议 URL 拒绝。
- **共享上下文内核路径**：Rust 导入会话的 `v4/shared_context_import` 记录、`attached` 状态翻转与 Meta 消息由内核改动保证；旧 Node 写的记录可由 node-store hydrate 识别；E2E 真机首条消息附加仍需真实模型会话验收。

## 5. 测试与验证

本地执行（2026-12-20）：

```bash
cd apps/nibi-desktop-gpui
cargo fmt
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

结果：

- `cargo fmt`：已格式化。
- `cargo clippy --locked --all-targets -- -D warnings`：通过（Windows）。
- `cargo test --locked`：379 passed / 0 failed / 3 ignored；fake-kernel 契约 7 passed。W2-07 新增测试：
  - 暂停前基础切片：http 3、share 10（含新增 V1 格式化器精确输出/转义/未知 kind/缺失产物契约测试）、data_sync 3；
  - `external_import` 4（发现、技能/命令导入与跳过、插件+MCP 配置合并、损坏配置回滚）；
  - `onboarding_record` 5（deviceMid 保留字段、记录 CRUD/认领/决策、shouldOnboard 证据与未知保守、设置回填与偏好、debug schema）；
  - `project_sync` 4（创建/加入/列表/状态、上传快照/冲突 409/合并、拉取备份与删除、冲突选边合并与对象校验）；
  - `app::actions::share` 1（分享码/链接/深链解析）；
  - `app::actions::importing` 2（插件创建器官方来源/冲突/作用域校验与 mention 转义规范化）。
- 内核定向测试：`nibi-kernel-runtime --lib shared_context` 4 passed；`nibi-kernel-protocol-nibi --lib legacy_session` 20 passed、`commands::` 42 passed；`nibi-kernel-node-store --lib hydrate` 5 passed。
- 未变更依赖（`Cargo.toml`/`Cargo.lock` 无变化）。
