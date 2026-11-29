//! 回复语言 attachment（`language`）：主线程收集当步 attachment 时向 Host 读当前设置。
//!
//! 语言不进 system prompt，只以输入附件公告、值变化才追加；`None`（没有设置）且最近一条公告是
//! 某个语言时追加一次清除公告；读取失败（超时、断连、取消）跳过——结果未知，绝不当清除，
//! 否则下次读到同一语言会再公告一次（docs/i18n/agent-reply-language.md）。
//!
//! 转义与模板逐字对齐上游 core 的 `runtime-reminders.ts`：正文模板固定两段、语言在正文里出现
//! 三次，反解靠长度差重建比对；附件 data 只有来源名，不另存语言。

use nibi_kernel_api::message::{AttachmentMessage, Message};
use serde_json::{Value, json};

use crate::render::attachments;

pub(crate) const SOURCE: &str = "language";

/// 一次回复语言读取的结果：`Value` 是 Host 的当前设置（内层 `None` = 未设置）；
/// `Skip` 是不读或读取失败——收集方跳过本次公告，绝不当未设置。
pub(crate) enum ReplyLanguageRead {
    Skip,
    Value(Option<String>),
}

/// 回复语言设置被清空时的清除公告；与 output style 的重置同一形态。
pub const LANGUAGE_CLEARED_REMINDER: &str =
    "The language preference was cleared. Match the user's language.";

const LANGUAGE_REMINDER_HEAD: &str = "# Language\nAlways respond in ";

/// 回复语言公告正文；`language` 是用户在设置里输入的原文。插入前转义：用户输入不能破坏
/// `<system-reminder>` 标签，也不能换行插入额外的段落。
pub fn build_language_reminder_body(language: &str) -> String {
    language_reminder_body(&escape_language(language))
}

/// 由公告正文找回（已转义的）语言。语言在正文里出现三次，模板其余部分固定，所以能由长度反推；
/// 再用它重建正文，逐字相等才算。不是公告正文时返回 `None`（清除公告同样不是正文）。
pub fn language_of_reminder_body(body: &str) -> Option<String> {
    let empty = language_reminder_body("");
    let body_len = body.chars().count();
    let empty_len = empty.chars().count();
    let (head_len, head) = (LANGUAGE_REMINDER_HEAD.chars().count(), LANGUAGE_REMINDER_HEAD);
    if body_len < empty_len || (body_len - empty_len) % 3 != 0 {
        return None;
    }
    let language_length = (body_len - empty_len) / 3;
    if language_length == 0 {
        return None;
    }
    if !body.starts_with(head) {
        return None;
    }
    let start = head_len;
    let language: String = body.chars().skip(start).take(language_length).collect();
    (language_reminder_body(&language) == body).then_some(language)
}

// & < > 转命名实体，控制字符（\p{Cc} 即 U+0000–U+001F、U+007F–U+009F）与 U+2028/2029 转数字实体；引号不转。
pub fn escape_language(language: &str) -> String {
    let mut out = String::with_capacity(language.len());
    for character in language.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if is_control_or_separator(c) => out.push_str(&format!("&#{};", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// `\p{Cc}`（U+0000–U+001F、U+007F–U+009F）与 U+2028/2029。
fn is_control_or_separator(character: char) -> bool {
    let code = character as u32;
    matches!(code, 0x00..=0x1f | 0x7f..=0x9f | 0x2028 | 0x2029)
}

fn language_reminder_body(language: &str) -> String {
    format!(
        "{LANGUAGE_REMINDER_HEAD}{language}. Use {language} for all explanations, comments, and \
         communications with the user. Technical terms and code identifiers should remain in their \
         original form.\nMaintain full orthographic correctness for {language}, including all \
         required diacritical marks, accents, and special characters. Never substitute accented \
         characters with their ASCII equivalents (e.g., never write \"nao\" for \"não\", \"fur\" \
         for \"für\", or \"loeschen\" for \"löschen\")."
    )
}

/// 历史里最近一次回复语言公告的（已转义的）语言；没有公告或最近一次是清除时为 `None`。
/// 上游生产消费是标题生成（`latestAnnouncedLanguage`）；NIBI 的标题模型尚未接线，先作为公开读面提供。
pub fn latest_announced_language(history: &[Message]) -> Option<String> {
    let latest = attachments(history, SOURCE).next_back()?;
    language_of_reminder_body(nibi_kernel_base::reminder::unwrap(&latest.text))
}

/// 历史里最近一条回复语言 attachment（压缩重述用：看全部历史，不只边界窗口）。
pub(crate) fn latest_attachment(history: &[Message]) -> Option<&AttachmentMessage> {
    attachments(history, SOURCE).next_back()
}

/// 这一步的回复语言 attachment：`(text, data)`，text 未包 `<system-reminder>`。
///
/// 与最近一次公告（`history` 是最近一次压缩边界之后的部分）比较，值变化才追加；
/// `None`（没有设置）且最近一次公告的是某个语言时宣告一次清除。读取失败由调用方跳过
/// （`current` 为 `None` 只表示「没有设置」，`Err` 在收集点先行消化）。
pub(crate) fn announce(history: &[Message], current: Option<&str>) -> Option<(String, Value)> {
    let latest = attachments(history, SOURCE)
        .next_back()
        .map(|attachment| nibi_kernel_base::reminder::unwrap(&attachment.text));
    let language = match current {
        Some(current) => build_language_reminder_body(current),
        None if latest.is_some() => LANGUAGE_CLEARED_REMINDER.to_owned(),
        // 没有公告或已清除时不发。
        None => return None,
    };
    if language.as_str() == latest.as_deref().unwrap_or_default() {
        return None;
    }
    Some((language, json!({})))
}

/// 最近一次公告是否已是清除公告（压缩重述用：清除公告不重述）。
pub(crate) fn latest_is_cleared(latest: &AttachmentMessage) -> bool {
    let content = nibi_kernel_base::reminder::unwrap(&latest.text);
    content == LANGUAGE_CLEARED_REMINDER
}

#[cfg(test)]
#[path = "reply_language_tests.rs"]
mod tests;
