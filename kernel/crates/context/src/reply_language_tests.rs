//! 回复语言公告的模板/转义/反解往返与追加判定（docs/i18n/agent-reply-language.md）。

use super::*;
use crate::reply_language;
use nibi_kernel_api::ids::MessageId;
use nibi_kernel_api::message::UserMessage;
use serde_json::json;

fn body(language: &str) -> String {
    nibi_kernel_base::reminder::wrap(&reply_language::build_language_reminder_body(language))
}

fn history_with(language: &str) -> Vec<Message> {
    vec![Message::Attachment(AttachmentMessage {
        id: MessageId::new("msg_test"),
        source: reply_language::SOURCE.to_owned(),
        text: body(language),
        data: json!({}),
    })]
}

fn user_message(text: &str) -> Message {
    Message::User(UserMessage {
        id: MessageId::new("msg_user"),
        content: vec![nibi_kernel_api::message::ContentBlock::Text {
            text: text.to_owned(),
        }],
        origin: nibi_kernel_api::message::UserOrigin::Human,
    })
}

#[test]
fn template_is_fixed_two_paragraphs_with_language_three_times() {
    let body = reply_language::build_language_reminder_body("Português (BR)");
    assert!(body.starts_with("# Language\nAlways respond in Português (BR)."));
    // 语言在正文里出现三次：标题行、Use 行、correctness 行。
    assert_eq!(body.matches("Português (BR)").count(), 3);
    assert_eq!(body.matches('\n').count(), 2);
    // 上游 `languageReminderBody` 的第二段逐字。
    assert!(body.contains(
        "Maintain full orthographic correctness for Português (BR), including all required \
         diacritical marks, accents, and special characters."
    ));
}

#[test]
fn reverse_parse_round_trips_escaped_language() {
    // 明文往返。
    assert_eq!(
        reply_language::language_of_reminder_body(&reply_language::build_language_reminder_body(
            "Deutsch"
        )),
        Some("Deutsch".to_owned())
    );
    // 控制字符与 U+2028/2029 转数字实体后仍是同一条正文（引号不转）。
    let tricky = "a&b<c>d\"e\u{7f}f\u{9f}g\u{2028}h\u{2029}i";
    let body = reply_language::build_language_reminder_body(tricky);
    assert!(body.contains("a&amp;b"));
    assert!(body.contains("&lt;c&gt;d"));
    assert!(body.contains("e&#127;f"));
    assert!(body.contains("f&#159;g"));
    assert!(body.contains("g&#8232;h"));
    assert!(body.contains("h&#8233;i"));
    // 引号不转义。
    assert!(body.contains("d\"e"));
    assert_eq!(
        reply_language::language_of_reminder_body(&body),
        Some(reply_language::escape_language(tricky))
    );
}

#[test]
fn reverse_parse_rejects_foreign_bodies() {
    // 清除公告不是正文。
    assert_eq!(
        reply_language::language_of_reminder_body(reply_language::LANGUAGE_CLEARED_REMINDER),
        None
    );
    // 空正文、长度差不是 3 的倍数、语言长度为 0 都不反解。
    assert_eq!(reply_language::language_of_reminder_body(""), None);
    let tampered = reply_language::build_language_reminder_body("Deutsch") + "!";
    assert_eq!(reply_language::language_of_reminder_body(&tampered), None);
}

#[test]
fn first_announcement_appends_and_same_value_does_not() {
    let history = vec![user_message("hi")];
    let found = reply_language::announce(&history, Some("Deutsch"));
    assert!(found.is_some());
    // 同值不重复追加。
    let announced = history_with("Deutsch");
    assert!(reply_language::announce(&announced, Some("Deutsch")).is_none());
    // 值变化才追加。
    assert!(reply_language::announce(&announced, Some("Français")).is_some());
}

#[test]
fn null_clears_only_when_last_announcement_is_a_language() {
    // 最近一条是语言公告：宣告一次清除。
    let announced = history_with("Deutsch");
    let found = reply_language::announce(&announced, None).unwrap();
    assert_eq!(found.0, reply_language::LANGUAGE_CLEARED_REMINDER);
    // 已是清除公告：不再追加。
    let cleared = vec![Message::Attachment(AttachmentMessage {
        id: MessageId::new("msg_cleared"),
        source: reply_language::SOURCE.to_owned(),
        text: nibi_kernel_base::reminder::wrap(reply_language::LANGUAGE_CLEARED_REMINDER),
        data: json!({}),
    })];
    assert!(reply_language::announce(&cleared, None).is_none());
    // 从未公告过：不发清除。
    assert!(reply_language::announce(&[user_message("hi")], None).is_none());
}

#[test]
fn compaction_restatement_restates_value_but_not_cleared() {
    // 保留段没有同类公告：重述 compact 前最近一次的语言正文（原文照抄）。
    let pre = history_with("Deutsch");
    let latest = reply_language::latest_attachment(&pre).unwrap();
    assert!(!reply_language::latest_is_cleared(latest));

    // 最近一次是清除公告时不重述。
    let cleared = vec![Message::Attachment(AttachmentMessage {
        id: MessageId::new("msg_cleared"),
        source: reply_language::SOURCE.to_owned(),
        text: nibi_kernel_base::reminder::wrap(reply_language::LANGUAGE_CLEARED_REMINDER),
        data: json!({}),
    })];
    let latest = reply_language::latest_attachment(&cleared).unwrap();
    assert!(reply_language::latest_is_cleared(latest));

    // 没有公告时没有可重述的对象。
    assert!(reply_language::latest_attachment(&[user_message("hi")]).is_none());
}
