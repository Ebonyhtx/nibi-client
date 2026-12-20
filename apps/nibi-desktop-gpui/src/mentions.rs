//! Composer `@` 引用面板：识别当前 `@query` 触发器，并生成 Plugin / 对话的 canonical 文本。
//!
//! - Plugin：`[@Name](plugin://stable-id)`（内核按 destination 的 stable ID 解析）。
//! - 对话：`[#Title](#session_id)`（只取当前 workspace 会话列表）。
//! - 触发器规则：`@` 位于开头、空白或中文/中文标点之后；英文邮箱/域名形态不触发。

use crate::model::SessionSummary;
use crate::resources::PluginCatalogEntry;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionTrigger {
    /// `@` 的 UTF-8 字节下标。
    pub start: usize,
    /// query 结束的字节下标（不含）。
    pub end: usize,
    pub query: String,
}

pub fn find_mention_trigger(text: &str) -> Option<MentionTrigger> {
    let at = text.rfind('@')?;
    let previous = text[..at].chars().next_back();
    if let Some(previous) = previous {
        let chinese_punctuation = matches!(
            previous,
            '，' | '。'
                | '、'
                | '；'
                | '：'
                | '？'
                | '！'
                | '（'
                | '）'
                | '【'
                | '】'
                | '「'
                | '」'
                | '《'
                | '》'
                | '…'
        );
        let allowed = previous.is_whitespace()
            || (!previous.is_ascii() && (previous.is_alphanumeric() || chinese_punctuation));
        if !allowed {
            return None;
        }
    }
    let rest = &text[at + 1..];
    if rest.chars().any(char::is_whitespace) {
        return None;
    }
    if rest.chars().count() > 64 {
        return None;
    }
    if rest.contains('@') || rest.contains('[') || rest.contains(']') {
        return None;
    }
    if previous.is_some_and(|previous| previous.is_alphanumeric() && !previous.is_ascii())
        && rest.contains('.')
    {
        return None;
    }
    let end = at + 1 + rest.len();
    Some(MentionTrigger {
        start: at,
        end,
        query: rest.to_owned(),
    })
}

pub fn plugin_mention(plugin: &PluginCatalogEntry) -> String {
    format!("[{}](plugin://{})", plugin.name, plugin.plugin_id)
}

pub fn session_mention(session: &SessionSummary) -> String {
    let title: String = session
        .title
        .chars()
        .map(|character| match character {
            '\n' | '\r' | '\t' => ' ',
            '[' => '（',
            ']' => '）',
            other => other,
        })
        .collect();
    let title = if title.trim().is_empty() {
        "会话".to_owned()
    } else {
        title.trim().to_owned()
    };
    format!("[#{title}](#{})", session.id)
}

pub fn file_mention(relative: &str) -> String {
    let relative = relative.trim_end_matches('/');
    if relative.is_empty() {
        return "@".to_owned();
    }
    if relative.chars().any(char::is_whitespace) || relative.contains('"') {
        format!("@\"{}\"", relative.replace('"', ""))
    } else {
        format!("@{relative}")
    }
}

pub fn matches_query(query: &str, needles: &[&str]) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    needles
        .iter()
        .any(|needle| needle.to_lowercase().contains(&query))
}

pub fn apply_mention(text: &str, trigger: &MentionTrigger, canonical: &str) -> (String, usize) {
    let needs_space = canonical.starts_with('@')
        && text[..trigger.start]
            .chars()
            .next_back()
            .is_some_and(|previous| !previous.is_whitespace());
    let mut next = String::with_capacity(text.len() + canonical.len() + 2);
    next.push_str(&text[..trigger.start]);
    if needs_space {
        next.push(' ');
    }
    let cursor_start = next.len();
    next.push_str(canonical);
    next.push(' ');
    next.push_str(&text[trigger.end..]);
    (next, cursor_start + canonical.len() + 1)
}

#[cfg(test)]
mod tests {
    use super::{
        MentionTrigger, apply_mention, file_mention, find_mention_trigger, matches_query,
        plugin_mention, session_mention,
    };
    use crate::model::SessionSummary;
    use crate::resources::PluginCatalogEntry;

    #[test]
    fn triggers_at_start_after_space_and_after_chinese() {
        assert_eq!(
            find_mention_trigger("@num"),
            Some(MentionTrigger {
                start: 0,
                end: 4,
                query: "num".to_owned(),
            })
        );
        let trigger = find_mention_trigger("请用 @math").expect("trigger");
        assert_eq!(trigger.query, "math");
        assert!(find_mention_trigger("请用 @math 算一下").is_none());
        let chinese = find_mention_trigger("你好@数学").expect("chinese trigger");
        assert_eq!(chinese.query, "数学");
        let punctuation = find_mention_trigger("，@foo").expect("punctuation trigger");
        assert_eq!(punctuation.start, "，".len());
        assert_eq!(punctuation.query, "foo");
    }

    #[test]
    fn rejects_emails_spaces_and_domain_like_chinese_prefix() {
        assert!(find_mention_trigger("联系 a@b.com").is_none());
        assert!(find_mention_trigger("联系联系邮箱@example.com").is_none());
        assert!(find_mention_trigger("@foo bar").is_none());
        assert!(find_mention_trigger("plain text").is_none());
        assert!(find_mention_trigger("@[already](link)").is_none());
    }

    #[test]
    fn builds_canonical_plugin_and_session_mentions() {
        let plugin = PluginCatalogEntry {
            plugin_id: "math@nibi-official".to_owned(),
            name: "math".to_owned(),
            display_name: "数学建模".to_owned(),
            ..PluginCatalogEntry::default()
        };
        assert_eq!(
            plugin_mention(&plugin),
            "[math](plugin://math@nibi-official)"
        );
        let session = SessionSummary {
            id: "sess_123".to_owned(),
            title: "修[bug]\n任务".to_owned(),
            phase: "idle".to_owned(),
            pending_kind: None,
            pending_tool: None,
            has_background_work: false,
            last_activity_at: 0,
        };
        assert_eq!(session_mention(&session), "[#修（bug） 任务](#sess_123)");
    }

    #[test]
    fn applies_mention_and_places_cursor_after_trailing_space() {
        let text = "请看 @ma";
        let trigger = find_mention_trigger(text).expect("trigger");
        let (next, cursor) = apply_mention(text, &trigger, "[math](plugin://math@mkt)");
        assert_eq!(next, "请看 [math](plugin://math@mkt) ");
        assert_eq!(&next[..cursor], "请看 [math](plugin://math@mkt) ");
        assert!(matches_query("数学", &["math", "数学建模"]));
        assert!(!matches_query("zzz", &["math"]));
        let quoted_text = "看@src";
        let quoted_trigger = find_mention_trigger(quoted_text).expect("chinese trigger");
        let (quoted_next, quoted_cursor) = apply_mention(quoted_text, &quoted_trigger, "@src");
        assert_eq!(quoted_next, "看 @src ");
        assert_eq!(&quoted_next[..quoted_cursor], "看 @src ");
        assert_eq!(file_mention("src/main.rs"), "@src/main.rs");
        assert_eq!(file_mention("my docs/a b.md"), "@\"my docs/a b.md\"");
        assert_eq!(file_mention("src/"), "@src");
    }
}
