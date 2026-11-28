use crate::ids::MessageId;
use crate::message::{
    AssistantMessage, CompactBoundary, CompactTrigger, ContentBlock, Message, PreservedSegment,
    SystemMessage, Usage, UserMessage, UserOrigin,
};

use super::active;

fn user(id: &str, origin: UserOrigin) -> Message {
    Message::User(UserMessage {
        id: MessageId::new(id),
        content: vec![ContentBlock::Text {
            text: id.to_owned(),
        }],
        origin,
    })
}

fn assistant(id: &str) -> Message {
    Message::Assistant(AssistantMessage {
        id: MessageId::new(id),
        content: vec![ContentBlock::Text {
            text: id.to_owned(),
        }],
        model: "m".to_owned(),
        stop_reason: None,
        usage: Some(Usage {
            input_tokens: 10,
            ..Usage::default()
        }),
    })
}

fn boundary(id: &str, preserved: Option<(&str, &str, &str)>) -> Message {
    Message::System(SystemMessage::CompactBoundary(CompactBoundary {
        id: MessageId::new(id),
        trigger: CompactTrigger::Manual,
        pre_tokens: 100,
        summary: MessageId::new("s"),
        preserved: preserved.map(|(head, anchor, tail)| PreservedSegment {
            head: MessageId::new(head),
            anchor: MessageId::new(anchor),
            tail: MessageId::new(tail),
        }),
        discovered_tools: Vec::new(),
    }))
}

fn ids(messages: &[std::borrow::Cow<'_, Message>]) -> Vec<String> {
    messages
        .iter()
        .map(|m| m.id().as_str().to_owned())
        .collect()
}

#[test]
fn without_a_boundary_the_whole_history_is_active() {
    let history = vec![user("u1", UserOrigin::Human), assistant("a1")];
    assert_eq!(ids(&active(&history)), ["u1", "a1"]);
}

#[test]
fn starts_at_the_last_boundary() {
    let history = vec![
        user("u1", UserOrigin::Human),
        assistant("a1"),
        boundary("b1", None),
        user("s", UserOrigin::CompactSummary),
        user("u2", UserOrigin::Human),
        boundary("b2", None),
        user("s2", UserOrigin::CompactSummary),
    ];
    assert_eq!(ids(&active(&history)), ["b2", "s2"]);
}

#[test]
fn relinks_the_preserved_tail_after_the_summary_with_cleared_usage() {
    let history = vec![
        user("u1", UserOrigin::Human),
        assistant("a1"),
        assistant("a2"),
        user(
            "r2",
            UserOrigin::ToolResult {
                assistant: MessageId::new("a2"),
            },
        ),
        boundary("b", Some(("a2", "s", "r2"))),
        user("s", UserOrigin::CompactSummary),
        user(
            "att",
            UserOrigin::Meta {
                source: "file".to_owned(),
                origin_meta: None,
            },
        ),
    ];
    let view = active(&history);
    assert_eq!(ids(&view), ["b", "s", "a2", "r2", "att"]);
    match view[2].as_ref() {
        Message::Assistant(assistant) => assert_eq!(assistant.usage, None),
        other => panic!("{other:?}"),
    }
}

#[test]
fn cold_loaded_shape_is_unchanged() {
    let history = vec![
        boundary("b", Some(("a2", "s", "r2"))),
        user("s", UserOrigin::CompactSummary),
        assistant("a2"),
        user(
            "r2",
            UserOrigin::ToolResult {
                assistant: MessageId::new("a2"),
            },
        ),
    ];
    assert_eq!(ids(&active(&history)), ["b", "s", "a2", "r2"]);
}

fn thinking(id: &str, text: &str, signature: Option<&str>) -> Message {
    Message::Assistant(AssistantMessage {
        id: MessageId::new(id),
        content: vec![
            ContentBlock::Thinking {
                thinking: text.to_owned(),
                signature: signature.map(str::to_owned),
            },
            ContentBlock::Text {
                text: "answer".to_owned(),
            },
        ],
        model: "m".to_owned(),
        stop_reason: None,
        usage: None,
    })
}

fn reset(id: &str, after: &str) -> Message {
    Message::System(SystemMessage::SignedReasoningReset {
        id: MessageId::new(id),
        after: MessageId::new(after),
    })
}

#[test]
fn strip_removes_signed_and_redacted_blocks_only() {
    let mut history = vec![
        user("u1", UserOrigin::Human),
        Message::Assistant(AssistantMessage {
            id: MessageId::new("a1"),
            content: vec![
                ContentBlock::Thinking {
                    thinking: "signed".to_owned(),
                    signature: Some("sig".to_owned()),
                },
                ContentBlock::RedactedThinking {
                    data: "redacted".to_owned(),
                },
                ContentBlock::Thinking {
                    thinking: "unsigned".to_owned(),
                    signature: None,
                },
                ContentBlock::Text {
                    text: "answer".to_owned(),
                },
            ],
            model: "m".to_owned(),
            stop_reason: None,
            usage: None,
        }),
    ];
    assert!(super::strip_signed_reasoning(&mut history));
    let Message::Assistant(assistant) = &history[1] else {
        panic!("assistant expected");
    };
    assert_eq!(
        assistant.content,
        vec![
            ContentBlock::Thinking {
                thinking: "unsigned".to_owned(),
                signature: None,
            },
            ContentBlock::Text {
                text: "answer".to_owned(),
            },
        ]
    );
}

#[test]
fn strip_keeps_unsigned_history_unchanged() {
    let mut history = vec![user("u1", UserOrigin::Human), thinking("a1", "thinking", None)];
    assert!(!super::strip_signed_reasoning(&mut history));
}

#[test]
fn strip_replaces_reasoning_only_assistant_with_placeholder() {
    let mut history = vec![
        user("u1", UserOrigin::Human),
        Message::Assistant(AssistantMessage {
            id: MessageId::new("a1"),
            content: vec![ContentBlock::Thinking {
                thinking: "signed".to_owned(),
                signature: Some("sig".to_owned()),
            }],
            model: "m".to_owned(),
            stop_reason: None,
            usage: None,
        }),
    ];
    assert!(super::strip_signed_reasoning(&mut history));
    let Message::Assistant(assistant) = &history[1] else {
        panic!("assistant expected");
    };
    assert_eq!(
        assistant.content,
        vec![ContentBlock::Text {
            text: "[Thinking removed]".to_owned(),
        }]
    );
}

#[test]
fn resets_strip_only_blocks_before_the_last_marker() {
    let mut history = vec![
        user("u1", UserOrigin::Human),
        thinking("a1", "old", Some("sig_1")),
        reset("r1", "a1"),
        user("u2", UserOrigin::Human),
        thinking("a2", "fresh", Some("sig_2")),
    ];
    super::apply_signed_reasoning_resets(&mut history);
    let contents: Vec<&Vec<ContentBlock>> = history[1..4]
        .iter()
        .filter_map(|message| match message {
            Message::Assistant(assistant) => Some(&assistant.content),
            _ => None,
        })
        .collect();
    // 标记之前的签名块剥掉（正文保留）；标记之后的签名块是修复后生成的，必须保留。
    assert_eq!(
        contents[0],
        &vec![ContentBlock::Text {
            text: "answer".to_owned(),
        }]
    );
    let Message::Assistant(fresh) = &history[4] else {
        panic!("assistant expected");
    };
    assert_eq!(
        fresh.content,
        vec![
            ContentBlock::Thinking {
                thinking: "fresh".to_owned(),
                signature: Some("sig_2".to_owned()),
            },
            ContentBlock::Text {
                text: "answer".to_owned(),
            },
        ]
    );
}
