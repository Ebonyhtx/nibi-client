//! fork（`Command::Fork`，docs/specs/rust-cli/session-lifecycle.md §6.1；F75 起只有 `--fork-session` 用）：新会话行 + 复制活动分支。
//!
//! Node 的 message id 全库唯一，所以复制时换新 ID，并映射引用了消息 ID 的字段（工具结果的
//! assistant、压缩边界的摘要与保留段）；tool_use id 不变。文件不动，checkpoint 不复制。

use std::collections::HashMap;

use nibi_kernel_api::clock::Ids;
use nibi_kernel_api::env::EnvPath;
use nibi_kernel_api::ids::{CommandId, MessageId, OwnerEpoch, SessionId};
use nibi_kernel_api::message::{Message, SystemMessage, UserOrigin};
use nibi_kernel_api::session_api::Ack;
use nibi_kernel_api::store::{Fact, FactBatch, SessionKind, SessionMeta};
use serde_json::Value;

use crate::actor::{Actor, rejected};

/// Node `titleFromInput` 对空输入的标题。Node 在首条输入时才建会话行，所以原会话标题不会为空；本工程
/// 建会话时就有行，还没有人类输入时标题为空，取同一个缺省值。
const UNTITLED: &str = nibi_kernel_api::title::UNTITLED;

/// Node `buildForkedSessionInput` 的标题：`Fork of <原会话标题>`，原样拼接（2026-10-18 用户确认，
/// 取代 `/branch` 的 `<第一条输入> (Branch)`，docs/specs/rust-cli/session-lifecycle.md §6.1）。
pub(crate) fn fork_title(parent: &str) -> String {
    let parent = if parent.is_empty() { UNTITLED } else { parent };
    format!("Fork of {parent}")
}

/// 换新 ID 复制消息。续写时补的 assistant（session-lifecycle.md §6.3.1）不复制：新会话打开时按同一规则再补，随它的
/// 第一批提交落库（F70 的缺陷修复把它从复制里去掉；F77 起它落库时是只给模型看的记录）。
pub(crate) fn copy(messages: &[Message], ids: &dyn Ids) -> Vec<Message> {
    let persisted = || {
        messages.iter().filter(
            |message| !matches!(message, Message::Assistant(assistant) if assistant.is_resume_sentinel()),
        )
    };
    let map: HashMap<MessageId, MessageId> = persisted()
        .map(|m| (m.id().clone(), ids.message()))
        .collect();
    let mapped = |id: &MessageId| map.get(id).cloned().unwrap_or_else(|| id.clone());
    persisted()
        .map(|message| {
            let mut message = message.clone();
            match &mut message {
                Message::User(user) => {
                    user.id = mapped(&user.id);
                    if let UserOrigin::ToolResult { assistant } = &mut user.origin {
                        *assistant = mapped(assistant);
                    }
                }
                Message::Assistant(assistant) => assistant.id = mapped(&assistant.id),
                Message::Attachment(attachment) => attachment.id = mapped(&attachment.id),
                Message::System(SystemMessage::CompactBoundary(boundary)) => {
                    boundary.id = mapped(&boundary.id);
                    boundary.summary = mapped(&boundary.summary);
                    if let Some(preserved) = &mut boundary.preserved {
                        preserved.head = mapped(&preserved.head);
                        preserved.anchor = mapped(&preserved.anchor);
                        preserved.tail = mapped(&preserved.tail);
                    }
                }
                Message::System(SystemMessage::Interrupted { id }) => *id = mapped(id),
                Message::System(SystemMessage::SignedReasoningReset { id, after }) => {
                    *id = mapped(id);
                    *after = mapped(after);
                }
            }
            message
        })
        .collect()
}

impl Actor {
    pub(crate) async fn fork(
        &mut self,
        command: CommandId,
        at: Option<MessageId>,
        child: Option<SessionId>,
        cwd: Option<EnvPath>,
        worktree_creation: Option<nibi_kernel_api::session_api::WorktreeCreation>,
    ) -> Ack {
        if self.busy() {
            return rejected("a turn is running; fork after it finishes");
        }
        // Host 预分配的 child ID 不能被已有会话覆盖；先查存在性，失败早于复制与落库。
        if let Some(child) = &child
            && self.deps.store.load(child).await.is_ok()
        {
            return rejected(format!("child session {child} already exists"));
        }
        let end = match &at {
            Some(at) => match self.messages.iter().position(|m| m.id() == at) {
                Some(index) => index + 1,
                None => return rejected(format!("{at} is not in the conversation")),
            },
            None => self.messages.len(),
        };
        // 原会话标题的唯一来源是库里的会话行（Node 在 fork 时 `getSession`）：首条输入的标题由存储在
        // 提交时写入，内存里的 `meta.title` 可能还是空的，所以不用它。
        let parent_title = match self.deps.store.load(&self.meta.id).await {
            Ok(loaded) => loaded.meta.title,
            Err(error) => return rejected(error.to_string()),
        };
        let copied = copy(&self.messages[..end], self.deps.ids.as_ref());
        let id = child.unwrap_or_else(|| self.deps.ids.session());
        // fork 到受管 worktree：child 留在同一 environment，执行根换成 cwd；普通 fork 沿用父 workspace。
        let workspace = match cwd {
            Some(root) => nibi_kernel_api::env::WorkspaceRef {
                environment: self.meta.workspace.environment.clone(),
                root,
            },
            None => self.meta.workspace.clone(),
        };
        let meta = SessionMeta {
            id: id.clone(),
            kind: SessionKind::Fork,
            parent: Some(self.meta.id.clone()),
            workspace,
            title: fork_title(&parent_title),
            trace: self.meta.trace.clone(),
            created_at_ms: self.deps.clock.now_ms(),
        };
        let mut facts = vec![
            Fact::ModelSelected {
                selection: self.selection.clone(),
            },
            Fact::ExecutionChanged {
                state: self.execution,
            },
            // R09：fork 的子会话沿用父会话钉住的 system 输入（与父会话逐字相同的前缀）。
            self.prompt.fact(),
        ];
        facts.extend(
            copied
                .into_iter()
                .map(|message| Fact::MessageAppended { message }),
        );
        // 受管 worktree 的 child：创建结果随 fork 同批写成 timeline part（冷恢复与 Node
        // transcript hydration 都在 child 首轮轮顶显示 worktreeCreated）。
        if let Some(creation) = worktree_creation {
            facts.push(Fact::WorktreeCreation { creation });
        }
        let batch = FactBatch {
            owner_epoch: OwnerEpoch::LOCAL,
            command: Some(command),
            facts,
            turn: None,
        };
        // 会话行与首批事实一个事务写完（Node `commitForkBundle`）：批次失败时不留空 child 行
        // （那行会出现在 `/resume`、`-c` 与任务列表里，还挡住 Host 预分配 child id 的重试）。
        match self.deps.store.create_and_commit(meta, batch).await {
            Ok(_) => {
                // K6：fork 的子会话沿用父会话的 system 快照（对齐上游 `buildForkedPromptSnapshotEntry`），
                // 子会话第一次请求就能命中同一段缓存前缀；父会话没有快照时不写。
                if let Some(state) = self.prompt_snapshot.clone()
                    && let Err(error) = nibi_kernel_api::prompt_snapshot::save_prompt_snapshot(
                        self.deps.store.as_ref(),
                        &id,
                        &state,
                    )
                    .await
                {
                    tracing::warn!(%error, session = %id, "prompt snapshot fork copy failed");
                }
                Ack::Accepted {
                    result: Value::String(id.as_str().to_owned()),
                }
            }
            Err(error) => {
                tracing::warn!(%error, session = %id, "fork failed");
                rejected(error.to_string())
            }
        }
    }
}

#[cfg(test)]
#[path = "fork_tests.rs"]
mod tests;
