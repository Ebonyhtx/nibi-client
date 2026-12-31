//! 命令的处理（[`crate::inbox`] 的裁决与转交）：P1 的五个命令。

use std::path::{Path, PathBuf};

use nibi_kernel_api::attachment::AttachmentSource;
use nibi_kernel_api::env::{EnvPath, WorkspaceRef};
use nibi_kernel_api::env_files::PathStyle;
use nibi_kernel_api::ids::{CommandId, InteractionId, SessionId};
use nibi_kernel_api::interaction::{
    PermissionAnswer, PlanApprovalAnswer, QuestionAnnotation, QuestionAnswer,
};
use nibi_kernel_api::message::{ContentBlock, ImageSource};
use nibi_kernel_api::model::ModelSelection;
use nibi_kernel_api::orchestration::InteractionRequest;
use nibi_kernel_api::permission::{PermissionMode, PermissionRule};
use nibi_kernel_api::session_api::{
    Ack as KernelAck, Command, CommandEnvelope, CreateSession, Delivery, KernelError, RewindScope,
    SessionHandle, WorktreeCreation,
};
use nibi_kernel_api::store::SessionFilter;
use nibi_kernel_protocol_core::rpc::RpcError;
use serde_json::{Map, Value, json};

use crate::conversation_intent;
use crate::inbound::Inbound;
use crate::inbox::{self, Ack, Envelope, Status};
use crate::projection::InputMeta;
use crate::projection::state::{Followup, Phase};
use crate::server::{Server, kernel_error};

/// App 的模型选择 → 内核的选择。
pub(crate) fn selection(value: &Value) -> Option<ModelSelection> {
    Some(ModelSelection {
        provider: value["providerId"].as_str()?.to_owned(),
        model: value["modelId"].as_str()?.to_owned(),
        reasoning: value["options"]["reasoningLevel"]
            .as_str()
            .map(str::to_owned),
        connection: None,
    })
}

/// App 的模式与 plan 开关 → 内核的权限模式与 plan（README §5 的映射；`plan` 是旧写法，读成 plan 开、build）。
pub(crate) fn mode(value: &Value, plan: Option<bool>) -> Option<(PermissionMode, bool)> {
    let name = value.as_str()?;
    if name == "plan" {
        return Some((PermissionMode::Default, true));
    }
    Some((PermissionMode::from_node_name(name)?, plan.unwrap_or(false)))
}

/// 首条输入的执行状态（Node 的 `resolveSubmittedExecutionState`）：`firstInput.mode/planEnabled` 给了就覆盖
/// `config.mode/planEnabled`（Node 的 `resolveExecutionState(payload, current)` 同义）；只给 planEnabled 时
/// 沿用 config 的模式。
fn first_input_execution(
    first: &Value,
    config: &Value,
    fallback: (PermissionMode, bool),
) -> (PermissionMode, bool) {
    let base = mode(&config["mode"], config["planEnabled"].as_bool()).unwrap_or(fallback);
    if let Some(found) = mode(&first["mode"], first["planEnabled"].as_bool()) {
        return found;
    }
    match first["planEnabled"].as_bool() {
        Some(plan) => (base.0, plan),
        None => base,
    }
}

/// 一条附件引用 → 读取来源：`nibi-artifact://` 走 artifact 存储，其余按本机路径。
///
/// 类型不在这里过滤：认不出的类型也要先判一次（`attachment_blocks` 决定读内容还是只留一行说明）。
fn attachment_source(reference: &Value) -> Option<AttachmentSource> {
    let reference = reference["ref"].as_str().unwrap_or_default();
    if reference.is_empty() {
        return None;
    }
    Some(
        if reference.starts_with(nibi_kernel_api::persisted_output::ARTIFACT_SCHEME) {
            AttachmentSource::Artifact {
                uri: reference.to_owned(),
            }
        } else {
            AttachmentSource::Path {
                path: reference.to_owned(),
            }
        },
    )
}

/// 文本附件最多内联的字节数（Node `INLINE_TEXT_ATTACHMENT_MAX_BYTES`）。
pub(crate) const TEXT_ATTACHMENT_MAX_BYTES: usize = 64 * 1024;

/// 模型看不到内容的附件留一行说明（Node `filePartToContentBlock` 的 `[Attached …]` 兜底）。
pub(crate) fn attachment_note(mime: &str, label: &str) -> ContentBlock {
    ContentBlock::Text {
        text: format!("[Attached {mime}: {label}]"),
    }
}

/// 附件的 mime → 内容块的分法（Node `file-part-hydration.ts` 的同一顺序）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MediaKind {
    /// `image/*` → [`ContentBlock::Image`]。
    Image,
    /// `application/pdf` → [`ContentBlock::Document`]。
    Document,
    /// `video/*` → [`ContentBlock::Video`]。
    Video,
    /// `text/*` → 文本块（≤64 KiB），超了留说明。
    Text,
    /// 其余（音频、任意二进制）：没有内容块，留一行说明。
    Note,
}

/// mime 的分法；`;` 之后的参数先剥掉，不分大小写。
pub(crate) fn media_kind(mime: &str) -> MediaKind {
    let media = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if media == "application/pdf" {
        MediaKind::Document
    } else if media.starts_with("video/") {
        MediaKind::Video
    } else if media.starts_with("image/") {
        MediaKind::Image
    } else if media.starts_with("text/") {
        MediaKind::Text
    } else {
        MediaKind::Note
    }
}

/// 命令里的附件（NIBI `AttachmentRef`）→ 模型内容块。
///
/// 与 Node 同一条分法（`file-part-hydration.ts`）：图片进 `Image`、PDF 进 `Document`、视频进 `Video`、
/// `text/*` 读成文本块（≤64 KiB）、其余（音频、任意二进制）留一行 `[Attached …]` 说明。
/// **没有一种类型会让整次发送失败**。附件按 Node 的排法放在正文之前。
///
/// 视频进 `Video` 块是 2026-11-08 补上的：端点没声明 `supportsVideo` 时由 `model::media` 在发送前换成
/// Node 的占位文字，与图片/PDF 同一条规则（不发出去不代表拒绝接收）。
///
/// 与 Node 的已知差异：引用读不出来时这里报 `attachmentUnreadable`，Node 会静默降级成占位文本。
/// 报错是有意的——用户贴的截图不见了比一次明确的失败更难发现。
async fn attachment_blocks(
    kernel: &std::sync::Arc<dyn nibi_kernel_api::session_api::Kernel>,
    session: &SessionId,
    workspace: &WorkspaceRef,
    refs: &[Value],
) -> Result<Vec<ContentBlock>, (&'static str, String)> {
    use base64::Engine;

    let mut blocks = Vec::with_capacity(refs.len());
    for reference in refs {
        let mime = reference["mime"].as_str().unwrap_or_default();
        let media = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        let label = reference["fileName"]
            .as_str()
            .filter(|name| !name.is_empty())
            .or_else(|| reference["ref"].as_str().filter(|path| !path.is_empty()))
            .unwrap_or(mime);
        let kind = media_kind(mime);
        // 音频与任意二进制没有可用的内容块：不读内容，只留说明。
        let Some(source) = attachment_source(reference).filter(|_| kind != MediaKind::Note) else {
            blocks.push(attachment_note(mime, label));
            continue;
        };
        let loaded = kernel
            .load_attachment(session, workspace, source)
            .await
            .map_err(|error| {
                (
                    "fault.command.attachmentUnreadable",
                    error.to_string(),
                )
            })?;
        // 借用而不是移动：文本分支还要原字节（`String::from_utf8_lossy`）。
        let source = ImageSource::Base64 {
            media_type: loaded.media_type.unwrap_or_else(|| media.clone()),
            data: base64::engine::general_purpose::STANDARD.encode(&loaded.bytes),
        };
        match kind {
            MediaKind::Document => blocks.push(ContentBlock::Document {
                source,
                name: reference["fileName"].as_str().map(str::to_owned),
            }),
            MediaKind::Video => blocks.push(ContentBlock::Video {
                source,
                name: reference["fileName"].as_str().map(str::to_owned),
            }),
            MediaKind::Image => blocks.push(ContentBlock::Image { source }),
            MediaKind::Text if loaded.bytes.len() <= TEXT_ATTACHMENT_MAX_BYTES => {
                blocks.push(ContentBlock::Text {
                    text: String::from_utf8_lossy(&loaded.bytes).into_owned(),
                });
            }
            // 超长文本与 Note 一样只留说明。
            MediaKind::Text | MediaKind::Note => blocks.push(attachment_note(mime, label)),
        }
    }
    Ok(blocks)
}

/// 正文与附件内容块：图片在前、正文在后（Node `buildUserContentFromTurn` 的排法）。
fn with_text(text: String, mut blocks: Vec<ContentBlock>) -> Vec<ContentBlock> {
    if !text.is_empty() {
        blocks.push(ContentBlock::Text { text });
    }
    blocks
}

/// `createSession.mcpServers` → 会话级的 MCP 服务器（NIBI `nibiProtocolMcpServerSchema` 的两种形态）。
/// 形状已由契约层按同一 zod 生成的 schema 校验过，这里只做字段搬运；认不出的形态整条丢掉（不静默：
/// 调用方在数量不等时 warn）。`oauth` 与 `protocolVersion` 原样带上：令牌由入口的令牌端口取，
/// 现代握手在 `ext::mcp::connection` 里协商。
pub(crate) fn session_mcp_servers(payload: &Value) -> Vec<nibi_kernel_api::mcp_session::SessionMcpServer> {
    use std::collections::BTreeMap;

    use nibi_kernel_api::mcp::{McpOAuthConfig, McpProtocolVersion, McpTransportConfig};
    use nibi_kernel_api::mcp_session::{McpIsolation, SessionMcpServer};

    let entries = |value: &Value| -> BTreeMap<String, String> {
        value
            .as_array()
            .map(|pairs| {
                pairs
                    .iter()
                    .filter_map(|pair| {
                        Some((
                            pair["name"].as_str()?.to_owned(),
                            pair["value"].as_str()?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let isolation = |server: &Value| {
        match server["isolation"].as_str() {
            Some("workspace") => McpIsolation::Workspace,
            _ => McpIsolation::Session,
        }
    };
    payload["mcpServers"]
        .as_array()
        .map(|servers| {
            servers
                .iter()
                .filter_map(|server| {
                    let name = server["name"].as_str()?.to_owned();
                    let transport = match server["command"].as_str() {
                        Some(command) => McpTransportConfig::Stdio {
                            command: command.to_owned(),
                            args: server["args"]
                                .as_array()
                                .map(|args| {
                                    args.iter()
                                        .filter_map(|arg| arg.as_str().map(str::to_owned))
                                        .collect()
                                })
                                .unwrap_or_default(),
                            env: entries(&server["env"]),
                            cwd: None,
                        },
                        None => match server["type"].as_str()? {
                            "http" => McpTransportConfig::Http {
                                url: server["url"].as_str()?.to_owned(),
                                headers: entries(&server["headers"]),
                            },
                            "sse" => McpTransportConfig::Sse {
                                url: server["url"].as_str()?.to_owned(),
                                headers: entries(&server["headers"]),
                            },
                            _ => return None,
                        },
                    };
                    Some(SessionMcpServer {
                        name,
                        transport,
                        always_load: server["alwaysLoad"].as_bool().unwrap_or(false),
                        timeout_ms: server["timeoutMs"].as_u64(),
                        isolation: isolation(server),
                        // 形状已由契约层校验过；认不出的 OAuth 配置按「没有」处理（连接会得到 401）。
                        oauth: server
                            .get("oauth")
                            .filter(|value| !value.is_null())
                            .and_then(|value| McpOAuthConfig::from_value(value).ok()),
                        protocol_version: match server["protocolVersion"].as_str() {
                            Some("legacy") => McpProtocolVersion::Legacy,
                            Some("2026-07-28") => McpProtocolVersion::Modern,
                            _ => McpProtocolVersion::Auto,
                        },
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// row-targeting 的 `target`（`conversationRowTargetSchema`：rowId + entityId）。
struct TargetRow {
    row_id: u64,
    entity: String,
}

fn target_row(payload: &Value) -> Option<TargetRow> {
    let target = &payload["target"];
    Some(TargetRow {
        row_id: target["rowId"].as_u64()?,
        entity: target["entityId"].as_str()?.to_owned(),
    })
}

/// CAS 命令共用的 revision + logEpoch 比较（Node command-inbox.ts:344-351）：
/// revision 不符 → `proto.staleRevision`；logEpoch 不符 → `proto.staleLogEpoch`。
/// row-targeting 命令两者都比；其余 CAS 命令只比 revision（`compare_epoch=false`）。
fn cas_check_with_epoch(
    command: &str,
    base_revision: Option<u64>,
    base_epoch: Option<&str>,
    current_revision: u64,
    current_epoch: &str,
    compare_epoch: bool,
) -> Option<Ack> {
    if base_revision != Some(current_revision) {
        return Some(Ack::refused(
            command,
            Status::Stale,
            "proto.staleRevision",
            "the session changed",
            current_revision,
        ));
    }
    if compare_epoch && base_epoch != Some(current_epoch) {
        return Some(Ack::refused(
            command,
            Status::Stale,
            "proto.staleLogEpoch",
            "the conversation log moved on",
            current_revision,
        ));
    }
    None
}

/// Human 用户消息的可见文本；合成消息与 INTERRUPT_TEXTS 撤回补条返回空。
fn user_text(message: &nibi_kernel_api::message::Message) -> String {
    let nibi_kernel_api::message::Message::User(user) = message else {
        return String::new();
    };
    if user.origin != nibi_kernel_api::message::UserOrigin::Human {
        return String::new();
    }
    let text = crate::projection::text_of(&user.content);
    if nibi_kernel_api::user_input::INTERRUPT_TEXTS.contains(&text.as_str()) {
        return String::new();
    }
    text
}

/// `guard.latestQueryEditOnly`：editUserQuery 只许改最后一条 real user query——
/// 历史编辑会回退 active branch。
fn edit_target_guard(
    messages: &[nibi_kernel_api::message::Message],
    entity: &str,
) -> Result<(), String> {
    let latest = messages
        .iter()
        .rev()
        .find(|message| !user_text(message).is_empty())
        .ok_or("no real user query in the conversation")?;
    if latest.id().as_str() == entity {
        return Ok(());
    }
    Err("guard.latestQueryEditOnly: editUserQuery only edits the latest real user query".to_owned())
}

/// row-targeting 的 target 解析：行存在、entityId 对得上、已结算出 assistant 消息。
fn row_message_id(row: &Map<String, Value>, entity: &str) -> Result<String, String> {
    if row.get("entityId").and_then(Value::as_str) != Some(entity) {
        return Err("the row moved on; refresh the conversation and retry".to_owned());
    }
    row.get("assistantResponseId")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "the row has no settled assistant response yet".to_owned())
}

/// NIBI `switchModelConfig` 的扁平 payload → 内核选择（provider/model/thought）。
fn model_config_selection(payload: &Value) -> Option<ModelSelection> {
    Some(ModelSelection {
        provider: payload["provider"].as_str()?.to_owned(),
        model: payload["model"].as_str()?.to_owned(),
        reasoning: payload["thought"].as_str().map(str::to_owned),
        connection: None,
    })
}

/// NIBI `createSession.config` 的扁平 provider/model/thought（Host 的旧写法）→ 内核选择；
/// `config.modelSelection` 缺席时的回落。provider 与 model 必须同时给出。
fn flat_selection(config: &Value) -> Option<ModelSelection> {
    let provider = config["provider"].as_str()?;
    let model = config["model"].as_str()?;
    Some(ModelSelection {
        provider: provider.to_owned(),
        model: model.to_owned(),
        reasoning: config["thought"].as_str().map(str::to_owned),
        connection: None,
    })
}

/// NIBI `cancelBackgroundWork` 的拒绝 fault 前缀（Node `BACKGROUND_WORK_CANCEL_REJECTED_FAULT_PREFIX`）：
/// core 明确回"没有取消任何东西"时上行 rejected 而不是假装成功。reason 是
/// `not_found` / `not_running` / `cancel_not_supported`。
pub const BACKGROUND_WORK_CANCEL_REJECTED_FAULT_PREFIX: &str =
    "fault.command.backgroundWorkCancelRejected.";

/// 内核 `StopTask` 的拒绝文案是给人看的；这里按关键词归到 NIBI 的 fault 码。
/// 归不进三类的用 `unknown`——宁可暴露"码未知"，也不把拒绝伪装成 accepted。
/// TODO(kernel)：等 kernel 的 StopTask 回执带机器可读 reason 后删掉这个近似映射。
fn background_work_cancel_code(reason: &str) -> &'static str {
    let lower = reason.to_ascii_lowercase();
    if lower.contains("not running") {
        "not_running"
    } else if lower.contains("not found")
        || lower.contains("no task found")
        || lower.contains("unknown")
        || lower.contains("no such")
    {
        "not_found"
    } else if lower.contains("cancel") && lower.contains("support") {
        "cancel_not_supported"
    } else {
        "unknown"
    }
}

pub(crate) async fn send(handle: &dyn SessionHandle, id: &str, command: Command) -> KernelAck {
    handle
        .send(CommandEnvelope {
            id: CommandId::new(id),
            command,
        })
        .await
}

fn unsupported(envelope: &Envelope, revision: u64) -> Ack {
    // 明确列在 BLOCKED_COMMANDS 里的命令把"缺什么能力"一起说出来：切默认前要能看出这些是功能
    // 缺口，不是没接线。
    let missing = crate::nibi_commands::BLOCKED_COMMANDS
        .iter()
        .find(|(name, _)| *name == envelope.kind)
        .map(|(_, reason)| *reason);
    let message = match missing {
        Some(reason) => format!("{} is not supported by this kernel yet: {reason}", envelope.kind),
        None => format!("{} is not supported by this agent yet", envelope.kind),
    };
    Ack::refused(
        &envelope.command_id,
        Status::Rejected,
        "proto.unsupportedCommand",
        message,
        revision,
    )
}

pub async fn command(server: &Server, params: Value) -> Result<Value, RpcError> {
    let envelope: Envelope = serde_json::from_value(params.clone())
        .map_err(|error| RpcError::invalid_params(format!("Invalid command envelope: {error}")))?;
    // 首 token 观察：命令到达就记（重复与满容量不记；与 Node 的 receive 同一时机）。
    observe_received(server, &envelope).await;
    let key = inbox::key(envelope.session_id.as_deref(), &envelope.command_id);
    let known = server
        .remembered
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
        .cloned();
    if let Some(known) = known {
        return Ok(inbox::duplicate(&known).to_value());
    }
    let ack = match Inbound::get().command(&params) {
        Err(message) => Ack::refused(
            &envelope.command_id,
            Status::Rejected,
            "proto.invalidPayload",
            message,
            0,
        ),
        Ok(()) => decide(server, &envelope).await,
    };
    observe_settled(server, &envelope, &ack).await;
    if ack.status != Status::Duplicate {
        server
            .remembered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .put(key, ack.clone());
    }
    // 命令事实（G2）：会话命令照 Node 的格式落库；写失败只记日志，ACK 照常回。
    if let Some(session) = &envelope.session_id
        && ack.is_fact()
        && let Err(error) = server
            .kernel
            .put_session_record(&SessionId::new(session), inbox::fact(&ack))
            .await
    {
        tracing::warn!(event = "protocol.command_fact.failed", error = %error, "writing the command fact failed");
    }
    Ok(ack.to_value())
}

/// 命令到达：renderer 带了 `ttft` 就建一条观察记录并发第一份快照。
async fn observe_received(server: &Server, envelope: &Envelope) {
    let Some(context) = envelope.ttft.as_ref().and_then(|value| {
        serde_json::from_value::<nibi_kernel_api::local_ttft::LocalTtftContext>(value.clone()).ok()
    }) else {
        return;
    };
    let now = server.context.now();
    // 忙闲（`sendMode`）要读投影；命令入口不为埋点开会话，未知即不写。
    if let Some(fact) = server.local_ttft.receive(
        &context,
        &envelope.command_id,
        envelope.session_id.as_deref(),
        now,
        None,
    ) && let Ok(payload) = serde_json::to_value(fact)
    {
        server.context.notify(crate::local_ttft::METHOD, &payload).await;
    }
}

/// 命令结算：accepted 记受理时刻，rejected/failed/noop 记终态。
async fn observe_settled(server: &Server, envelope: &Envelope, ack: &Ack) {
    let now = server.context.now();
    let fact = match ack.status {
        Status::Accepted | Status::Duplicate => server.local_ttft.admitted(&envelope.command_id, now),
        Status::Rejected | Status::Failed | Status::Noop => {
            server.local_ttft.rejected(&envelope.command_id, now)
        }
        Status::Stale => None,
    };
    if let Some(fact) = fact
        && let Ok(payload) = serde_json::to_value(fact)
    {
        server.context.notify(crate::local_ttft::METHOD, &payload).await;
    }
}

async fn decide(server: &Server, envelope: &Envelope) -> Ack {
    if envelope.kind == "createSession" {
        return create_session(server, envelope).await;
    }
    let Some(session) = envelope.session_id.as_deref() else {
        return Ack::refused(
            &envelope.command_id,
            Status::Rejected,
            "proto.sessionRequired",
            "this command needs a sessionId",
            0,
        );
    };
    // 删除必须**幂等**，所以不能先 `live()`：已经软删过的会话 open 会 NotFound，Host 在
    // 归档管理里重试删除就会永远失败（`proto.sessionNotFound`，2026-11-09 真机）。Node 的
    // softDeleteSession 也是 0 行更新也算成功。
    if envelope.kind == "deleteSession" {
        let revision = server
            .bridge
            .get(&SessionId::new(session))
            .map_or(0, |live| live.sink.status().1);
        return delete_session(server, envelope, revision).await;
    }
    let live = match server.live(&SessionId::new(session)).await {
        Ok(live) => live,
        Err(error) => {
            return Ack::refused(
                &envelope.command_id,
                Status::Rejected,
                "proto.sessionNotFound",
                kernel_error(&error).message,
                0,
            );
        }
    };
    let (phase, revision) = live.sink.status();
    let handle = live.handle.as_ref();
    match envelope.kind.as_str() {
        "sendText" => send_text(server, handle, &live.sink, envelope, phase, revision).await,
        "stop" => match send(handle, &envelope.command_id, Command::Interrupt).await {
            KernelAck::Accepted { .. } => Ack::accepted(&envelope.command_id, revision, None),
            KernelAck::Duplicate => {
                inbox::duplicate(&Ack::accepted(&envelope.command_id, revision, None))
            }
            KernelAck::Rejected { reason } => Ack::refused(
                &envelope.command_id,
                Status::Noop,
                "proto.nothingToStop",
                reason,
                revision,
            ),
        },
        "resolveInteraction" => resolve(handle, &live.sink, envelope, revision).await,
        "setFollowupMode" => set_followup(server, handle, &live, envelope).await,
        "switchModelConfig" => switch_model_config(handle, &live.sink, envelope).await,
        "switchCollaborationMode" => switch_collaboration_mode(handle, &live.sink, envelope).await,
        "compact" => compact_session(handle, envelope, revision).await,
        "renameSession" => rename_session(handle, envelope, revision).await,
        "cancelBackgroundWork" => cancel_background_work(server, handle, envelope, revision).await,
        "forkAssistant" => fork_assistant(server, handle, &live.sink, envelope).await,
        "applyFileRewind" => apply_file_rewind(handle, &live.sink, envelope).await,
        "retryTurn" => retry_turn(handle, &live.sink, envelope).await,
        "editUserQuery" => edit_user_query(server, handle, &live.sink, envelope).await,
        "editQueueItem" => edit_queue_item(handle, &live.sink, envelope).await,
        "lockQueueItemEdit" => lock_queue_item_edit(handle, envelope).await,
        "releaseQueueItemEdit" => release_queue_item_edit(handle, envelope).await,
        "deleteQueueItem" => delete_queue_item(handle, envelope).await,
        "reorderQueueItem" => reorder_queue_item(handle, envelope).await,
        "setAutoDrain" => set_auto_drain(handle, envelope).await,
        "sendQueuedNow" => send_queued_now(handle, envelope, revision).await,
        "setAssistantFeedback" => set_assistant_feedback(server, handle, &live.sink, envelope).await,
        "createSelectionSideSession" => {
            create_selection_side_session(server, handle, envelope).await
        }
        "sendGoalCommand" => send_goal_command(handle, envelope).await,
        "pauseGoal" => set_goal_paused(handle, envelope, true).await,
        "resumeGoal" => set_goal_paused(handle, envelope, false).await,
        "snoozeInteractionAutoResolution" => {
            snooze_interaction_auto_resolution(&live, envelope, revision).await
        }
        "discardSharedContext" => discard_shared_context(server, &live.sink, envelope, revision).await,
        "startSavedWorkflow" => start_saved_workflow(server, Some(handle), envelope, revision).await,
        "resumeWorkflowRun" => resume_workflow_run(server, envelope, revision).await,
        "amendWorkflowRunSettings" => {
            amend_workflow_run_settings(server, Some(handle), envelope, revision).await
        }
        "requestWorkspaceHookReview" => {
            crate::hook_review::request(server, &live.sink, envelope, revision).await
        }
        "respondWorkspaceHookReview" => {
            crate::hook_review::respond(server, &live.sink, envelope, revision).await
        }
        "toggleWorkspaceHookReviewItem" => {
            crate::hook_review::toggle(server, &live.sink, envelope, revision).await
        }
        "revokeWorkspaceHookTrust" => {
            crate::hook_review::revoke(server, &live.sink, envelope, revision).await
        }
        _ => unsupported(envelope, revision),
    }
}

const WORKTREE_CWD_UNAVAILABLE: &str = "guard.worktreeCwdUnavailable";
const WORKTREE_CWD_UNTRUSTED: &str = "guard.worktreeCwdUntrusted";
const WORKTREE_CWD_MISMATCH: &str = "guard.worktreeCwdMismatch";

#[expect(
    clippy::disallowed_methods,
    reason = "validates Host-supplied worktree directory existence and canonical identity on the OS filesystem"
)]
fn existing_directory(path: &str, what: &str) -> Result<PathBuf, (&'static str, String)> {
    if !Path::new(path).is_absolute() {
        return Err((
            WORKTREE_CWD_UNAVAILABLE,
            format!("{what} must be an absolute path: {path}"),
        ));
    }
    let canonical = std::fs::canonicalize(path).map_err(|_| {
        (
            WORKTREE_CWD_UNAVAILABLE,
            format!("{what} does not exist: {path}"),
        )
    })?;
    if !canonical.is_dir() {
        return Err((
            WORKTREE_CWD_UNAVAILABLE,
            format!("{what} is not a directory: {path}"),
        ));
    }
    Ok(canonical)
}

/// Host 可信的会话 cwd（受管 worktree）：目录必须存在；与 workspace 相同视为无覆盖；
/// 不同时必须带 `worktreeCreation` 且 cwd 在其根内。返回 `None` 表示沿用 workspace 根。
/// Renderer/模型不能伪造：两个字段只由 Host 的 worktree 服务在可信命令里携带。
#[expect(
    clippy::disallowed_methods,
    reason = "compares Host-supplied worktree cwd against workspace root canonical path"
)]
fn trusted_session_cwd(
    workspace_root: &str,
    cwd: Option<&str>,
    worktree_creation: Option<&Value>,
) -> Result<Option<EnvPath>, (&'static str, String)> {
    let Some(cwd) = cwd else { return Ok(None) };
    let canonical_cwd = existing_directory(cwd, "session cwd")?;
    // 与 workspace 相同：不改变执行目录（比较规范化路径，兼容末尾分隔符与大小写）。
    if PathStyle::infer(cwd).same(cwd, workspace_root)
        || std::fs::canonicalize(workspace_root)
            .is_ok_and(|workspace| workspace == canonical_cwd)
    {
        return Ok(None);
    }
    let Some(root) = worktree_creation
        .and_then(|creation| creation["path"].as_str())
        .filter(|root| !root.is_empty())
    else {
        return Err((
            WORKTREE_CWD_UNTRUSTED,
            format!("session cwd requires a Host worktree creation: {cwd}"),
        ));
    };
    let canonical_root = existing_directory(root, "worktree root")?;
    let style = PathStyle::infer(root);
    if !style.is_within(cwd, root)
        || !canonical_cwd.starts_with(&canonical_root)
    {
        return Err((
            WORKTREE_CWD_MISMATCH,
            format!("session cwd {cwd} is outside worktree {root}"),
        ));
    }
    Ok(Some(EnvPath::new(cwd)))
}

/// Host 可信的 worktree 创建结果（NIBI `createSession.worktreeCreation`）的严格形状。
/// `ref` 是 Node 的 `null` 或分支名；其余字段缺失/类型不对时返回 None（创建前拒绝）。
fn worktree_creation_of(value: &Value) -> Option<WorktreeCreation> {
    let path = value["path"].as_str().filter(|path| !path.is_empty())?;
    let sha = value["sha"].as_str()?;
    let reference = match &value["ref"] {
        Value::Null => None,
        Value::String(reference) => Some(reference.clone()),
        _ => return None,
    };
    let output = value["output"].as_str()?;
    Some(WorktreeCreation {
        path: path.to_owned(),
        sha: sha.to_owned(),
        reference,
        output: output.to_owned(),
    })
}

async fn create_session(server: &Server, envelope: &Envelope) -> Ack {
    let payload = &envelope.payload;
    // R12/R23：照上游实现会静默丢 NIBI 的 createSession 字段。契约层先点名上报，
    // 处理器逐项实现后从这里移出；不允许“ACK 成功但字段丢了”装作没事。
    let unsupported =
        crate::nibi_commands::NibiCommands::unsupported_create_session_fields(payload);
    if !unsupported.is_empty() {
        tracing::warn!(
            event = "protocol.create_session.fields_unsupported",
            fields = ?unsupported,
            "createSession carries fields the kernel does not consume yet"
        );
    }
    let config = &payload["config"];
    let first = &payload["firstInput"];
    let chosen = selection(&config["modelSelection"])
        .or_else(|| flat_selection(config))
        .or_else(|| selection(&first["modelSelection"]))
        .unwrap_or_else(|| server.defaults.selection.clone());
    let (mut permission, mut plan) =
        first_input_execution(first, config, (server.defaults.mode, false));
    // 群协作会话（`permissionScope: "session"`）：Node 的 v4-bridge 在 record 建好后
    // `setExecutionState({mode:"build"})`，与这里创建期就落 build 等价；授权行在创建后写（见下）。
    let scoped = payload["permissionScope"].as_str() == Some("session");
    if scoped {
        permission = PermissionMode::Default;
        plan = false;
    }
    // Host 没给 sessionId 时让 kernel 生成（注入的 Ids → `sess_<uuid>`，与 Node 同格式）；
    // 协议层不再自带 id 生成器。
    let requested = payload["sessionId"].as_str().map(SessionId::new);
    let workspace = payload["workspaceId"].as_str().unwrap_or_default();
    // 受管 worktree：cwd 只由 Host 可信命令携带；目录不存在、缺 worktreeCreation 或越出
    // worktree 根时在创建前拒绝，不落半个会话。
    let cwd = match trusted_session_cwd(
        workspace,
        payload["cwd"].as_str(),
        payload.get("worktreeCreation").filter(|value| !value.is_null()),
    ) {
        Ok(cwd) => cwd,
        Err((code, message)) => {
            return Ack::refused(&envelope.command_id, Status::Rejected, code, message, 0);
        }
    };
    if let Some(creation) = payload
        .get("worktreeCreation")
        .filter(|value| !value.is_null())
    {
        // 事实的严格形状在创建前校验：坏数据不能留下半个会话，也不能静默丢弃字段。
        if worktree_creation_of(creation).is_none() {
            return Ack::refused(
                &envelope.command_id,
                Status::Rejected,
                "proto.invalidPayload",
                "worktreeCreation must be {path, sha, ref, output}".to_owned(),
                0,
            );
        }
    }
    let workspace_root = cwd
        .as_ref()
        .map_or_else(|| workspace.to_owned(), |cwd| cwd.as_str().to_owned());
    let create = CreateSession {
        id: requested,
        workspace: server.workspace(&workspace_root),
        selection: chosen,
        mode: permission,
        plan,
    };
    // Node 的 v4 `createSession` 一律按 **deferred** 建（草稿不进 sqlite，首条输入提交时才提升）；
    // 以前这里直接 `create_session`，于是 UI 的草稿预热会话会立刻落库，侧栏与归档里堆满
    // 「新任务」空会话（2026-11-09 真机验收）。协议测试替身没有 deferred 实现时退回立即落库。
    let created = match server
        .kernel
        .create_session_deferred(create.clone(), None)
        .await
    {
        Err(KernelError::Unsupported { .. }) => server.kernel.create_session(create).await,
        other => other,
    };
    let refused = |message: String| {
        Ack::refused(
            &envelope.command_id,
            Status::Failed,
            "fault.command.createSessionFailed",
            message,
            0,
        )
    };
    let id = match created {
        Ok(id) => id,
        Err(error) => return refused(error.to_string()),
    };
    // 群协作授权：Node 在 createSessionRecord 之后立即 updateSession({permission})；写不进去时整条
    // 创建失败（Host 的群任务不能带着项目级授权开跑）。
    if scoped
        && let Err(error) = server
            .kernel
            .apply_session_permission_scope(&id, "session")
            .await
    {
        return refused(error.to_string());
    }
    // MCP 是创建期配置（NIBI createSession.mcpServers）：会话的工具表从此就是这批服务器。
    // 连接在后台建立；给了列表但一条都没认出来时点名，不静默。
    if let Some(raw) = payload["mcpServers"].as_array() {
        let servers = session_mcp_servers(&Value::Object(
            std::iter::once(("mcpServers".to_owned(), Value::Array(raw.clone()))).collect(),
        ));
        if servers.len() != raw.len() {
            tracing::warn!(
                event = "protocol.create_session.mcp_servers_unparsed",
                given = raw.len(),
                parsed = servers.len(),
                "createSession.mcpServers has entries the kernel cannot map"
            );
        }
        let workspace = server.workspace(payload["workspaceId"].as_str().unwrap_or_default());
        if let Err(error) = server.kernel.start_session_mcp(&id, &workspace, servers).await {
            tracing::warn!(
                event = "protocol.create_session.mcp_servers_failed",
                session = %id,
                error = %error,
                "the kernel refused the session MCP servers"
            );
        }
    }
    // 附加工作目录（NIBI createSession.additionalDirectories）：判决链按"在工作区内"处理，
    // 环境段列出它们。空列表等于没有。
    if let Some(dirs) = payload["additionalDirectories"].as_array() {
        let directories: Vec<EnvPath> = dirs
            .iter()
            .filter_map(Value::as_str)
            .map(EnvPath::new)
            .collect();
        if directories.len() != dirs.len() {
            tracing::warn!(
                event = "protocol.create_session.additional_directories_unparsed",
                given = dirs.len(),
                parsed = directories.len(),
                "createSession.additionalDirectories has entries the kernel cannot map"
            );
        }
        if let Err(error) = server.kernel.set_session_directories(&id, directories).await {
            tracing::warn!(
                event = "protocol.create_session.additional_directories_failed",
                session = %id,
                error = %error,
                "the kernel refused the session additional directories"
            );
        }
    }
    if let Some(followup) = config["followupMode"].as_str().and_then(Followup::parse) {
        server
            .followups
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.clone(), followup);
    }
    let live = match server.live(&id).await {
        Ok(live) => live,
        Err(error) => return refused(error.to_string()),
    };
    // 受管 worktree：事实先交给会话 actor；首轮输入落库时写 timeline part 并发
    // `WorktreeCreated`（Node 的 ensureSessionPersisted 之后、TurnStarted 之前）。
    // 独立 command id：与随后的首条输入共用 id 会被 actor 的 seen 集判成重复命令。
    if let Some(creation) = payload
        .get("worktreeCreation")
        .filter(|value| !value.is_null())
        .and_then(worktree_creation_of)
    {
        let setup = format!("{}:worktree", envelope.command_id);
        if !matches!(
            send(
                live.handle.as_ref(),
                &setup,
                Command::SetWorktreeCreation { creation },
            )
            .await,
            KernelAck::Accepted { .. }
        ) {
            return refused("the session refused its worktree creation fact".to_owned());
        }
    }
    // 动态工作流灰度的显式值（Host 只在开启时带）：Host 关闭时什么都不发，所以这里只认 `true`；
    // 与 workspace 策略取或（Node `resolveDynamicWorkflowRuntimeGate` 同序）。必须在会话打开之后落：
    // 打开时按 workspace 策略定了缺省门（Host 进程缺席 = 关闭）。
    if payload["dynamicWorkflowEnabled"].as_bool() == Some(true) {
        let on_demand = payload["dynamicWorkflowMode"].as_str() == Some("onDemand");
        if let Err(error) = server
            .kernel
            .set_session_dynamic_workflow(
                &id,
                nibi_kernel_api::session_api::DynamicWorkflowGate::new(true, on_demand),
            )
            .await
        {
            tracing::warn!(
                event = "protocol.create_session.dynamic_workflow_failed",
                session = %id,
                error = %error,
                "the kernel refused the explicit dynamic workflow gate"
            );
        }
    }
    crate::subscribe::announce(&live);
    let mut result = json!({"type": "createSession", "sessionId": id.as_str()});
    let first = &payload["firstInput"];
    if let Some(text) = first["text"].as_str() {
        // 首条输入的附件（图片）与正文一起提交；解不出就拒绝（会话按 Node 的 draft 语义留下）。
        let refs = first["attachments"].as_array().cloned().unwrap_or_default();
        let submit = if refs.is_empty() {
            Command::Submit {
                text: text.to_owned(),
                attachments: Vec::new(),
                delivery: Delivery::Queue,
            }
        } else {
            let workspace = server.workspace(payload["workspaceId"].as_str().unwrap_or_default());
            match attachment_blocks(&server.kernel, &id, &workspace, &refs).await {
                Ok(blocks) => Command::SubmitContent {
                    content: with_text(text.to_owned(), blocks),
                    delivery: Delivery::Queue,
                },
                Err((code, message)) => {
                    return Ack::refused(&envelope.command_id, Status::Rejected, code, message, 0);
                }
            }
        };
        live.sink.remember_input(
            &envelope.command_id,
            input_meta(envelope, first, "startNow", "startNow", None, "sendText"),
        );
        if let KernelAck::Accepted { .. } =
            send(live.handle.as_ref(), &envelope.command_id, submit).await
        {
            result["input"] = json!({"delivery": "startNow", "inputId": envelope.command_id});
        }
    }
    Ack::accepted(&envelope.command_id, 0, Some(result))
}

fn input_meta(
    envelope: &Envelope,
    payload: &Value,
    requested: &'static str,
    admitted: &'static str,
    intent: Option<Value>,
    kind: &'static str,
) -> InputMeta {
    InputMeta {
        client: envelope.client_id.clone(),
        origin: envelope
            .input_origin
            .clone()
            .or_else(|| payload["inputOrigin"].as_str().map(str::to_owned)),
        kind,
        text: payload["text"].as_str().unwrap_or_default().to_owned(),
        selection: payload.get("modelSelection").cloned(),
        mode: payload["mode"].as_str().map(str::to_owned),
        plan: payload["planEnabled"].as_bool(),
        admitted_at: 0,
        requested,
        admitted,
        attachments: payload
            .get("attachments")
            .filter(|value| value.as_array().is_some_and(|items| !items.is_empty()))
            .cloned(),
        intent,
    }
}

/// `sendText` 里只属于这一轮的固定事实；两个字段都没有时返回 None（不发空命令）。
fn turn_facts(payload: &Value) -> Option<nibi_kernel_api::automation::TurnFacts> {
    let automation_id = payload["automationId"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let bot_delivery_target = payload
        .get("botDeliveryTarget")
        .filter(|value| value.is_object())
        .cloned();
    (automation_id.is_some() || bot_delivery_target.is_some()).then(|| {
        nibi_kernel_api::automation::TurnFacts {
            automation_id,
            bot_delivery_target,
        }
    })
}

/// `sendText` 的 turn 级工具禁用名单（NIBI #21）：精确工具名（含 `mcp__` 前缀名），大小写敏感。
/// 去重、去空（schema 只保证非空字符串，不保证 trim 后非空）；空名单返回 None（不发空命令）。
fn turn_tool_disallowlist(payload: &Value) -> Option<Vec<String>> {
    let names = payload.get("toolDisallowlist")?.as_array()?;
    let mut unique = std::collections::BTreeSet::new();
    for name in names {
        if let Some(name) = name.as_str().map(str::trim).filter(|name| !name.is_empty()) {
            unique.insert(name.to_owned());
        }
    }
    (!unique.is_empty()).then(|| unique.into_iter().collect())
}

async fn send_text(
    server: &Server,
    handle: &dyn SessionHandle,
    live: &crate::live::Live,
    envelope: &Envelope,
    phase: Phase,
    revision: u64,
) -> Ack {
    let payload = &envelope.payload;
    let command = envelope.command_id.as_str();
    // 本轮事实（定时任务执行轮的 automationId、Bot 来源的回推目标）：只开这一轮，不写会话配置。
    if let Some(facts) = turn_facts(payload) {
        send(
            handle,
            &format!("{command}:turn-facts"),
            Command::SetTurnFacts {
                command: CommandId::new(command),
                facts,
            },
        )
        .await;
    }
    // turn 级工具禁用名单（NIBI #21，`toolDisallowlist`）：与轮次事实同一个生命周期。Host 一直在
    // sendText 里带它（automation 轮强制去掉 Cron 三件套、cron task 会话的后续输入保持工具面隔离、
    // workflow actor 的轮级工具面），内核此前收到后直接丢弃——模型仍看得到名单里的工具，猜名调用
    // 也照常执行。开这一轮之前交给 actor，主循环按它过滤快照、派发处按 no_such_tool 复查。
    if let Some(tools) = turn_tool_disallowlist(payload) {
        send(
            handle,
            &format!("{command}:turn-tools"),
            Command::SetTurnToolDisallowlist {
                command: CommandId::new(command),
                tools,
            },
        )
        .await;
    }
    // 这次提交带的模型与模式先作用到会话（同 Node：Submission 带完整的选择）。
    let view = handle.view().await.ok();
    // 草稿会话（`persistence: "deferred"`）首轮发送前才装 MCP：草稿期只冻结
    // skills/hooks/agents，不连插件；工具表必须在 turn 开始前补装并等就绪
    // （上游 Node 懒连接的同一语义，2026-11-26）。
    if handle.is_draft()
        && let Some(workspace) = view.as_ref().map(|view| view.meta.workspace.clone())
        && let Err(error) = server
            .kernel
            .attach_session_plugin_mcp(handle.id(), &workspace)
            .await
    {
        tracing::warn!(
            %error,
            session = %handle.id(),
            "could not attach the draft session's plugin MCP"
        );
    }
    if let Some(chosen) = selection(&payload["modelSelection"])
        && view.as_ref().is_none_or(|view| view.selection != chosen)
    {
        send(
            handle,
            &format!("{command}:model"),
            Command::SetModel { selection: chosen },
        )
        .await;
    }
    if let Some((permission, plan)) = mode(&payload["mode"], payload["planEnabled"].as_bool()) {
        if view.as_ref().is_none_or(|view| view.mode != permission) {
            send(
                handle,
                &format!("{command}:mode"),
                Command::SetMode { mode: permission },
            )
            .await;
        }
        if view.as_ref().is_none_or(|view| view.plan != plan) {
            send(
                handle,
                &format!("{command}:plan"),
                Command::SetPlan { enabled: plan },
            )
            .await;
        }
    }
    let running = phase == Phase::Running;
    let requested = payload["requestedDelivery"].as_str();
    let followup = live.followup();
    // 忙时的立即发送（startNow）是抢占（agents.md §4.1.1）：照常入队后立即提升（sendQueuedNow
    // 的同一条通道）——忙时以 `Submit` 中止当前回合（在跑的前台子代理据此转后台续跑而不是被
    // 取消），回合收尾先开提升的这条输入；空闲（旧回合在两条命令之间结束）时直接开。guide 与
    // 显式 queue 的语义不变。
    let preempt_now = running && requested == Some("startNow");
    let (delivery, admitted) = match requested {
        Some("guide") if running => (Delivery::Steer, "guide"),
        None if running && followup == Followup::Guide => (Delivery::Steer, "guide"),
        _ if running => (Delivery::Queue, if preempt_now { "startNow" } else { "queue" }),
        _ => (Delivery::Queue, "startNow"),
    };
    let requested = match requested {
        Some("guide") => "guide",
        Some("queue") => "queue",
        _ => "startNow",
    };
    let text = payload["text"].as_str().unwrap_or_default().to_owned();
    let refs = payload["attachments"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // 规范意图（原文 + 机器人来源 + 引用 + 插件来源）：模型文本按 Node `withConversationQuotes`
    // 注入，行上仍显示原文。没有意图时不发那条命令（普通输入不写这个键）。
    let source = payload.get("botGroupSource").filter(|value| value.is_object());
    let quotes = payload
        .get("conversationQuotes")
        .filter(|value| value.as_array().is_some_and(|items| !items.is_empty()));
    let input_source = payload.get("source").filter(|value| !value.is_null());
    let intent = conversation_intent::canonical(&text, command, source, quotes, input_source);
    let model_text = conversation_intent::model_text(&text, quotes, source);
    if intent.is_some() {
        // 先记意图再提交：消息落库时按开启本回合的命令取走（同一事务写进消息元数据）。
        send(
            handle,
            &format!("{command}:intent"),
            Command::RecordInputIntent {
                command: CommandId::new(command),
                intent: intent.clone().unwrap_or(Value::Null),
            },
        )
        .await;
    }
    // 附件：先解出内容（失败就拒绝这条命令，不静默丢内容），正文与图片一起提交。
    let submit = if refs.is_empty() {
        Command::Submit {
            text: model_text,
            attachments: Vec::new(),
            delivery,
        }
    } else {
        let workspace = view
            .as_ref()
            .map(|view| view.meta.workspace.clone())
            .unwrap_or_else(|| server.workspace(""));
        match attachment_blocks(&server.kernel, handle.id(), &workspace, &refs).await {
            Ok(blocks) => Command::SubmitContent {
                content: with_text(model_text, blocks),
                delivery,
            },
            Err((code, message)) => {
                return Ack::refused(command, Status::Rejected, code, message, revision);
            }
        }
    };
    // 分享导入的共享上下文：`context_refs` 带 `shared_context_import` 时，在提交这条用户输入之前
    // 把它附加为只给模型看的 Meta 消息（`pending`/`reserved` → `attached`），并同步投影状态。
    // 只在首次发送时到达；已附加/已丢弃或不存在的引用按 Node 的拒绝语义 fail-closed。
    if let Some(refs) = payload.get("context_refs").and_then(Value::as_array) {
        for reference in refs {
            if reference["kind"].as_str() != Some("shared_context_import") {
                continue;
            }
            let Some(context_id) = reference["context_id"]
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                return Ack::refused(
                    command,
                    Status::Rejected,
                    "fault.command.inputRejected",
                    "shared context reference is missing context_id",
                    revision,
                );
            };
            match server.kernel.shared_context_attach(handle.id(), context_id).await {
                Ok(Some(attach)) => {
                    let attached = send(
                        handle,
                        &format!("{command}:shared-context"),
                        Command::AttachSharedContext {
                            text: attach.markdown,
                            provenance: attach.provenance,
                        },
                    )
                    .await;
                    if let KernelAck::Rejected { reason } = attached {
                        return Ack::refused(
                            command,
                            Status::Rejected,
                            "fault.command.inputRejected",
                            reason,
                            revision,
                        );
                    }
                    if let Some(state) = attach.state
                        && let Ok(value) = serde_json::to_value(state)
                    {
                        live.set_shared_context_import(Some(value)).await;
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    let message = error.to_string();
                    let reason = if message.starts_with("fault.command.inputRejected") {
                        "fault.command.inputRejected"
                    } else {
                        "proto.internal"
                    };
                    return Ack::refused(command, Status::Rejected, reason, message, revision);
                }
            }
        }
    }
    live.remember_input(
        command,
        input_meta(envelope, payload, requested, admitted, intent, "sendText"),
    );
    let result = json!({"type": "inputAccepted", "delivery": admitted, "inputId": command});
    match send(handle, command, submit).await {
        KernelAck::Accepted { .. } => {
            if preempt_now {
                // 立即提升（sendQueuedNow 的同一条通道；队列项就是这条输入的命令 id）：忙时抢占
                // 当前回合、空闲时直接开。被拒只剩“项已被排水并开跑”一种实际可能——同样算立即生效。
                let promoted = send(
                    handle,
                    &format!("{command}:send-now"),
                    Command::SendQueuedNow {
                        item: CommandId::new(command),
                    },
                )
                .await;
                if let KernelAck::Rejected { reason } = &promoted {
                    tracing::info!(
                        event = "protocol.send_now.already_drained",
                        %reason,
                        "the promoted send-now input was no longer queued"
                    );
                }
            }
            Ack::accepted(command, revision, Some(result))
        }
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(command, revision, Some(result))),
        KernelAck::Rejected { reason } => Ack::refused(
            command,
            Status::Rejected,
            "guard.inputRejected",
            reason,
            revision,
        ),
    }
}

/// v4 的提问应答 → 内核的 `QuestionAnswer`（Node `v4AnswerToUserInputResponse` 的镜像）：
/// `action: accept` 的 `content` 带多题 `answers`/`annotations`；旧单题路径读 `content.answer`
/// 或 `freeText`。decline/cancel 都是“不回答”。
fn question_answer(answer: &Value, questions: &Value) -> QuestionAnswer {
    if matches!(answer["action"].as_str(), Some("decline" | "cancel")) {
        return QuestionAnswer::Declined;
    }
    let content = &answer["content"];
    let mut answers = std::collections::BTreeMap::new();
    if let Some(entries) = content["answers"].as_object() {
        for (question, value) in entries {
            if let Some(text) = value.as_str() {
                answers.insert(question.clone(), text.to_owned());
            }
        }
    }
    // 旧单题路径（V4UserInputDialog 的 freeText / 旧客户端的 content.answer）：落到第一题。
    if answers.is_empty()
        && let Some(text) = content["answer"]
            .as_str()
            .or_else(|| answer["freeText"].as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty())
        && let Some(question) = questions
            .as_array()
            .and_then(|list| list.first())
            .and_then(|question| question["question"].as_str())
    {
        answers.insert(question.to_owned(), text.to_owned());
    }
    let annotations: std::collections::BTreeMap<String, QuestionAnnotation> =
        serde_json::from_value(content["annotations"].clone()).unwrap_or_default();
    QuestionAnswer::Answered {
        answers,
        annotations,
        response: content["response"].as_str().map(str::to_owned),
        follow_up: content["followUp"].as_bool() == Some(true),
        afk_timeout_ms: content["afkTimeoutMs"].as_u64(),
    }
}

/// “总是允许”的记忆规则：判决链给了建议就用建议；没有时按 Node 的
/// `buildDefaultPermissionUpdates`（permission-suggestions.ts）造一条默认规则——工具名 + 输入里
/// 第一个 `command`/`url`/`file_path`/`path`/`pattern`。没有这条，非 Bash 工具（Write/Edit/
/// WebFetch…）选“始终允许”等于没点（规则集不会变，下一次还会问）。
fn remember_rules(tool: &str, input: &Value, suggestions: &[PermissionRule]) -> Vec<PermissionRule> {
    if !suggestions.is_empty() {
        return suggestions.to_vec();
    }
    let content = ["command", "url", "file_path", "path", "pattern"]
        .iter()
        .find_map(|key| {
            input
                .get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
        });
    vec![PermissionRule {
        tool: tool.to_owned(),
        content: content.map(str::to_owned),
    }]
}

/// v4 的计划审批应答 → 内核的 `PlanApprovalAnswer`（Node `v4AnswerToPlanApprovalResponse` 与
/// `planApprovalResponseToBrokerResult` 的镜像）：批准 = `content.answer == "approve"`（Host 的
/// Approve 选项）或 allowOnce；其余文字是“继续计划”的反馈；decline/cancel 是不批准。
/// `mode` 只作记录（修复线 F20：批准只关掉 plan，权限模式不变）。
fn plan_approval_answer(answer: &Value, mode: PermissionMode) -> PlanApprovalAnswer {
    if matches!(answer["action"].as_str(), Some("decline" | "cancel")) {
        return PlanApprovalAnswer::KeepPlanning { feedback: None };
    }
    if matches!(
        answer["optionId"].as_str(),
        Some("allowOnce" | "allowAlways")
    ) {
        return PlanApprovalAnswer::Approve { mode };
    }
    let content = &answer["content"];
    let text = content["answer"]
        .as_str()
        .or_else(|| {
            content["answers"]
                .as_object()
                .and_then(|answers| answers.values().find_map(Value::as_str))
        })
        .or_else(|| answer["freeText"].as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty());
    match text {
        Some(text) if text.eq_ignore_ascii_case("approve") => PlanApprovalAnswer::Approve { mode },
        Some(text) => PlanApprovalAnswer::KeepPlanning {
            feedback: Some(text.to_owned()),
        },
        None => PlanApprovalAnswer::KeepPlanning { feedback: None },
    }
}

async fn resolve(
    handle: &dyn SessionHandle,
    live: &crate::live::Live,
    envelope: &Envelope,
    revision: u64,
) -> Ack {
    let payload = &envelope.payload;
    let interaction = payload["interactionId"].as_str().unwrap_or_default();
    let answer = &payload["answer"];
    let option = answer["optionId"].as_str();
    let pending = handle.view().await.ok().and_then(|view| {
        view.pending
            .into_iter()
            .find(|(id, _)| id.as_str() == interaction)
            .map(|(_, request)| (request, view.mode))
    });
    let Some((request, session_mode)) = pending else {
        return Ack::refused(
            &envelope.command_id,
            Status::Noop,
            "proto.alreadyResolved",
            "the interaction is no longer pending",
            revision,
        );
    };
    let resolved = match &request {
        InteractionRequest::Permission {
            suggestions,
            tool,
            input,
            tool_use,
            ..
        } => {
            // “允许并切换模式”：先切会话模式，再放行这一次。
            // fullAccess → yolo（bypassPermissions）；allowAndSwitchGuarded → guarded（用户选“自主模式”）。
            let switch_mode = match option {
                Some("fullAccess") => Some(PermissionMode::BypassPermissions),
                Some("allowAndSwitchGuarded") => Some(PermissionMode::Guarded),
                _ => None,
            };
            if let Some(mode) = switch_mode {
                send(
                    handle,
                    &format!("{}:mode", envelope.command_id),
                    Command::SetMode { mode },
                )
                .await;
            }
            let answer = match option {
                Some("allowOnce" | "fullAccess" | "allowAndSwitchGuarded") => {
                    PermissionAnswer::Allow {
                        remember: Vec::new(),
                    }
                }
                Some("allowAlways") => PermissionAnswer::Allow {
                    remember: remember_rules(tool, input, suggestions),
                },
                _ => PermissionAnswer::Deny {
                    feedback: answer["freeText"]
                        .as_str()
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                        .map(str::to_owned),
                },
            };
            if let PermissionAnswer::Deny { .. } = &answer {
                live.deny(tool_use);
            }
            serde_json::to_value(answer).unwrap_or(Value::Null)
        }
        // AskUserQuestion：v4 的 action/content（Host 的 ElicitationDialog）映射回内核的回答形状。
        InteractionRequest::Question { questions, .. } => {
            serde_json::to_value(question_answer(answer, questions)).unwrap_or(Value::Null)
        }
        // ExitPlanMode：action=accept + content.answer=approve（或 allowOnce）为批准，其余文字为
        // “继续计划”的反馈。
        InteractionRequest::PlanApproval { .. } => {
            serde_json::to_value(plan_approval_answer(answer, session_mode))
                .unwrap_or(Value::Null)
        }
    };
    let command = Command::ResolveInteraction {
        interaction: InteractionId::new(interaction),
        answer: resolved,
    };
    // 与 Node 相同：ACK 不带 result（答案已经进了会话，投影随事件更新）。
    match send(handle, &envelope.command_id, command).await {
        KernelAck::Accepted { .. } => Ack::accepted(&envelope.command_id, revision, None),
        KernelAck::Duplicate => {
            inbox::duplicate(&Ack::accepted(&envelope.command_id, revision, None))
        }
        KernelAck::Rejected { reason } => Ack::refused(
            &envelope.command_id,
            Status::Noop,
            "proto.alreadyResolved",
            reason,
            revision,
        ),
    }
}

/// setFollowupMode（CAS）：跟进方式是协议保存的配置；裁决用会话 actor 的当前 revision（G1）。
async fn set_followup(
    server: &Server,
    handle: &dyn SessionHandle,
    live: &std::sync::Arc<nibi_kernel_protocol_core::sessions::Bridged<crate::live::Live>>,
    envelope: &Envelope,
) -> Ack {
    let command = envelope.command_id.as_str();
    let revision = match handle.view().await {
        Ok(view) => view.revision,
        Err(error) => {
            return Ack::refused(
                command,
                Status::Failed,
                "fault.command.sessionUnavailable",
                error.to_string(),
                0,
            );
        }
    };
    let Some(wanted) = envelope.payload["mode"].as_str().and_then(Followup::parse) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "unknown followup mode",
            revision,
        );
    };
    // Node 的 setFollowupMode 无条件执行（幂等 accepted），没有同值 noop。
    if let Some(stale) = cas_check_with_epoch(
        command,
        envelope.base_revision,
        envelope.base_log_epoch.as_deref(),
        revision,
        &live.sink.epoch(),
        false,
    ) {
        return stale;
    }
    if let Some(session) = &envelope.session_id {
        server
            .followups
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(SessionId::new(session), wanted);
    }
    // 增量在会话的泵任务里发（与内核事件的帧同一个顺序）。
    let sink = live.sink.clone();
    live.run(Box::pin(async move { sink.set_followup(wanted).await }));
    Ack::accepted(command, revision, None)
}

/// NIBI `switchModelConfig`：CAS 命令，扁平 provider/model/thought → `Command::SetModel`。
async fn switch_model_config(
    handle: &dyn SessionHandle,
    live: &crate::live::Live,
    envelope: &Envelope,
) -> Ack {
    let command = envelope.command_id.as_str();
    let view = match handle.view().await {
        Ok(view) => view,
        Err(error) => {
            return Ack::refused(
                command,
                Status::Failed,
                "fault.command.sessionUnavailable",
                error.to_string(),
                0,
            );
        }
    };
    let Some(chosen) = model_config_selection(&envelope.payload) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "switchModelConfig needs provider, model and thought",
            view.revision,
        );
    };
    if view.selection == chosen {
        return Ack::refused(
            command,
            Status::Noop,
            "config.unchanged",
            "the model is already set",
            view.revision,
        );
    }
    if let Some(stale) = cas_check_with_epoch(
        command,
        envelope.base_revision,
        envelope.base_log_epoch.as_deref(),
        view.revision,
        &live.epoch(),
        false,
    ) {
        return stale;
    }
    match send(handle, command, Command::SetModel { selection: chosen }).await {
        KernelAck::Accepted { .. } => Ack::accepted(command, view.revision, None),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(command, view.revision, None)),
        KernelAck::Rejected { reason } => Ack::refused(
            command,
            Status::Rejected,
            "guard.modelRejected",
            reason,
            view.revision,
        ),
    }
}

/// NIBI `switchCollaborationMode`：CAS 命令，mode → `Command::SetMode`（plan 是旧写法，开 plan）。
async fn switch_collaboration_mode(
    handle: &dyn SessionHandle,
    live: &crate::live::Live,
    envelope: &Envelope,
) -> Ack {
    let command = envelope.command_id.as_str();
    let view = match handle.view().await {
        Ok(view) => view,
        Err(error) => {
            return Ack::refused(
                command,
                Status::Failed,
                "fault.command.sessionUnavailable",
                error.to_string(),
                0,
            );
        }
    };
    let Some((permission, plan)) = mode(&envelope.payload["mode"], None) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "unknown collaboration mode",
            view.revision,
        );
    };
    // 与 Node 对拍：switchCollaborationMode 同值仍回 accepted（Node 无条件 setMode，
    // 没有同值 noop；同值 noop 只存在于 switchModelConfig）。
    if view.mode == permission && view.plan == plan {
        return Ack::accepted(command, view.revision, None);
    }
    if let Some(stale) = cas_check_with_epoch(
        command,
        envelope.base_revision,
        envelope.base_log_epoch.as_deref(),
        view.revision,
        &live.epoch(),
        false,
    ) {
        return stale;
    }
    if view.mode != permission {
        let mode_id = format!("{command}:mode");
        match send(handle, &mode_id, Command::SetMode { mode: permission }).await {
            KernelAck::Accepted { .. } | KernelAck::Duplicate => {}
            KernelAck::Rejected { reason } => {
                return Ack::refused(
                    command,
                    Status::Rejected,
                    "guard.modeRejected",
                    reason,
                    view.revision,
                );
            }
        }
    }
    if view.plan != plan {
        let plan_id = format!("{command}:plan");
        match send(handle, &plan_id, Command::SetPlan { enabled: plan }).await {
            KernelAck::Accepted { .. } | KernelAck::Duplicate => {}
            KernelAck::Rejected { reason } => {
                return Ack::refused(
                    command,
                    Status::Rejected,
                    "guard.planRejected",
                    reason,
                    view.revision,
                );
            }
        }
    }
    Ack::accepted(command, view.revision, None)
}

/// NIBI `compact`：非 CAS；idle 立即 / busy 由会话 actor 排队（kernel compaction 编排）。
async fn compact_session(handle: &dyn SessionHandle, envelope: &Envelope, revision: u64) -> Ack {
    let command = envelope.command_id.as_str();
    match send(handle, command, Command::Compact { instructions: None }).await {
        KernelAck::Accepted { .. } => Ack::accepted(command, revision, None),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(command, revision, None)),
        KernelAck::Rejected { reason } => Ack::refused(
            command,
            Status::Rejected,
            "fault.command.compactFailed",
            reason,
            revision,
        ),
    }
}

/// NIBI `renameSession`：非 CAS；标题来源由会话 actor 记为 custom。
async fn rename_session(handle: &dyn SessionHandle, envelope: &Envelope, revision: u64) -> Ack {
    let command = envelope.command_id.as_str();
    let Some(title) = envelope.payload["title"].as_str().map(str::to_owned) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "renameSession needs a title",
            revision,
        );
    };
    match send(handle, command, Command::Rename { title }).await {
        KernelAck::Accepted { .. } => Ack::accepted(command, revision, None),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(command, revision, None)),
        KernelAck::Rejected { reason } => Ack::refused(
            command,
            Status::Rejected,
            "fault.command.renameFailed",
            reason,
            revision,
        ),
    }
}

/// NIBI `cancelBackgroundWork`：workId（=runId/后台任务 id）→ `Command::StopTask`。
/// kernel 明确回"没取消任何东西"时按 NIBI 词表上行 rejected（§5.2.1 行 28）。
async fn cancel_background_work(
    server: &Server,
    handle: &dyn SessionHandle,
    envelope: &Envelope,
    revision: u64,
) -> Ack {
    let command = envelope.command_id.as_str();
    let Some(work) = envelope.payload["workId"].as_str().map(str::to_owned) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "cancelBackgroundWork needs a workId",
            revision,
        );
    };
    match send(handle, command, Command::StopTask { task: work.clone() }).await {
        KernelAck::Accepted { .. } => Ack::accepted(command, revision, None),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(command, revision, None)),
        KernelAck::Rejected { reason } => {
            // workId 也可能是一个 DWF run（Node 的 cancelBackgroundTask 同时管后台任务与 run）。
            if server.kernel.cancel_workflow_run(&work).await.is_ok() {
                return Ack::accepted(command, revision, None);
            }
            // 与 Node 对拍：明确"没取消任何东西"时是 failed（不是 rejected），
            // 码是 fault.command.backgroundWorkCancelRejected.<not_found|not_running|...>。
            let code = background_work_cancel_code(&reason);
            Ack::refused(
                command,
                Status::Failed,
                &format!("{BACKGROUND_WORK_CANCEL_REJECTED_FAULT_PREFIX}{code}"),
                reason,
                revision,
            )
        }
    }
}

/// retryTurn 的行解析结果：该轮的 user 消息（rewind 锚点）与原文（rewind 前解析）。
#[derive(Debug, PartialEq)]
struct RetryTarget {
    user_message: String,
    text: String,
    /// 原始输入的内容块：重发时保留图片等非文本块（附件回放）。
    content: Vec<ContentBlock>,
}

/// assistant 行 → 该轮 user 消息：视图里定位 assistant 消息，向前找最近的 user 消息。
/// Node 的守护（`guard.latestAssistantRetryOnly`）：只许重试最后一轮 assistant 回复——
/// 历史回复 retry 会回退 active branch，直接拒绝；合成消息（Attachment/System）跳过。
fn retry_target(messages: &[nibi_kernel_api::message::Message]) -> Result<RetryTarget, String> {
    // latest 守卫：最后一条消息必须是 assistant（有回复才能重试）。
    let position = messages
        .len()
        .checked_sub(1)
        .ok_or("the conversation is empty")?;
    if !matches!(
        messages[position],
        nibi_kernel_api::message::Message::Assistant(_)
    ) {
        return Err(
            "guard.latestAssistantRetryOnly: retryTurn only retries the latest assistant reply"
                .to_owned(),
        );
    }
    let user = messages[..position]
        .iter()
        .rev()
        .find(|message| matches!(message, nibi_kernel_api::message::Message::User(_)))
        .ok_or("no user input before the assistant reply")?;
    let nibi_kernel_api::message::Message::User(user_message) = user else {
        return Err("no user input before the assistant reply".to_owned());
    };
    let text = user_message
        .content
        .iter()
        .filter_map(|block| match block {
            nibi_kernel_api::message::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(
            "
",
        );
    // 只有图片、没有正文的消息也能重发（Node 允许 attachment-only 的输入）。
    let has_media = user_message
        .content
        .iter()
        .any(|block| !matches!(block, ContentBlock::Text { .. }));
    if text.is_empty() && !has_media {
        return Err("the original user input has no text to resend".to_owned());
    }
    Ok(RetryTarget {
        user_message: user_message.id.as_str().to_owned(),
        text,
        content: user_message.content.clone(),
    })
}

/// fork 出来的子会话不会自动打开，sessions-index 的实时行就缺这一条；从存储里读回它的
/// 摘要补发一次，Host 的任务列表和 fork 后的原地跳转立刻能看到（否则要等重启的快照）。
async fn publish_forked_session(
    server: &Server,
    live: &crate::live::Live,
    session: &str,
    workspace_root: Option<&str>,
) {
    if session.is_empty() {
        return;
    }
    // fork 到受管 worktree 时 child 的持久 workspace 是 worktree 根；按 child 自己的根查摘要，
    // 行仍发布到父会话的 sessions-index（Host 按项目 workspace 看这条 fork）。
    let filter = SessionFilter {
        workspace: server.workspace(workspace_root.unwrap_or_else(|| live.workspace_root())),
        limit: 200,
    };
    match server.kernel.workspace_sessions(filter).await {
        Ok(sessions) => {
            if let Some(found) = sessions
                .iter()
                .find(|entry| entry.summary.id.as_str() == session)
            {
                live.publish_stored_session(
                    session,
                    &found.summary.title,
                    found.summary.updated_at_ms,
                    found.last_reply.as_deref(),
                );
            }
        }
        Err(error) => tracing::warn!(session, %error, "reading the forked session summary failed"),
    }
}

/// NIBI `forkAssistant`：row-targeting CAS（revision+epoch）；稳定 assistant 行 → `Command::Fork`。
async fn fork_assistant(
    server: &Server,
    handle: &dyn SessionHandle,
    live: &crate::live::Live,
    envelope: &Envelope,
) -> Ack {
    let command = envelope.command_id.as_str();
    let view = match handle.view().await {
        Ok(view) => view,
        Err(error) => {
            return Ack::refused(
                command,
                Status::Failed,
                "fault.command.sessionUnavailable",
                error.to_string(),
                0,
            );
        }
    };
    let revision = view.revision;
    if let Some(stale) = cas_check_with_epoch(
        command,
        envelope.base_revision,
        envelope.base_log_epoch.as_deref(),
        revision,
        &live.epoch(),
        true,
    ) {
        return stale;
    }
    let Some(target) = target_row(&envelope.payload) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "forkAssistant needs a row target",
            revision,
        );
    };
    let Some(row) = live.row(target.row_id) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            format!("row {} does not exist", target.row_id),
            revision,
        );
    };
    let message = match row_message_id(&row, &target.entity) {
        Ok(message) => message,
        Err(reason) => {
            return Ack::refused(
                command,
                Status::Rejected,
                "proto.invalidPayload",
                reason,
                revision,
            );
        }
    };
    // 受管 worktree：child 留在同一 workspace，执行目录换成 targetCwd。Host 预分配
    // childSessionId；目录/根校验失败在 fork 之前拒绝，不留半个 child。
    let (child, cwd, worktree_creation) =
        match envelope.payload.get("targetCwd").filter(|value| !value.is_null()) {
            None => (None, None, None),
            Some(target) => {
                let Some(child_id) = target["childSessionId"].as_str().filter(|id| !id.is_empty())
                else {
                    return Ack::refused(
                        command,
                        Status::Rejected,
                        "proto.invalidPayload",
                        "targetCwd needs a childSessionId",
                        revision,
                    );
                };
                let Some(cwd_value) = target["cwd"].as_str().filter(|cwd| !cwd.is_empty()) else {
                    return Ack::refused(
                        command,
                        Status::Rejected,
                        "proto.invalidPayload",
                        "targetCwd needs a cwd",
                        revision,
                    );
                };
                let cwd = match trusted_session_cwd(
                    view.meta.workspace.root.as_str(),
                    Some(cwd_value),
                    target.get("worktreeCreation").filter(|value| !value.is_null()),
                ) {
                    Ok(cwd) => cwd,
                    Err((code, message)) => {
                        return Ack::refused(command, Status::Rejected, code, message, revision);
                    }
                };
                // Node 的 targetCwd.worktreeCreation 是必填事实；带了的必须形状正确，别把
                // 时间线标记静默丢掉。
                let worktree_creation = match target
                    .get("worktreeCreation")
                    .filter(|value| !value.is_null())
                {
                    Some(value) => match worktree_creation_of(value) {
                        Some(creation) => Some(creation),
                        None => {
                            return Ack::refused(
                                command,
                                Status::Rejected,
                                "proto.invalidPayload",
                                "targetCwd.worktreeCreation must be {path, sha, ref, output}",
                                revision,
                            );
                        }
                    },
                    None => None,
                };
                if server.bridge.get(&SessionId::new(child_id)).is_some() {
                    return Ack::refused(
                        command,
                        Status::Rejected,
                        "proto.invalidPayload",
                        format!("child session {child_id} already exists"),
                        revision,
                    );
                }
                tracing::info!(
                    event = "protocol.fork_assistant.target_cwd",
                    child = child_id,
                    cwd = cwd_value,
                    sha = target["worktreeCreation"]["sha"].as_str().unwrap_or_default(),
                    "forkAssistant places the child in a Host-managed worktree"
                );
                (Some(SessionId::new(child_id)), cwd, worktree_creation)
            }
        };
    let forked_workspace = cwd.as_ref().map(|cwd| cwd.as_str().to_owned());
    // worktree 事实交给父会话 actor；Fork 同批把它写进 child 的历史（Node 在 fork 分隔标记
    // 所在消息里追加 process part 的同一语义）。独立 command id，避免与 fork 命令重复。
    if let Some(creation) = worktree_creation {
        let setup = format!("{command}:worktree");
        if !matches!(
            send(
                handle,
                &setup,
                Command::SetWorktreeCreation { creation },
            )
            .await,
            KernelAck::Accepted { .. }
        ) {
            return Ack::refused(
                command,
                Status::Rejected,
                "fault.command.forkFailed",
                "the session refused its worktree creation fact",
                revision,
            );
        }
    }
    match send(
        handle,
        command,
        Command::Fork {
            at: Some(nibi_kernel_api::ids::MessageId::new(message)),
            child,
            cwd,
        },
    )
    .await
    {
        KernelAck::Accepted { result } => {
            let session = result.as_str().unwrap_or_default().to_owned();
            publish_forked_session(server, live, &session, forked_workspace.as_deref()).await;
            Ack::accepted(
                command,
                revision,
                Some(json!({"type": "forkAssistant", "sessionId": session})),
            )
        }
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(command, revision, None)),
        KernelAck::Rejected { reason } => Ack::refused(
            command,
            Status::Rejected,
            "fault.command.forkFailed",
            reason,
            revision,
        ),
    }
}

/// NIBI `retryTurn`：row-targeting CAS；rewind 截断该轮（user+assistant 一起切）后
/// 重发原 user 文本。原文在 rewind 之前解析（截断后拿不到）；running 中同样先 CAS——
/// 最后一轮 retry 允许打断在跑的回合（与 Node 的 preempt 等价的原子性由 kernel 的
/// actor 串行保证：Rewind 与 Submit 顺序进队列，中途失败也不丢原文）。
async fn retry_turn(
    handle: &dyn SessionHandle,
    live: &crate::live::Live,
    envelope: &Envelope,
) -> Ack {
    let command = envelope.command_id.as_str();
    let view = match handle.view().await {
        Ok(view) => view,
        Err(error) => {
            return Ack::refused(
                command,
                Status::Failed,
                "fault.command.sessionUnavailable",
                error.to_string(),
                0,
            );
        }
    };
    if let Some(stale) = cas_check_with_epoch(
        command,
        envelope.base_revision,
        envelope.base_log_epoch.as_deref(),
        view.revision,
        &live.epoch(),
        true,
    ) {
        return stale;
    }
    // target {rowId, entityId} 只是客户端的 UI 提示；latest 守卫保证只重试最后一轮。
    // 直接从 transcript 解析（不经投影行——rewind 后投影行可能还没重放）。
    let retry = match retry_target(&view.messages) {
        Ok(retry) => retry,
        Err(reason) => {
            let code = reason.split(':').next().unwrap_or_default().to_owned();
            let reason_code = if code.starts_with("guard.") {
                code
            } else {
                "proto.invalidPayload".to_owned()
            };
            return Ack::refused(
                command,
                Status::Rejected,
                &reason_code,
                reason,
                view.revision,
            );
        }
    };
    // 1) 截断：target 是该轮的 user 消息（kernel 语义：历史截到 target 之前）。
    match send(
        handle,
        &format!("{command}:rewind"),
        Command::Rewind {
            target: nibi_kernel_api::ids::MessageId::new(retry.user_message),
            scope: RewindScope::Conversation,
        },
    )
    .await
    {
        KernelAck::Accepted { .. } | KernelAck::Duplicate => {}
        KernelAck::Rejected { reason } => {
            return Ack::refused(
                command,
                Status::Rejected,
                "fault.command.retryFailed",
                reason,
                view.revision,
            );
        }
    }
    // 2) 重发原文（有图片时带原内容块）；idle 下 Queue 落成 startNow（与 sendText 的准入同判）。
    let submit = if retry
        .content
        .iter()
        .all(|block| matches!(block, ContentBlock::Text { .. }))
    {
        Command::Submit {
            text: retry.text,
            attachments: Vec::new(),
            delivery: Delivery::Queue,
        }
    } else {
        Command::SubmitContent {
            content: retry.content,
            delivery: Delivery::Queue,
        }
    };
    match send(handle, command, submit).await
    {
        KernelAck::Accepted { .. } => Ack::accepted(command, view.revision, None),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(command, view.revision, None)),
        KernelAck::Rejected { reason } => Ack::refused(
            command,
            Status::Rejected,
            "guard.inputRejected",
            reason,
            view.revision,
        ),
    }
}

/// NIBI 投影里的 `queueItemId` 是 `queue_<commandId>`（`projection::queue_state`）；内核的队列项
/// 按命令 ID 认。剥掉前缀再交给内核。
fn queue_command(queue_item_id: &str) -> CommandId {
    CommandId::new(
        queue_item_id
            .strip_prefix("queue_")
            .unwrap_or(queue_item_id),
    )
}

/// 队列项缺失时的拒绝码（与 Node 的 `V4CommandNoopError("queue.itemMissing")` 同义）。
fn queue_missing(envelope: &Envelope, revision: u64) -> Ack {
    Ack::refused(
        &envelope.command_id,
        Status::Noop,
        "queue.itemMissing",
        "the queue item is no longer queued",
        revision,
    )
}

/// 内核队列拒绝的 reason code 词表（`crate::...` 的内核侧常量逐字镜像）。
/// 内核把 code 放在 `reason` 的前缀（`guard.queueItemEditLocked: ...`），这里拆开上行。
const QUEUE_REASON_CODES: &[&str] = &[
    "queue.itemMissing",
    "guard.queueItemEditLocked",
    "guard.queueEditLockLost",
    "queue.editLockMissing",
    "guard.queueItemNotEditable",
    "guard.queueItemReserved",
    "guard.queuePromotionBusy",
];

fn queue_reason(reason: &str) -> (&str, &str) {
    match reason.split_once(": ") {
        Some((code, detail)) if QUEUE_REASON_CODES.contains(&code) => (code, detail),
        _ => ("fault.command.executionFailed", reason),
    }
}

/// 队列内核拒绝 → ACK：缺项是 noop；锁相关按 guard.* 拒绝；其余保留原 handler 的默认映射。
fn queue_refusal(
    envelope: &Envelope,
    revision: u64,
    reason: &str,
    default_status: Status,
    default_code: &str,
) -> Ack {
    let (code, detail) = queue_reason(reason);
    if code == "queue.itemMissing" {
        return queue_missing(envelope, revision);
    }
    let status = if code == "fault.command.executionFailed" {
        default_status
    } else {
        Status::Rejected
    };
    let code = if code == "fault.command.executionFailed" {
        default_code
    } else {
        code
    };
    Ack::refused(&envelope.command_id, status, code, detail, revision)
}

/// 队列 payload 的必填字符串（schema 已校验；处理器直接调用时同样 fail-closed）。
#[expect(
    clippy::result_large_err,
    reason = "private payload helper returns Ack directly for early return at call sites"
)]
fn payload_string<'a>(envelope: &'a Envelope, field: &str) -> Result<&'a str, Ack> {
    let revision = 0;
    envelope.payload[field]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            Ack::refused(
                &envelope.command_id,
                Status::Rejected,
                "proto.invalidPayload",
                format!("{} needs a {field}", envelope.kind),
                revision,
            )
        })
}

/// 可选字符串：缺省/null 是 None，类型不对或空串是 invalid payload。
#[expect(
    clippy::result_large_err,
    reason = "private payload helper returns Ack directly for early return at call sites"
)]
fn optional_payload_string(envelope: &Envelope, field: &str) -> Result<Option<String>, Ack> {
    match envelope.payload.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.is_empty() => Ok(Some(value.clone())),
        _ => Err(Ack::refused(
            &envelope.command_id,
            Status::Rejected,
            "proto.invalidPayload",
            format!("{} needs a non-empty {field}", envelope.kind),
            0,
        )),
    }
}

/// NIBI `lockQueueItemEdit`：给排队项加编辑锁（只允许 queued + 未加锁）。
async fn lock_queue_item_edit(handle: &dyn SessionHandle, envelope: &Envelope) -> Ack {
    let revision = handle.view().await.map(|view| view.revision).unwrap_or(0);
    let item = match payload_string(envelope, "queueItemId") {
        Ok(item) => item,
        Err(ack) => return ack,
    };
    let editor_id = match payload_string(envelope, "editorId") {
        Ok(editor) => editor.to_owned(),
        Err(ack) => return ack,
    };
    match send(
        handle,
        &envelope.command_id,
        Command::LockQueueItemEdit {
            item: queue_command(item),
            editor_id,
            client_id: envelope.client_id.clone(),
            input_origin: envelope.input_origin.clone(),
        },
    )
    .await
    {
        KernelAck::Accepted { .. } => Ack::accepted(&envelope.command_id, revision, None),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(&envelope.command_id, revision, None)),
        KernelAck::Rejected { reason } => queue_refusal(
            envelope,
            revision,
            &reason,
            Status::Rejected,
            "guard.queueItemEditLocked",
        ),
    }
}

/// NIBI `releaseQueueItemEdit`：释放编辑锁（任意端、任意状态；锁不存在是幂等成功）。
async fn release_queue_item_edit(handle: &dyn SessionHandle, envelope: &Envelope) -> Ack {
    let revision = handle.view().await.map(|view| view.revision).unwrap_or(0);
    let item = match payload_string(envelope, "queueItemId") {
        Ok(item) => item,
        Err(ack) => return ack,
    };
    match send(
        handle,
        &envelope.command_id,
        Command::ReleaseQueueItemEdit {
            item: queue_command(item),
        },
    )
    .await
    {
        KernelAck::Accepted { .. } => Ack::accepted(&envelope.command_id, revision, None),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(&envelope.command_id, revision, None)),
        KernelAck::Rejected { reason } => {
            tracing::warn!(event = "protocol.release_queue_item_edit.rejected", reason = %reason);
            Ack::accepted(&envelope.command_id, revision, None)
        }
    }
}

/// NIBI `editQueueItem`：同 id 原地更新正文；带 `editorId` 时校验编辑锁，成功后锁释放。
async fn edit_queue_item(handle: &dyn SessionHandle, live: &crate::live::Live, envelope: &Envelope) -> Ack {
    let revision = handle.view().await.map(|view| view.revision).unwrap_or(0);
    let item = match payload_string(envelope, "queueItemId") {
        Ok(item) => item,
        Err(ack) => return ack,
    };
    let Some(text) = envelope.payload["newText"].as_str() else {
        return Ack::refused(
            &envelope.command_id,
            Status::Rejected,
            "proto.invalidPayload",
            "editQueueItem needs a newText string",
            revision,
        );
    };
    let editor_id = match optional_payload_string(envelope, "editorId") {
        Ok(editor) => editor,
        Err(ack) => return ack,
    };
    match send(
        handle,
        &envelope.command_id,
        Command::EditQueued {
            item: queue_command(item),
            text: text.to_owned(),
            editor_id,
        },
    )
    .await
    {
        KernelAck::Accepted { .. } => {
            // 队列读的是输入事实里的原文：内核改的是队列项，投影必须同步同一份文本。
            live.edit_input_text(item, text);
            Ack::accepted(&envelope.command_id, revision, None)
        }
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(&envelope.command_id, revision, None)),
        KernelAck::Rejected { reason } => {
            let (code, _) = queue_reason(&reason);
            if code == "queue.itemMissing" {
                // 并发 drain/重复编辑的竞态：未命中只记 warn、按成功收口。
                tracing::warn!(event = "protocol.edit_queue_item.missed", reason = %reason);
                return Ack::accepted(&envelope.command_id, revision, None);
            }
            queue_refusal(
                envelope,
                revision,
                &reason,
                Status::Rejected,
                "guard.queueItemNotEditable",
            )
        }
    }
}

/// NIBI `deleteQueueItem`：移除排队项；未命中是 noop（并发 drain 的竞态）。
async fn delete_queue_item(handle: &dyn SessionHandle, envelope: &Envelope) -> Ack {
    let revision = handle.view().await.map(|view| view.revision).unwrap_or(0);
    let Some(item) = envelope.payload["queueItemId"].as_str() else {
        return Ack::refused(
            &envelope.command_id,
            Status::Rejected,
            "proto.invalidPayload",
            "deleteQueueItem needs a queueItemId",
            revision,
        );
    };
    match send(
        handle,
        &envelope.command_id,
        Command::DeleteQueued {
            item: queue_command(item),
        },
    )
    .await
    {
        KernelAck::Accepted { .. } => Ack::accepted(&envelope.command_id, revision, None),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(&envelope.command_id, revision, None)),
        KernelAck::Rejected { reason } => {
            let (code, detail) = queue_reason(&reason);
            if code.starts_with("guard.") {
                Ack::refused(&envelope.command_id, Status::Rejected, code, detail, revision)
            } else {
                queue_missing(envelope, revision)
            }
        }
    }
}

/// NIBI `reorderQueueItem`：`beforeQueueItemId = null` 移到队尾。
async fn reorder_queue_item(handle: &dyn SessionHandle, envelope: &Envelope) -> Ack {
    let revision = handle.view().await.map(|view| view.revision).unwrap_or(0);
    let Some(item) = envelope.payload["queueItemId"].as_str() else {
        return Ack::refused(
            &envelope.command_id,
            Status::Rejected,
            "proto.invalidPayload",
            "reorderQueueItem needs a queueItemId",
            revision,
        );
    };
    let before = envelope.payload["beforeQueueItemId"]
        .as_str()
        .map(queue_command);
    match send(
        handle,
        &envelope.command_id,
        Command::ReorderQueued {
            item: queue_command(item),
            before,
        },
    )
    .await
    {
        KernelAck::Accepted { .. } => Ack::accepted(&envelope.command_id, revision, None),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(&envelope.command_id, revision, None)),
        KernelAck::Rejected { reason } => {
            let (code, detail) = queue_reason(&reason);
            if code.starts_with("guard.") {
                return Ack::refused(&envelope.command_id, Status::Rejected, code, detail, revision);
            }
            // Node 的 reorderQueueItem 未命中同样只 warn、按成功收口。
            tracing::warn!(event = "protocol.reorder_queue_item.missed", reason = %reason);
            Ack::accepted(&envelope.command_id, revision, None)
        }
    }
}

/// NIBI `setAutoDrain`：开关自动排空；打开时内核自己会把空闲的队首开起来。
async fn set_auto_drain(handle: &dyn SessionHandle, envelope: &Envelope) -> Ack {
    let revision = handle.view().await.map(|view| view.revision).unwrap_or(0);
    let enabled = envelope.payload["autoDrain"].as_bool().unwrap_or(false);
    match send(
        handle,
        &envelope.command_id,
        Command::SetAutoDrain { enabled },
    )
    .await
    {
        KernelAck::Accepted { .. } => Ack::accepted(
            &envelope.command_id,
            revision,
            None,
        ),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(
            &envelope.command_id,
            revision,
            None,
        )),
        KernelAck::Rejected { reason } => Ack::refused(
            &envelope.command_id,
            Status::Rejected,
            "fault.command.autoDrainFailed",
            reason,
            revision,
        ),
    }
}

/// NIBI `sendQueuedNow`：把一项立刻发出（忙时先中止当前回合）。带 `modelSelection` 时先作用到会话。
async fn send_queued_now(handle: &dyn SessionHandle, envelope: &Envelope, revision: u64) -> Ack {
    let Some(item) = envelope.payload["queueItemId"].as_str() else {
        return Ack::refused(
            &envelope.command_id,
            Status::Rejected,
            "proto.invalidPayload",
            "sendQueuedNow needs a queueItemId",
            revision,
        );
    };
    if let Some(chosen) = selection(&envelope.payload["modelSelection"]) {
        let _ = send(
            handle,
            &format!("{}:model", envelope.command_id),
            Command::SetModel { selection: chosen },
        )
        .await;
    }
    match send(
        handle,
        &envelope.command_id,
        Command::SendQueuedNow {
            item: queue_command(item),
        },
    )
    .await
    {
        KernelAck::Accepted { .. } => Ack::accepted(
            &envelope.command_id,
            revision,
            None,
        ),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(
            &envelope.command_id,
            revision,
            None,
        )),
        // Node 的 sendQueuedNow 未命中抛无 reasonCode 的领域错误 → failed + executionFailed；
        // 加锁项是显式的产品拒绝（guard.queueItemEditLocked）。
        KernelAck::Rejected { reason } => {
            let (code, detail) = queue_reason(&reason);
            if code.starts_with("guard.") {
                return Ack::refused(&envelope.command_id, Status::Rejected, code, detail, revision);
            }
            Ack::refused(
                &envelope.command_id,
                Status::Failed,
                "fault.command.executionFailed",
                reason,
                revision,
            )
        }
    }
}

/// NIBI `createSelectionSideSession`：派生一个侧聊会话（复制整段对话，选择可覆盖），
/// 带 `firstInput` 时在**新会话**里提交首条输入。返回 `{type, sessionId}`。
async fn create_selection_side_session(
    server: &Server,
    handle: &dyn SessionHandle,
    envelope: &Envelope,
) -> Ack {
    let command = envelope.command_id.as_str();
    let revision = handle.view().await.map(|view| view.revision).unwrap_or(0);
    let first = &envelope.payload["firstInput"];
    // firstInput.modelSelection 是侧聊自己的选择（Node 的 createSelectionSideConversation 同义）；
    // 缺席时继承当前会话。
    let selection = selection(&first["modelSelection"]);
    let child = match send(
        handle,
        &format!("{command}:side"),
        Command::CreateSelectionSideSession {
            selection: selection.clone(),
        },
    )
    .await
    {
        KernelAck::Accepted { result } => match result["session"].as_str() {
            Some(session) => SessionId::new(session),
            None => {
                return Ack::refused(
                    command,
                    Status::Failed,
                    "fault.command.sideSessionFailed",
                    "the kernel returned no side session id",
                    revision,
                );
            }
        },
        KernelAck::Duplicate => {
            return inbox::duplicate(&Ack::accepted(command, revision, None));
        }
        KernelAck::Rejected { reason } => {
            return Ack::refused(
                command,
                Status::Rejected,
                "guard.sideSessionRejected",
                reason,
                revision,
            );
        }
    };
    if let Some(text) = first["text"].as_str() {
        match server.kernel.open_session(&child).await {
            Ok(child_handle) => {
                let submit = Command::Submit {
                    text: text.to_owned(),
                    attachments: Vec::new(),
                    delivery: Delivery::Queue,
                };
                if let KernelAck::Rejected { reason } =
                    send(child_handle.as_ref(), &format!("{command}:input"), submit).await
                {
                    tracing::warn!(
                        event = "protocol.side_session.first_input_rejected",
                        session = %child,
                        reason = %reason,
                        "the side session rejected the first input"
                    );
                }
            }
            Err(error) => {
                tracing::warn!(
                    event = "protocol.side_session.open_failed",
                    session = %child,
                    error = %error,
                    "the side session could not be opened for the first input"
                );
            }
        }
    }
    Ack::accepted(
        command,
        revision,
        Some(json!({"type": "createSelectionSideSession", "sessionId": child.as_str()})),
    )
}

/// NIBI `sendGoalCommand`：设置/替换目标。Node 把 `/goal`、`/target` 前缀与 `replace` 一并归一，
/// 然后按一次真实的人类输入提交（设置目标并开始推进）。plan 模式与目标互斥（Node 的
/// `guard.planGoalMutuallyExclusive`）。
async fn send_goal_command(handle: &dyn SessionHandle, envelope: &Envelope) -> Ack {
    let command = envelope.command_id.as_str();
    let view = match handle.view().await {
        Ok(view) => view,
        Err(error) => {
            return Ack::refused(
                command,
                Status::Failed,
                "fault.command.sessionUnavailable",
                error.to_string(),
                0,
            );
        }
    };
    if view.plan {
        return Ack::refused(
            command,
            Status::Rejected,
            "guard.planGoalMutuallyExclusive",
            "Plan and Goal cannot be active at the same time.",
            view.revision,
        );
    }
    let objective = goal_objective(envelope.payload["text"].as_str().unwrap_or_default());
    if objective.is_empty() {
        return Ack::refused(
            command,
            Status::Rejected,
            "fault.command.goalRejected.emptyObjective",
            "Usage: /goal <objective>",
            view.revision,
        );
    }
    // 与 sendText 同一条准入：先作用本次的模型与模式。
    if let Some(chosen) = selection(&envelope.payload["modelSelection"]) {
        let _ = send(
            handle,
            &format!("{command}:model"),
            Command::SetModel { selection: chosen },
        )
        .await;
    }
    if let Some((permission, plan)) = mode(&envelope.payload["mode"], envelope.payload["planEnabled"].as_bool())
        && (view.mode != permission || view.plan != plan)
    {
        let _ = send(
            handle,
            &format!("{command}:mode"),
            Command::SetMode { mode: permission },
        )
        .await;
        let _ = send(
            handle,
            &format!("{command}:plan"),
            Command::SetPlan { enabled: plan },
        )
        .await;
    }
    match send(
        handle,
        command,
        Command::Submit {
            text: format!("/goal {objective}"),
            attachments: Vec::new(),
            delivery: Delivery::Queue,
        },
    )
    .await
    {
        KernelAck::Accepted { .. } => Ack::accepted(
            command,
            view.revision,
            None,
        ),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(command, view.revision, None)),
        KernelAck::Rejected { reason } => Ack::refused(
            command,
            Status::Rejected,
            "guard.inputRejected",
            reason,
            view.revision,
        ),
    }
}

/// `/goal`、`/target` 前缀与开头的 `replace` 归一（Node 的 `parseGoalObjectiveFromCommandText`）。
fn goal_objective(text: &str) -> String {
    let trimmed = text.trim();
    let rest = match trimmed.get(..5).filter(|prefix| prefix.eq_ignore_ascii_case("/goal")) {
        Some(_) => &trimmed[5..],
        None => match trimmed.get(..7).filter(|prefix| prefix.eq_ignore_ascii_case("/target")) {
            Some(_) => &trimmed[7..],
            None => trimmed,
        },
    };
    let rest = rest.trim();
    match rest.get(..7).filter(|prefix| prefix.eq_ignore_ascii_case("replace")) {
        Some(_) if rest.len() == 7 || rest[7..].starts_with(char::is_whitespace) => rest[7..].trim(),
        _ => rest,
    }
    .to_owned()
}

/// NIBI `pauseGoal` / `resumeGoal`：暂停或恢复目标的续跑；没有目标时幂等成功。
async fn set_goal_paused(handle: &dyn SessionHandle, envelope: &Envelope, paused: bool) -> Ack {
    let command = envelope.command_id.as_str();
    let revision = handle.view().await.map(|view| view.revision).unwrap_or(0);
    match send(handle, command, Command::SetGoalPaused { paused }).await {
        KernelAck::Accepted { result } => Ack::accepted(
            command,
            revision,
            Some(json!({
                "type": if paused { "pauseGoal" } else { "resumeGoal" },
                "active": result["active"],
                "paused": result["paused"],
            })),
        ),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(command, revision, None)),
        KernelAck::Rejected { reason } => Ack::refused(
            command,
            Status::Rejected,
            "fault.command.goalRejected.persistenceFailed",
            reason,
            revision,
        ),
    }
}

/// NIBI `setAssistantFeedback`：给一条 assistantText 行点/取消赞踩。反馈落成前端记录
/// （`assistant_feedback`，key 是 assistant 消息 id），同时在活投影里更新那一行。
async fn set_assistant_feedback(
    server: &Server,
    handle: &dyn SessionHandle,
    live: &crate::live::Live,
    envelope: &Envelope,
) -> Ack {    let command = envelope.command_id.as_str();
    let revision = handle.view().await.map(|view| view.revision).unwrap_or(0);
    let Some(target) = target_row(&envelope.payload) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "setAssistantFeedback needs a row target",
            revision,
        );
    };
    let Some(row) = live.row(target.row_id) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            format!("row {} does not exist", target.row_id),
            revision,
        );
    };
    if row.get("kind").and_then(Value::as_str) != Some("assistantText")
        || row.get("entityId").and_then(Value::as_str) != Some(target.entity.as_str())
    {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "setAssistantFeedback targets an assistantText row",
            revision,
        );
    }
    let Some(message) = row.get("assistantResponseId").and_then(Value::as_str) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "the assistant row has no settled response id",
            revision,
        );
    };
    let feedback = match envelope.payload["feedback"].as_str() {
        Some("like") | Some("dislike") => {
            Some(envelope.payload["feedback"].as_str().unwrap_or_default().to_owned())
        }
        Some(other) => {
            return Ack::refused(
                command,
                Status::Rejected,
                "proto.invalidPayload",
                format!("unknown feedback {other}"),
                revision,
            );
        }
        // null = 取消反馈。
        None => None,
    };
    let record = nibi_kernel_api::store::FrontendRecord {
        kind: "assistant_feedback".to_owned(),
        key: message.to_owned(),
        data: json!({"feedback": feedback}),
    };
    if let Err(error) = server.kernel.put_session_record(handle.id(), record).await {
        return Ack::refused(
            command,
            Status::Failed,
            "fault.command.assistantFeedbackUnsupported",
            error.to_string(),
            revision,
        );
    }
    live.set_feedback(message, feedback).await;
    Ack::accepted(command, revision, None)
}

/// NIBI `snoozeInteractionAutoResolution`：永久暂停这条询问的自动结束。内核没有自动结束的倒计时
/// （`askUserQuestionAutoResolutionEnabled` 只记录偏好），所以这条命令在这里是幂等 noop——与 Node 在
/// "没有进行中的倒计时"时的行为一致。
/// `snoozeInteractionAutoResolution`：用户第一次操作这个问题，倒计时永久停止。
///
/// 与 Node 一样幂等成功：没有活动倒计时（已经 snoozed、不是 AskUserQuestion、交互已经不在了）
/// 也回 accepted，回执里 `snoozed` 说明这次是否真的改了状态。
async fn snooze_interaction_auto_resolution(
    live: &std::sync::Arc<nibi_kernel_protocol_core::sessions::Bridged<crate::live::Live>>,
    envelope: &Envelope,
    revision: u64,
) -> Ack {
    let interaction = envelope.payload["interactionId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let (done, finished) = tokio::sync::oneshot::channel();
    let bridged = live.clone();
    // 在会话的泵任务里改投影：与事件帧同序。
    live.run(std::boxed::Box::pin(async move {
        let snoozed = bridged.sink.snooze_auto_resolution(&interaction).await;
        let _ = done.send(snoozed);
    }));
    let snoozed = finished.await.unwrap_or(false);
    tracing::info!(
        event = "protocol.snooze_auto_resolution",
        interaction = %envelope.payload["interactionId"].as_str().unwrap_or_default(),
        snoozed,
        "auto resolution snoozed"
    );
    Ack::accepted(
        &envelope.command_id,
        revision,
        Some(json!({"snoozed": snoozed})),
    )
}

/// NIBI `applyFileRewind`：row-targeting CAS；只回退文件（`RewindScope::Code`），不动聊天。
async fn apply_file_rewind(
    handle: &dyn SessionHandle,
    live: &crate::live::Live,
    envelope: &Envelope,
) -> Ack {
    let command = envelope.command_id.as_str();
    let revision = match handle.view().await {
        Ok(view) => view.revision,
        Err(error) => {
            return Ack::refused(
                command,
                Status::Failed,
                "fault.command.sessionUnavailable",
                error.to_string(),
                0,
            );
        }
    };
    if let Some(stale) = cas_check_with_epoch(
        command,
        envelope.base_revision,
        envelope.base_log_epoch.as_deref(),
        revision,
        &live.epoch(),
        true,
    ) {
        return stale;
    }
    let Some(target) = target_row(&envelope.payload) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "applyFileRewind needs a row target",
            revision,
        );
    };
    // Host 的入口是轮头行（`resolveRowActionTarget`）：内核把同一行解析成这一轮的消息集合，
    // 按 checkpoint 的 prompt / assistant 精确回退，不连带撤掉后面的轮。
    let row_target = crate::row_target::Target {
        row_id: target.row_id,
        entity_id: target.entity.clone(),
    };
    let messages = match crate::row_target::rewind_message_ids(live, &row_target) {
        Ok(messages) => messages,
        Err(reason) => {
            return Ack::refused(command, Status::Rejected, &reason, reason.clone(), revision);
        }
    };
    let turn = live
        .row(row_target.row_id)
        .and_then(|row| row.get("turnId").and_then(Value::as_str).map(str::to_owned));
    // 先预览：不安全的文件一个都不写（Node 的 `buildWorkspaceFileRewindPlan` + `canApply`）。
    let preview = match handle.file_rewind_preview(&messages).await {
        Ok(preview) => preview,
        Err(error) => {
            return Ack::refused(
                command,
                Status::Rejected,
                "fault.command.fileRewindFailed",
                error.to_string(),
                revision,
            );
        }
    };
    let unsafe_response = "File rewind was not applied because at least one file is unsafe.";
    if !preview.can_apply {
        return Ack::accepted(
            command,
            revision,
            Some(json!({
                "type": "applyFileRewind",
                "applied": false,
                "preview": preview,
                "response": unsafe_response,
            })),
        );
    }
    let safe_files = preview.safe_files.len();
    match send(
        handle,
        command,
        Command::RestoreFiles {
            messages,
            turn: turn.map(nibi_kernel_api::ids::TurnId::new),
        },
    )
    .await
    {
        KernelAck::Accepted { .. } => {
            let noun = if safe_files == 1 { "file" } else { "files" };
            Ack::accepted(
                command,
                revision,
                Some(json!({
                    "type": "applyFileRewind",
                    "applied": true,
                    "preview": preview,
                    "response": format!("Rewound {safe_files} {noun} from summary checkpoints."),
                })),
            )
        }
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(command, revision, None)),
        // 预览之后文件又变了（或机器掉线）：如实回「没有应用」与原因，不冒充成功。
        KernelAck::Rejected { reason } => {
            let mut preview = preview;
            preview.can_apply = false;
            preview.unsafe_files.push(nibi_kernel_api::file_changes::RewindUnsafeFile {
                path: "workspace".to_owned(),
                reason: nibi_kernel_api::file_changes::RewindUnsafeReason::FileReadFailed,
                operation_count: 1,
                tool_names: Vec::new(),
                current_hash: None,
                expected_hash: None,
                message: Some(reason.clone()),
            });
            Ack::accepted(
                command,
                revision,
                Some(json!({
                    "type": "applyFileRewind",
                    "applied": false,
                    "preview": preview,
                    "response": reason,
                })),
            )
        }
    }
}

/// NIBI `editUserQuery`：换文本的 retryTurn。target 是 real user 行（entityId 即该
/// user 消息 id）→ `guard.latestQueryEditOnly` → rewind 截断该轮 → 重发 newText。
/// 附件与 newText 一起重发（图片 / PDF / 文本按内容块，其余留一行说明，见 `attachment_blocks`）。
/// 与 Node 的差异（记录在案）：
/// - workspaceMode=rewind 直接用 kernel `Rewind{scope: Both}`（文件+对话一次提交），
///   Node 的 preview/blocked UI 流（guard.workspaceRewind*）暂无对应 ACK 形状；
/// - conversationQuotes 与首次输入同样注入模型文本（行上仍显示原文）。
async fn edit_user_query(
    server: &Server,
    handle: &dyn SessionHandle,
    live: &crate::live::Live,
    envelope: &Envelope,
) -> Ack {
    let command = envelope.command_id.as_str();
    let view = match handle.view().await {
        Ok(view) => view,
        Err(error) => {
            return Ack::refused(
                command,
                Status::Failed,
                "fault.command.sessionUnavailable",
                error.to_string(),
                0,
            );
        }
    };
    if let Some(stale) = cas_check_with_epoch(
        command,
        envelope.base_revision,
        envelope.base_log_epoch.as_deref(),
        view.revision,
        &live.epoch(),
        true,
    ) {
        return stale;
    }
    let Some(target) = target_row(&envelope.payload) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "editUserQuery needs a row target",
            view.revision,
        );
    };
    let Some(row) = live.row(target.row_id) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            format!("row {} does not exist", target.row_id),
            view.revision,
        );
    };
    // user 行：kind=userInput、origin=realUser、entityId 即 user 消息 id。
    if row.get("kind").and_then(Value::as_str) != Some("userInput")
        || row.get("origin").and_then(Value::as_str) != Some("realUser")
        || row.get("entityId").and_then(Value::as_str) != Some(target.entity.as_str())
    {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "editUserQuery targets a real user query row",
            view.revision,
        );
    }
    // 附件随改写一起重发（Node 允许 attachment-only 的改写）。
    let refs = envelope.payload["attachments"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // 改写带的引用照常注入模型文本（与首次输入同一处 `withConversationQuotes`）。
    let quotes = envelope
        .payload
        .get("conversationQuotes")
        .filter(|quotes| quotes.as_array().is_some_and(|items| !items.is_empty()));
    let Some(new_text) = envelope.payload["newText"].as_str().map(str::to_owned) else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "editUserQuery needs newText",
            view.revision,
        );
    };
    if new_text.trim().is_empty() && refs.is_empty() {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.invalidPayload",
            "input must not be empty",
            view.revision,
        );
    }
    if let Err(reason) = edit_target_guard(&view.messages, &target.entity) {
        let code = reason.split(':').next().unwrap_or_default().to_owned();
        let reason_code = if code.starts_with("guard.") {
            code
        } else {
            "proto.invalidPayload".to_owned()
        };
        return Ack::refused(
            command,
            Status::Rejected,
            &reason_code,
            reason,
            view.revision,
        );
    }
    // 本次执行带的标准 Selection 先作用到会话（与 sendText 同判）。
    if let Some(chosen) = selection(&envelope.payload["modelSelection"])
        && view.selection != chosen
    {
        match send(
            handle,
            &format!("{command}:model"),
            Command::SetModel { selection: chosen },
        )
        .await
        {
            KernelAck::Accepted { .. } | KernelAck::Duplicate => {}
            KernelAck::Rejected { reason } => {
                return Ack::refused(
                    command,
                    Status::Rejected,
                    "guard.modelRejected",
                    reason,
                    view.revision,
                );
            }
        }
    }
    let scope = if envelope.payload["workspaceMode"].as_str() == Some("rewind") {
        RewindScope::Both
    } else {
        RewindScope::Conversation
    };
    match send(
        handle,
        &format!("{command}:rewind"),
        Command::Rewind {
            target: nibi_kernel_api::ids::MessageId::new(target.entity.clone()),
            scope,
        },
    )
    .await
    {
        KernelAck::Accepted { .. } | KernelAck::Duplicate => {}
        KernelAck::Rejected { reason } => {
            return Ack::refused(
                command,
                Status::Rejected,
                "fault.command.editFailed",
                reason,
                view.revision,
            );
        }
    }
    // 带附件时连同图片内容块重发（attachment-only 的改写也在这里落成同一条写路径）。
    // 行上仍是原文，模型拿注入后的文本。
    let model_text = conversation_intent::model_text(&new_text, quotes, None);
    let submit = if refs.is_empty() {
        Command::Submit {
            text: model_text,
            attachments: Vec::new(),
            delivery: Delivery::Queue,
        }
    } else {
        let blocks =
            match attachment_blocks(&server.kernel, handle.id(), &view.meta.workspace, &refs).await {
                Ok(blocks) => blocks,
                Err((code, message)) => {
                    return Ack::refused(command, Status::Rejected, code, message, view.revision);
                }
            };
        Command::SubmitContent {
            content: with_text(model_text, blocks),
            delivery: Delivery::Queue,
        }
    };
    match send(handle, command, submit).await {
        KernelAck::Accepted { .. } => Ack::accepted(
            command,
            view.revision,
            Some(json!({"type": "editUserQuery", "disposition": "rewind"})),
        ),
        KernelAck::Duplicate => inbox::duplicate(&Ack::accepted(command, view.revision, None)),
        KernelAck::Rejected { reason } => Ack::refused(
            command,
            Status::Rejected,
            "guard.inputRejected",
            reason,
            view.revision,
        ),
    }
}

/// NIBI `deleteSession`：存储软删除（migration 0023 的 `time_deleted`）。
///
/// Node 的 v4 执行面是「softDeleteSession → record.app.close → 注册表移除」；内核的
/// `delete_session` 对**打开着**的会话返回 Failed（actor 还会提交），所以这里先把 live 会话
/// 关掉（`close_session` 同一套收尾：SessionEnd hook、CUA session-closed、附件事务、桥表），
/// 再走软删。草稿（deferred，没有会话行）走这条路径才删得掉：以前直接调 `delete_session`
/// 必然失败，预热会话的清理因此被拒（`fault.command.deleteFailed`），草稿在内存里一直留到
/// 进程退出——2026-11-09 真机：点「新建任务」越点越多。
async fn delete_session(server: &Server, envelope: &Envelope, revision: u64) -> Ack {
    let command = envelope.command_id.as_str();
    let Some(session) = envelope.session_id.as_deref() else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.sessionRequired",
            "deleteSession needs a sessionId",
            revision,
        );
    };
    let session_id = SessionId::new(session);
    // 打开着就先关：draft 关掉即丢弃（不写会话行），真会话关掉后下一句软删。
    //
    // 正在跑的会话必须先中断：actor 的 `Close` 要等 busy 结束才退出（会话库的
    // `closing` 分支），不中断就让 close 等一整轮——Host 那边表现为删除一直失败/超时。
    // Node 的 `record.app.close()` 同样会中止当前回合。
    if let Some(live) = server.bridge.get(&session_id) {
        let _ = send(
            live.handle.as_ref(),
            &format!("{command}:stop"),
            Command::Interrupt,
        )
        .await;
    }
    if server.bridge.get(&session_id).is_some() {
        server
            .close_session(&json!({"sessionId": session}))
            .await;
    }
    // 没有订阅者时 Live 已经不在了（归档任务在设置页删除就是这样），但内核会话表里的 actor 还开着；
    // 只按 Live 关闭会让下面的 `delete_session` 一直以「The session is open in this window.」拒绝。
    if let Err(error) = server.kernel.close_open_session(&session_id).await {
        tracing::warn!(session = %session_id, %error, "could not close an open session before deleting it");
    }
    match server.kernel.delete_session(&session_id).await {
        Ok(()) => {
            // 列表行也要撤掉（Node `disposeSession({deleted:true})` 的 session.removed）：
            // 只软删存储不发这一帧，Host 的 tasks-index 会按旧的列表行把会话加回来。
            server.topics.remove(session);
            // bridge 的打开会话由 kernel 的 delete 处理（下次 open 同 id 会 NotFound）。
            // **ACK 不带 result**：Node 的 deleteSession handler 返回 undefined，Host 的
            // `commandResultSchema` 联合类型里也没有 deleteSession 这个分支。以前这里回
            // `{"type":"deleteSession"}`，Host 解 ACK 时 ZodError（No matching discriminator），
            // 归档管理的「删除」于是永远失败——命令其实已经执行了（2026-11-09 真机）。
            Ack::accepted(command, revision, None)
        }
        Err(error) => {
            let text = error.to_string();
            Ack::refused(
                command,
                Status::Rejected,
                "fault.command.deleteFailed",
                text,
                revision,
            )
        }
    }
}

/// DWF 命令的失败 ACK：引擎拒绝的 reasonCode 就是消息里的 fault 前缀，能力缺席时按 Node 的
/// `V4CapabilityUnsupportedError` 回 `fault.command.capabilityUnsupported`。
fn workflow_ack(command: &str, revision: u64, error: KernelError, capability: &str) -> Ack {
    match error {
        KernelError::Unsupported { .. } => Ack::refused(
            command,
            Status::Failed,
            "fault.command.capabilityUnsupported",
            format!("capability not supported by this session runtime: {capability}"),
            revision,
        ),
        KernelError::Failed { message } => {
            let (reason, detail) = match message.split_once(':') {
                Some((reason, detail)) => (reason.trim(), detail.trim()),
                None => (message.trim(), message.trim()),
            };
            Ack::refused(command, Status::Failed, reason, detail, revision)
        }
        other => Ack::refused(command, Status::Failed, "proto.internal", other.to_string(), revision),
    }
}

fn workflow_session<'a>(
    envelope: &'a Envelope,
    command: &str,
    name: &str,
    revision: u64,
) -> Result<&'a str, Box<Ack>> {
    envelope.session_id.as_deref().ok_or_else(|| {
        Box::new(Ack::refused(
            command,
            Status::Rejected,
            "proto.sessionRequired",
            format!("{name} needs a sessionId"),
            revision,
        ))
    })
}

/// NIBI `startSavedWorkflow`：中枢的「运行」直接请引擎启动一个已保存的工作流（不经模型轮）。
async fn start_saved_workflow(
    server: &Server,
    handle: Option<&dyn SessionHandle>,
    envelope: &Envelope,
    revision: u64,
) -> Ack {
    let command = envelope.command_id.as_str();
    let session = match workflow_session(envelope, command, "startSavedWorkflow", revision) {
        Ok(session) => session,
        Err(ack) => return *ack,
    };
    let request = nibi_kernel_api::workflow::WorkflowStart {
        name: envelope.payload["name"].as_str().unwrap_or_default().to_owned(),
        scope: envelope.payload["scope"].as_str().map(str::to_owned),
        args: envelope.payload.get("args").cloned().filter(|args| !args.is_null()),
    };
    match server
        .kernel
        .start_saved_workflow(&SessionId::new(session), request)
        .await
    {
        Ok(started) => {
            // GUI 直接启动也是「本会话在用工作流」：`onDemand` 在这里翻位（Node 同一条）。
            let _ = server
                .kernel
                .activate_dynamic_workflow(&SessionId::new(session))
                .await;
            // 启动轮（launch.md「The launch turn」）：用户在中枢里点的「运行」就是他的真实动作，
            // 以一条 controlOnly 的合成输入落进会话（模型直到通知到来才第一次听说这次 run）。
            // 失败只记日志不回滚——run 已在飞（Node 的同一条规矩）。
            let session_id = SessionId::new(session);
            if let Some((owner, turn)) =
                crate::workflow_settings_turn::launch_turn(&session_id, &started)
            {
                match handle {
                    Some(handle) => {
                        if let KernelAck::Rejected { reason } = send(handle, command, turn).await {
                            tracing::warn!(
                                event = "workflow.launch.turn.failed",
                                session = %owner.as_str(),
                                %reason,
                                "the launch turn could not be stored",
                            );
                        }
                    }
                    None => tracing::warn!(
                        event = "workflow.launch.turn.no_session",
                        session = %owner.as_str(),
                        "the launch turn had no open session to record in",
                    ),
                }
            }
            Ack::accepted(
                command,
                revision,
                Some(json!({
                    "type": "startSavedWorkflow",
                    "runId": started.run_id,
                    "toolCallId": started.tool_call_id,
                })),
            )
        }
        Err(error) => workflow_ack(command, revision, error, "startSavedWorkflow"),
    }
}

/// NIBI `resumeWorkflowRun`：`workId ≡ runId`，门（可恢复集）在引擎侧。
async fn resume_workflow_run(server: &Server, envelope: &Envelope, revision: u64) -> Ack {
    let command = envelope.command_id.as_str();
    let session = match workflow_session(envelope, command, "resumeWorkflowRun", revision) {
        Ok(session) => session,
        Err(ack) => return *ack,
    };
    let work = envelope.payload["workId"].as_str().unwrap_or_default();
    match server
        .kernel
        .resume_workflow_run(work, envelope.payload["name"].as_str())
        .await
    {
        Ok(_) => {
            // GUI 的 Resume 同样激活 `onDemand` 会话（Node 的 run-track 同一条）。
            let _ = server
                .kernel
                .activate_dynamic_workflow(&SessionId::new(session))
                .await;
            Ack::accepted(command, revision, None)
        }
        Err(error) => workflow_ack(command, revision, error, "resumeWorkflowRun"),
    }
}

/// NIBI `amendWorkflowRunSettings`：两项设置的三态（省略 = 沿用，`null` = 回默认，值 = 设定）。
async fn amend_workflow_run_settings(
    server: &Server,
    handle: Option<&dyn SessionHandle>,
    envelope: &Envelope,
    revision: u64,
) -> Ack {
    let command = envelope.command_id.as_str();
    let session = match workflow_session(envelope, command, "amendWorkflowRunSettings", revision) {
        Ok(session) => session,
        Err(ack) => return *ack,
    };
    let payload = &envelope.payload;
    let subagent_model = payload
        .get("subagentModel")
        .map(|value| value.as_str().map(str::to_owned));
    let max_concurrency = payload
        .get("maxConcurrency")
        .map(serde_json::Value::as_u64);
    let request = nibi_kernel_api::workflow::WorkflowAmend {
        run_id: payload["workId"].as_str().unwrap_or_default().to_owned(),
        subagent_model,
        max_concurrency,
    };
    let predecessor = request.run_id.clone();
    match server.kernel.amend_workflow_run(request).await {
        Ok(started) => {
            // GUI 的「配置」重跑同一条 run：`onDemand` 会话在这里激活。
            let _ = server
                .kernel
                .activate_dynamic_workflow(&SessionId::new(session))
                .await;
            // 设置轮（launch.md「The settings turn」）：成功后的 controlOnly 会话记录。失败只记
            // 日志不回滚——新 run 已在飞，撤回它反而制造孤儿（Node 的同一条规矩）。
            let session_id = SessionId::new(session);
            if let Some((owner, turn)) =
                crate::workflow_settings_turn::settings_turn(&session_id, &predecessor, &started)
            {
                match handle {
                    Some(handle) => {
                        if let KernelAck::Rejected { reason } = send(handle, command, turn).await {
                            tracing::warn!(
                                event = "workflow.settings.turn.failed",
                                session = %owner.as_str(),
                                %reason,
                                "the settings turn could not be stored",
                            );
                        }
                    }
                    None => tracing::warn!(
                        event = "workflow.settings.turn.no_session",
                        session = %owner.as_str(),
                        "the settings turn had no open session to record in",
                    ),
                }
            }
            let mut result = json!({
                "type": "amendWorkflowRunSettings",
                "runId": started.run_id,
                "toolCallId": started.tool_call_id,
            });
            if let Some(superseded) = started.superseded_run_id {
                result["supersededRunId"] = json!(superseded);
            }
            Ack::accepted(command, revision, Some(result))
        }
        Err(error) => workflow_ack(command, revision, error, "amendWorkflowRunSettings"),
    }
}

/// NIBI `discardSharedContext`：把还没附加（`pending`）的分享导入标成 `discarded`，
/// 并把新状态写进投影（快照的 `sharedContextImport`）。不是 pending 时按 Node 的
/// `fault.command.inputRejected` 拒绝。
async fn discard_shared_context(
    server: &Server,
    live: &crate::live::Live,
    envelope: &Envelope,
    revision: u64,
) -> Ack {
    let command = envelope.command_id.as_str();
    let Some(session) = envelope.session_id.as_deref() else {
        return Ack::refused(
            command,
            Status::Rejected,
            "proto.sessionRequired",
            "discardSharedContext needs a sessionId",
            revision,
        );
    };
    let context_id = envelope.payload["contextId"].as_str().unwrap_or_default();
    match server
        .kernel
        .discard_shared_context(&SessionId::new(session), context_id)
        .await
    {
        Ok(state) => {
            if let Some(state) = state
                && let Ok(value) = serde_json::to_value(state)
            {
                live.set_shared_context_import(Some(value)).await;
            }
            Ack::accepted(command, revision, None)
        }
        Err(nibi_kernel_api::session_api::KernelError::Unsupported { what }) => Ack::refused(
            command,
            Status::Failed,
            "proto.unsupportedCommand",
            what,
            revision,
        ),
        Err(error) => {
            let message = error.to_string();
            let reason = if message.starts_with("fault.command.inputRejected") {
                "fault.command.inputRejected"
            } else {
                "proto.internal"
            };
            Ack::refused(command, Status::Failed, reason, message, revision)
        }
    }
}

/// `v4/commands/query`：内存表，然后命令事实（G2）；都没有时 unknown。时钟探测带 `clock`。
pub async fn query(server: &Server, params: &Value) -> Result<Value, RpcError> {    let received = server.context.now();
    let mut results = Vec::new();
    for key in params["commands"].as_array().into_iter().flatten() {
        let session = key["sessionId"].as_str();
        let command = key["commandId"].as_str().unwrap_or_default();
        let known = server
            .remembered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&inbox::key(session, command))
            .cloned();
        let known = match (known, session) {
            (Some(ack), _) => Some(ack),
            (None, Some(session)) => server
                .kernel
                .session_records(&SessionId::new(session), inbox::COMMAND_FACT)
                .await
                .ok()
                .and_then(|records| inbox::find_fact(&records, command)),
            (None, None) => None,
        };
        results.push(json!({
            "key": {"sessionId": session, "commandId": command},
            "result": known.map_or(json!("unknown"), |ack| ack.to_value()),
        }));
    }
    let mut reply = json!({"results": results});
    if params["clock"] == true {
        reply["clock"] = json!({
            "instanceId": server.instance,
            "receivedAt": received,
            "sentAt": server.context.now(),
        });
    }
    Ok(reply)
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
