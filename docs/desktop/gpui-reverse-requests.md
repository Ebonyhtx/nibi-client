# GPUI 原生壳反向请求与 Provider runtime headers（W1-01 / W1-02）

实现位置：`apps/nibi-desktop-gpui/src/reverse.rs`（路由器、参数校验、各方法应答、pending/超时/取消）、`src/credentials.rs`（只读凭据解密）、`src/kernel.rs`（读取线程分发与 responder 接线）、`src/settings.rs`（`raw_json` 现读 `setting.json`）。

## 1. 路由器接口与线形（W1-01）

- 内核读取线程遇到带 `id` + `method` 的行时调用 `ReverseRouter::dispatch(id, method, params, responder)`；`responder` 只做一次 `write_line`，同步方法立即回包，长操作在后台线程完成后回包。
- 响应线形与内核协议一致：成功 `{id, result}`，失败 `{id, error:{code, message}}`；参数不合法 `-32602`，未知方法 `-32601`，内部不可用 `-32603`。
- 通知（无 `id`）先交给 `ReverseRouter::handle_notification`；`interaction/providerRuntimeHeadersCancelled` 与 `topic/resource/cancel` 被路由器消费，其余仍走事件通知（lifecycle/telemetry/storageState/conversation frame）。
- 当前阶段各方法的最小应答：

| 方法 | 应答 |
|---|---|
| `session/requestRuntimePreferences` | 校验 `sessionId` 与 `scope`（`runtime-materialization` / `user-execution`），按 `setting.json` 返回偏好 |
| `session/readReplyLanguage` | 校验 `sessionId`，返回 `{language}`（trim、≤256 或 null） |
| `subagents/readRuntimeConfig` | 校验 `sessionId`，返回 `{kind:"built-in-fallback"}` |
| `interaction/browserList` | 校验关键字段，返回 `{browsers:[]}`（无浏览器执行器时的协议空列表） |
| `interaction/browserExecute` | 校验 `requestId`/`sessionId`/`command`，返回 `{ok:false,error:{code:"backend_unavailable"...},elapsedMs:0}` |
| `automation/list` | W2-06 起严格空对象 params，由 `AutomationService` 返回当前工作区 `{automations:[...]}`（协议子集投影）；无 service 时保留 `{automations:[]}` 兜底 |
| `automation/checkTaskBinding` | 校验 `targetTaskId`，真实查询 `tasks.cron_automation_id` 返回 `{bound}`（无 service 时 `{bound:false}`） |
| `automation/create` / `update` / `delete` | W2-06 起走 `AutomationService` 真实落库（20 上限错误码、scheduleRule/carrier/相对延迟/锚点、update 任务缺失 `-32602`；无 service 时保留 `-32603 Scheduled tasks are not available in this host`） |
| `topic/resource/read` | `-32603` 不可用说明（完整群话题随 Bot/远程阶段） |
| `topic/resource/cancel` | 通知消费；若带 `id` 返回 `{cancelled:false}` |
| `bot/channel/reply` | 校验 `taskId`/`inputId`/`toolCallId`/`parts`，`-32603 Channel reply unavailable` |
| `appControl/*` 7 方法 | W1-03 起由 `src/app_control.rs` 严格解析后交给 `AppControlDispatcher`（生产为投递 UI 线程的 `AppControlBridge`）；无 dispatcher 时保留最小协议应答（`cancel`/`sessionCreated` ack，其余 `unavailable`）。详见 [`gpui-app-control.md`](gpui-app-control.md) |

## 2. Provider runtime headers（W1-02）

- `interaction/requestProviderRuntimeHeaders` 先校验参数：`requestId`/`sessionId`/`providerId`、`workspace`（`workspacePath`+`workspaceKey`）、`modelSelection`（`providerId`+`modelId`）、`reason == "model-request"`；`accountAccess` 必须是 `zhipu-account`（`accountType` `zai|bigmodel`、`mode` 三选一、`entitled` 布尔）；`expectedAccountScope` / `rejectedProjectTokenFingerprint` 必须是 64 位小写 hex。
- pending map 以 `workspaceKey + sessionId + requestId` 为 key；后台线程解析凭据，完成后仅在条目仍属于本次请求时回包：
  - 成功：`{headersApplied:true, requestAuth:{apiKey:...}}`；
  - 无 `accountAccess`：`{headersApplied:false, errorMessage:"Provider request auth is unavailable"}`；
  - 账号访问与当前 `setting.json.providerFamilyDomain` 不匹配、缺少 `oauth:<family>:user_info` 身份或缺少 `nibi-jwttoken`：`headersApplied:false` + `"Account request credential is unavailable: <provider>"`；
  - 非 `start-plan` 模式：`account provider <id> (<mode>) is not available without the NIBI app`。
- `interaction/providerRuntimeHeadersCancelled` 用同一 key 移除 pending；迟到结果不再回传。Host 超时 170 s（略短于内核 180 s），到期回 `headersApplied:false` + `Requesting the account credentials timed out`，同样只回一次。
- 凭据只读解密（`src/credentials.rs`）：支持 `enc:v2`（`<data_base>/.nibi/machine/credential-v2.key` 或 `NIBI_CREDENTIAL_SECRET`）、`enc:v1`（`NIBI_CREDENTIAL_SECRET` 或 Node fallback 派生）与无前缀明文；解密侧不创建密钥文件，缺密钥/密文损坏 fail-closed，错误文案不含凭据或密文；令牌只在内存中组装回包，不写日志。
- 产品口径：NIBI 当前内置 Provider 模板均为 API Key，账号型 Provider 套餐层已下线，因此无真实账号 Provider 可做模型请求级验证；W1-02 用真实 `enc:v2` 加密凭据 fixture 覆盖了 `start-plan` 成功/失败、pending 取消/超时与跨 workspace 取消隔离。

## 3. 验证

- `cargo test --locked`：单测 136 passed / 3 ignored（新增 `reverse::tests` 6 项与 `credentials::tests` 3 项），fake-kernel 契约 4 passed。
- 新增 fake-kernel 用例 `reverse_request_router_answers_host_protocol_methods`：fake 一次发 8 条反向请求，验证 runtime preferences、subagent 回退、browser list/execute、appControl 不可用信封、topic `-32603`、未知方法 `-32601`、provider headers 非法参数 `-32602` 均按线形回包。

## 4. AppControl（W1-03）

`appControl/*` 7 个方法的真实路由、严格校验、幂等回执、取消/超时与 UI 线程处理已接入，见 [`gpui-app-control.md`](gpui-app-control.md)。
