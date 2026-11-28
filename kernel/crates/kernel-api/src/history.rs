//! 活动历史：组装模型上下文时用的那一段消息（docs/specs/rust-cli/compact.md §5）。
//!
//! 历史只追加，压缩前的消息不删除。活动历史只有这一个定义，与 Node `compactActiveSessionMessages`
//! （node-store 冷读取）相同：
//!
//! 1. 从最后一个压缩边界开始，含边界本身；
//! 2. 边界带保留段时，在边界之前找 `head..=tail`，去掉 system 消息，assistant 的用量清零
//!    （Node `invalidateRuntimeTokenUsage` 相同），插在 `anchor`（摘要）之后；
//! 3. 冷读取的结果已是活动形状（保留段在边界之后），再套一次不变。

use std::borrow::Cow;

use crate::message::{CompactBoundary, ContentBlock, Message, SystemMessage};

/// 最后一个压缩边界的位置与内容。
pub fn last_boundary(history: &[Message]) -> Option<(usize, &CompactBoundary)> {
    history
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, message)| match message {
            Message::System(SystemMessage::CompactBoundary(boundary)) => Some((index, boundary)),
            _ => None,
        })
}

/// 保留段里的消息：assistant 的用量属于被替换的前缀，清零后不再作为 token 估算的锚点。
fn preserved_copy(message: &Message) -> Cow<'_, Message> {
    match message {
        Message::Assistant(assistant) if assistant.usage.is_some() => {
            let mut copy = assistant.clone();
            copy.usage = None;
            Cow::Owned(Message::Assistant(copy))
        }
        other => Cow::Borrowed(other),
    }
}

/// 活动历史。没有边界时就是全部历史。
pub fn active(history: &[Message]) -> Vec<Cow<'_, Message>> {
    let Some((start, boundary)) = last_boundary(history) else {
        return history.iter().map(Cow::Borrowed).collect();
    };
    let mut out: Vec<Cow<'_, Message>> = history[start..].iter().map(Cow::Borrowed).collect();
    let Some(segment) = &boundary.preserved else {
        return out;
    };
    let before = &history[..start];
    let find = |id: &crate::ids::MessageId| before.iter().position(|m| m.id() == id);
    let (Some(head), Some(tail)) = (find(&segment.head), find(&segment.tail)) else {
        // 冷读取：保留段已经接在摘要之后。
        return out;
    };
    if tail < head {
        return out;
    }
    let preserved: Vec<Cow<'_, Message>> = before[head..=tail]
        .iter()
        .filter(|message| !matches!(message, Message::System(_)))
        .map(preserved_copy)
        .collect();
    let insert = out
        .iter()
        .position(|message| message.id() == &segment.anchor)
        .map_or(1, |index| index + 1)
        .min(out.len());
    out.splice(insert..insert, preserved);
    out
}

/// 签名校验拒绝修复（docs/specs：上游 reasoning-signature-repair/01）。
///
/// 一次请求因 thinking 签名被拒（`ModelError::ThinkingSignatureRejected`）时，主循环把历史里的全部
/// 已签名/redacted 推理块剥掉重发一次。剥除直接改写内存历史：被剥的块不能再放回（放回后，它缺席期间
/// 生成的 thinking 也会失效），所以「这次剥、下个请求再发一遍再修」的循环比多剥一次更伤。落库是事实
/// 追加、改不动已写的 reasoning part，所以同时插一条
/// [`SystemMessage::SignedReasoningReset`] 标记落库；重启后的内存历史由
/// [`apply_signed_reasoning_resets`] 按标记把被拒块剥掉，请求才不会再撞一次 400。
pub fn strip_signed_reasoning(history: &mut [Message]) -> bool {
    let mut changed = false;
    for message in history.iter_mut() {
        let Message::Assistant(assistant) = message else {
            continue;
        };
        let kept: Vec<ContentBlock> = assistant
            .content
            .iter()
            .filter(|block| !is_signed_reasoning(block))
            .cloned()
            .collect();
        if kept.len() == assistant.content.len() {
            continue;
        }
        changed = true;
        assistant.content = kept;
        // 只有思考块、删光后空内容的回复会变成空 assistant：Anthropic 拒绝空 content 消息，
        // 补一个占位文本块保持消息边界（Node 的 "[Thinking removed]"）。
        if assistant.content.is_empty() {
            assistant.content = vec![ContentBlock::Text {
                text: "[Thinking removed]".to_owned(),
            }];
        }
    }
    changed
}

/// 冷恢复装配：按历史里的 `SignedReasoningReset` 标记把标记之前的已签名/redacted 推理块剥掉
/// （与修复那次发出的请求前缀一致）。取**最后一个**标记：它之后的签名块是修复之后生成的，必须保留。
pub fn apply_signed_reasoning_resets(history: &mut Vec<Message>) {
    let Some(marker) = history.iter().rposition(|message| {
        matches!(
            message,
            Message::System(SystemMessage::SignedReasoningReset { .. })
        )
    }) else {
        return;
    };
    strip_signed_reasoning(&mut history[..marker]);
}

fn is_signed_reasoning(block: &ContentBlock) -> bool {
    matches!(
        block,
        ContentBlock::Thinking {
            signature: Some(_),
            ..
        } | ContentBlock::RedactedThinking { .. }
    )
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
