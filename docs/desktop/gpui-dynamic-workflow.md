# GPUI 原生壳动态工作流（W2-05）

> 分支：`feat/gpui-desktop`  
> 对应计划：`W2-05`（动态工作流完整），依赖 `W1-01` 的 V4 协议与最小客户端基础。  
> 验收映射：`AC-P1-05` 的 Host/协议面与可观察呈现在本轮落地；Rust 内核/Node sidecar 尚未产出的作者卡 `display`/设置调整应答与旧 `zcode.dev/workflow/*` 调试协议仍按下文边界记录。

## 1. 范围与结论

GPUI 原生壳在原有工作流中心（已保存工作流列表/详情/启动表单/编辑元数据/删除/移动/修订、运行历史、事件日志、产物清单与预设数据/内容读取、脚本步骤与节点正文、运行恢复、保存为已保存工作流）之上，把 W2-05 的运行时与呈现缺口补齐为纯 Rust Host 实现：

- **Node DWF sidecar 启动配置**（`src/dwf_sidecar.rs`）：在拉起 `nibi-rs app-server` 前解析 Node 与 `nibi.cjs`，注入内核识别的 `NIBI_DWF_ENGINE_CMD`（JSON `{command,args,env}`）与 `NIBI_BUNDLED_SKILLS_DIR`；sidecar 进程的读取/写入/退出回收与重启仍由内核 `kernel/crates/cli/src/dwf_engine_client.rs` 统一监督，原生壳不另起第二份 sidecar。
- **会话内 transcript/通知呈现**（`src/workflow_transcript.rs` + `src/model.rs` 接入）：识别 V4 行载荷并渲染工作流后台通知（terminal/escalation/hole/stall/blocked）、中枢直接启动与设置调整轮、作者/观察工具卡（`CreateWorkflow`/`AmendWorkflow`/`SaveWorkflow`/`FillWorkflowHole`/`ResolveWorkflowQuestion`/`EvalWorkflowSnippet`/`ResumeWorkflowRun`/`ListSavedWorkflows`/`GetWorkflowRun`/`ListWorkflowRuns`），不再把模型面 `<task-notification>` 文本或 controlOnly 启动轮当作用户气泡显示。
- **权限确认窗结构化说明**：作者工具权限请求在通用允许/拒绝面板里展示名称、来源（已保存工作流/脚本文件/内联脚本）、实参、并发上限、子代理模型、修订设置变化、留白目标与脚本预览。
- **实时 `workflowRuns` 增量协议**：`ConversationState` 除整键 `state.updated` 外，按 `packages/shared/src/nibi-protocol-v4/workflow-runs-delta.ts` 实现 `workflowRun.updated` / `workflowRun.removed` 消费（revision 取 max、未知 run 仅完整 header 出生、header → 删除 → upsert 顺序、客户端不自行裁剪上界）。
- **实时调试器**：工作流面板每个运行卡片在存在活投影时提供「调试」开关，展示状态/停止原因/用量/并发与子代理模型、修订/替代谱系、阶段（声明与已进入轮次）、待答问题、留白状态、子代理与步骤（阶段/结果/缓存/最近工具/指令摘要）、报告/产物计数与截断提示；运行卡片元信息同时标出待答问题与待补全留白数量。
- **`/workflow` 真实执行链路**：`workspace/readPresentation` 返回的 `workflow` 命令进入原生壳斜杠目录；发送时保持透传不经本地拦截，由内核 `ext/src/commands/builtin.rs` 展开为 `dynamic-workflows` 技能前言 + `CreateWorkflow` 提示，并由内核政策/技能门决定工具面可用性。

## 2. 运行时架构与 sidecar 监督

- **谁执行脚本**：TS 编译器、静态分析/因果图、VM 沙箱与 journal 仍在 Node sidecar（路线 C）；Rust 内核拥有协议、会话、模型/工具执行、actor 回合与查询面。sidecar 通过 LF-JSON stdio 与内核 `SidecarEngine` 通信。
- **注入点**：`KernelClient::spawn_with_binary_and_router` 在 `paths::apply_child_env` / `network::apply_child_network_env` 旁调用 `dwf_sidecar::apply_child_env`，仅对本次内核子进程生效，不修改进程全局环境。
- **解析优先序**：
  1. 已显式设置非空 `NIBI_DWF_ENGINE_CMD`：原样保留，不覆盖（仍尝试补 `NIBI_BUNDLED_SKILLS_DIR`）。
  2. `nibi.cjs` 候选：`NIBI_DWF_ENGINE_BUNDLE` → 随包 `<exe>/resources/nibi/nibi.cjs`、`<exe>/resources/cli/nibi.cjs`（macOS 另查 `../Resources/nibi/nibi.cjs`）→ 源码树祖先 `apps/nibi-cli/packages/cli/dist/nibi.cjs`。
  3. Node 可执行文件候选：`NIBI_NODE_BINARY` → 随包 `resources/nibi/node-runtime/node[.exe]`、`resources/node/node[.exe]`、`resources/node[.exe]`（macOS 另查 `../Resources/nibi/node-runtime/node`）→ `PATH` 上的 `node`/`node.exe`。
  4. 技能目录候选：`nibi.cjs` 同级的 `packages/bundled-skills/skills`（对应旧桌面包 `resources/nibi/packages/bundled-skills/skills`）→ 随包 `resources/nibi/packages/bundled-skills/skills`（macOS 另有 `../Resources/...`）→ 源码树 `apps/nibi-cli/packages/bundled-skills/skills`。
  5. 找不到完整组合（Node 或 bundle 缺失）时不注入 `NIBI_DWF_ENGINE_CMD`并记录警告：内核侧 DWF 命令返回 `fault.command.capabilityUnsupported`，作者工具不进入工具表，App 其余功能不受阻。
- **监督边界**：内核 `dwf_engine_client.rs` 惰性拉起 sidecar、独占读线程/stdin 锁、在 `Process::drop` 回收子进程，并在 reader 退出后清空进程槽供下一次调用重启；当前没有额外健康看门狗/退避重试。原生壳只负责解析命令、日志与把整套环境交给内核，不参与单次 RPC 往返。
- **打包边界**：开发态直接使用源码树已构建的 `apps/nibi-cli/packages/cli/dist/nibi.cjs` 与 PATH 上 Node；正式包需由 W2-11 把 `nibi.cjs` 与必要的 Node 运行时放入上述随包路径（或由 W3-08 的 Rust DWF 运行时替代），否则按上面的降级语义运行。

## 3. 会话内呈现规则

### 3.1 工作流后台通知（`origin=backgroundResult` + `originMeta.backgroundSource=workflow`）

渲染只读取结构化载荷，不解析模型面 XML；载荷缺失（批量通知轮/旧转录）退成 `> **工作流通知** · <title>` 裸标题行，不再以「### 你」用户气泡显示原始通知文本。

| `workflowNotification.kind` / 键 | 渲染内容 |
|---|---|
| `terminal` | 标题 `工作流已完成/出错/已停止 · 停止原因`；`summary`；`durationMs`（毫秒→秒/分/小时中文）；`error`；`result`（`resultForm=json` 时尝试 pretty-print，`resultTruncated` 显式标明截断）；`reports` 计数与预览；`artifacts` 列表（`title`/`kind`/`version`/交付物标记/`description`，`artifactsTruncated` 提示见运行详情） |
| `escalation` | `子代理提出了问题` + actor、question、context 与 qid |
| `hole` | `工作流留白 · run · name` + 类型、prompt、before→after 位置、`draftPath:line`、站点 `siteId@ordinal` |
| `stall` | `工作流等待模型` + 已等待时长、reason、最大并发数 cap |
| `workflowBlocked` | `工作流等待主代理` + 非零问题/留白计数与等待时长 |

所有长文本与列表有界截断（结果 1200 字符、错误 800、报告预览 200/条、产物描述 240、问题/背景 1200/800 等）。

### 3.2 中枢直接启动与设置调整（`origin=workflowLaunch`）

- 启动轮：`### 工作流启动 · <name>`，显示 `description`、范围（项目/全局）、脚本路径、实参 JSON（有界）、脚本原文围栏预览（最多 1000 字符）以及可选 `display` 摘要。
- 设置调整轮（`workflowLaunch.amend` 在场）：`### 工作流设置调整 · <name>`，显示前驱运行、`subagentModel` 的 from→to（缺省显示「默认」）、`maxConcurrency` 的 from→to 与 `ceiling` 默认并发；无前三项则显示「就地调整运行设置」。不渲染用户气泡。

### 3.3 作者与观察工具卡

`toolCall` 行命中工作流工具时，卡片保留通用状态词（准备中/等待确认/运行中/成功/失败/已取消）与错误行，并补充：

- `CreateWorkflow`：名称、来源（已保存工作流及 scope/args/path、脚本文件或内联脚本字符数）、实参、并发上限、子代理模型、脚本预览；
- `AmendWorkflow`：运行、名称、脚本（内联/文件/沿用前驱）、三态并发上限与子代理模型（`null` 显示「回到默认」）；
- `SaveWorkflow`：名称、范围、说明、适用场景、实参声明（`name:type*` 表示必填）、来源运行、内联脚本字符数、覆盖/遮蔽标记；
- `FillWorkflowHole`：运行、留白 id、补全代码文件/内联预览；`ResolveWorkflowQuestion`：问题 id 与回答；
- `EvalWorkflowSnippet`：代码文件或内联代码字符数/预览、超时；`ResumeWorkflowRun`：运行；
- `GetWorkflowRun`：运行与日志尾部设置；`ListWorkflowRuns`：上限与状态过滤；
- `display.kind == "create_workflow"`：诊断计数与前 8 条 `line:column [code] message`（错误计数来自 `errorCount`）、因果图摘要（步/参与者/交接数量、阶段名按箭头串联、截断标记）、留白名称/类型列表、`fill` 补全目标；
- 工具输出文本以 500 字符有界预览展示。

### 3.4 权限确认窗

`format_workflow_permission_detail` 对上述工作流工具把 `payload.detail`（工具原始/入参对象）渲染为与工具卡同源的结构化多行说明，并追加最多 600 字符脚本预览（超长注明截断）；非工作流工具返回 `None` 回落到通用 800 字符 JSON 预览。允许一次/始终允许（`SaveWorkflow` 按内核选项不含始终允许）/拒绝/完全访问与 `freeText` 拒绝反馈继续复用通用交互面板。

## 4. 实时投影与 `workflowRun.*` 增量

- 快照 `workflowRuns` 与 `state.updated.patch.workflowRuns` 继续整键更新（Rust 内核当前按整键发送，未切增量）。
- `ConversationState::apply_deltas` 同时消费协议已定义的 `workflowRun.updated` / `workflowRun.removed`：
  - 容器 `revision` 取 `max(previous, delta.revision)`；
  - `workflowRun.updated`：按 `runId` 查 run；未知 run 仅在 `run` 具备 `runId/status/usage/lastEventSequence` 完整 header 时出生（actors/nodes 缺省为空表），残缺 header 仅更新 revision；已有 run 依次应用 `run` 键替换 → `cleared` 删键 → `removedActors/removedNodes` 按 `(siteId, ordinal)` 删除 → `actors/nodes` upsert（已有键原地替换、新键追加表尾）；客户端不施加任何数量上界；
  - `workflowRun.removed`：按 `runId` 摘除，未知 runId 只让 revision 跟上。

## 5. 调试器面板

工作流运行卡片（`workflow_run_live` 存在时）新增「调试 / 收起调试」按钮，开关状态记录在 `workflow_debug_run_id`（切换会话/重置详情/内核重启/切换范围时清空）。展开后由 `workflows::parse_live_workflow_debugger` 解析实时 `workflowRuns` 快照并展示：

- 状态 + 停止原因、`usage.spentTokens`/`nodesUsed`、并发上限/默认并发、子代理模型、可恢复标记；`resumedFrom`/`supersededBy`/`error`/`resultPreview`；
- 阶段：`phaseNames` 声明表逐项显示轮次（未进入/当前）并补齐 `phases` 中额外阶段；
- 待答问题：`pendingQuestions` 的 actor/question/context/qid；
- 留白：`holes` 的名称/类型/状态（等待补全/已补全）/站点与 prompt 摘要；
- 子代理：`actors` 的名称或 `site@ordinal`/状态/阶段/模型；
- 步骤：`nodes` 的阶段状态（排队/派发/执行中/等待/修复中/已催促/已结算）、结果、缓存标记、阶段名、最近工具、指令摘要（最多 24 条 + 其余计数）；
- 报告/产物计数与 `truncated` 提示。

运行卡片元信息同时把待答问题数与待补全留白数放在状态行下方，便于不展开调试器即可发现阻塞。

## 6. `/workflow` 与既有工作流中心

- 设置页动态工作流模式（始终开启 / 按需 / 关闭）继续通过 `workspace/updateDynamicWorkflowPolicy` 同步内核并刷新 `workspace/readPresentation` 斜杠目录；关闭时内核不再投放 `workflow` 命令，开启时命令列表包含 `workflow` 及 `/workflow [what the workflow should accomplish]` 提示。
- GPUI 的 `parse_visible_slash_command` 不拦截 `/workflow`（测试钉住返回 `None`），文本按普通 `sendText` 交内核；内核在会话斜杠管线展开 `/workflow`（`dynamic-workflows` 技能前言 + `CreateWorkflow` 指令），并在 `onDemand` 模式下因 `/workflow` 文本激活本次会话的工作流工具面。
- 工作流中心的保存/详情/启动/编辑元数据/删除/移动/修订/运行/保存运行/恢复运行与运行事件、产物、脚本步骤、节点正文查询沿用 W0 既有实现（`src/workflows.rs`、`src/app/actions/workflows.rs`、`render.rs` 工作流面板）。

## 7. 未覆盖边界与风险

- **作者卡 `display` 与确认窗设置调整依赖内核补齐**：Rust 工具层 `workflow_authoring.rs` 目前只消费 sidecar `author/prepare` 的 `{ok,input,gate}` 与 `author/execute` 的 `{ok,content,isError}`，`ToolOutput.display` 固定为 `Value::Null`，权限请求 `details` 也不携带 sidecar 归一化后的入参/`display`/`adjustable_settings`；因此因果图、诊断与设置调整控件只在协议行自带 `display` 时渲染，GPUI 无法凭空合成。确认窗中的模型/并发调整与 `workflowRefine` 选项还依赖内核权限应答支持 `updatedInput`/`inputAdjustments`（当前仅支持 Deny + freeText 反馈让模型重写）。
- **完成卡与脚本 transcript 的形态差异**：旧 Electron 在消化完成通知的回合尾部另画四格（时间/tokens/子代理/阶段）+ 产物瓦片；GPUI 在通知行内呈现结果/产物/耗时摘要，实时用量与阶段在调试器/运行卡片里展示，未另做回合尾独立完成卡组件。脚本 transcript 以工作流面板「脚本步骤」+ 节点正文呈现，未做每 run 一个独立侧栏 tab。
- **通知行活状态翻转**：escalation/hole 通知行按载荷静态渲染（等待状态以实时调试器与运行卡片的待答/留白计数为准），未做旧 UI 随 `pendingQuestions`/`holes` 翻转的 30 秒时钟标签。
- **旧 Workflow Debugger 扩展协议**：`docs/workflow-debugger.md` 的 `zcode.dev/workflow/*` 方法在旧仓库也已无实现，内核未提供；本轮调试器建立在真实 V4 投影与既有 journal 查询面上，不引入该旧协议。
- **Node/打包依赖**：原生壳不捆绑 Node，运行 DWF 需要 PATH 上有可用 Node（或 `NIBI_NODE_BINARY`）以及可解析的 `nibi.cjs`；正式包资产由 W2-11 落地，零 Node 替代仍归 W3-08。
- **真实窗口人工点验**：本轮以编译、clippy、核心单测（sidecar 解析、通知/工具卡/权限说明渲染、delta 归约、调试器解析）与现有 fake-kernel 契约测试覆盖，未在真实 GPUI 窗口内逐项点击工作流运行。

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
- `cargo test --locked`：316 passed / 0 failed / 3 ignored；fake-kernel 契约 7 passed。W2-05 新增 12 个核心单测：
  - `dwf_sidecar`（4）：随包布局（Node/bundle/技能目录）；开发源码树布局；显式 `NIBI_DWF_ENGINE_CMD` 保留与缺 Node 降级；显式 bundle/Node 覆盖。
  - `workflow_transcript`（5）：terminal 通知结果/产物/耗时不渲染用户气泡；escalation/hole/stall/blocked 字段；启动与设置调整轮；作者/留白工具卡与 display 诊断/因果图；权限说明格式化与忽略非工作流工具。
  - `model` 增 1 项：`workflowRun.updated`/`removed` 增量（残缺 header 不出生、完整出生、cleared/删除/upsert 顺序、未知 runId）。
  - `workflows` 增 1 项：实时调试器快照解析（阶段/子代理/步骤/问题/留白/计数）。
  - `commands` 增 1 项：`/workflow` 目录呈现与内核透传（不被本地拦截）。
- 未变更依赖（`Cargo.toml`/`Cargo.lock` 无变化）；本地只跑 GPUI Rust 门禁，其余由 `gpui-desktop.yml` 4 job 验证。
