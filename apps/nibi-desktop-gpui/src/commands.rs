//! 工作区斜杠命令目录：来自 `workspace/readPresentation` 的 `slashCommands`。

use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    pub input_hint: Option<String>,
    pub source: Option<String>,
}

pub fn parse_slash_commands(value: &Value) -> Vec<SlashCommand> {
    value
        .get("slashCommands")
        .and_then(Value::as_array)
        .map(|commands| {
            commands
                .iter()
                .filter_map(|command| {
                    let name = command["name"].as_str()?.trim();
                    if name.is_empty() {
                        return None;
                    }
                    Some(SlashCommand {
                        name: name.to_owned(),
                        description: command["description"]
                            .as_str()
                            .map(str::trim)
                            .unwrap_or_default()
                            .to_owned(),
                        input_hint: command["inputHint"]
                            .as_str()
                            .map(str::trim)
                            .filter(|hint| !hint.is_empty())
                            .map(str::to_owned),
                        source: command["source"]
                            .as_str()
                            .filter(|source| !source.is_empty())
                            .map(str::to_owned),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 输入处于「正在键入命令名」阶段时返回当前查询（`/` 之后、首个空白之前）；
/// 已经输入参数或不是斜杠开头时返回 None。
pub fn slash_query(input: &str) -> Option<&str> {
    let trimmed = input.trim_start();
    let rest = trimmed.strip_prefix('/')?;
    if rest.chars().any(|character| character.is_whitespace()) {
        return None;
    }
    Some(rest)
}

pub fn filter_slash_commands<'a>(
    commands: &'a [SlashCommand],
    query: &str,
) -> Vec<&'a SlashCommand> {
    let query = query.to_lowercase();
    commands
        .iter()
        .filter(|command| {
            query.is_empty() || command.name.to_lowercase().starts_with(query.as_str())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{SlashCommand, filter_slash_commands, parse_slash_commands, slash_query};
    use serde_json::json;

    #[test]
    fn parses_presentation_commands() {
        let value = json!({
            "workspace": {},
            "mode": "build",
            "slashCommands": [
                {"name": "goal", "description": "Show or set goal", "inputHint": "/goal [objective]", "source": "builtin"},
                {"name": "custom-cmd", "description": "  ", "source": "custom"},
                {"name": "  "}
            ]
        });
        let commands = parse_slash_commands(&value);
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].name, "goal");
        assert_eq!(commands[0].input_hint.as_deref(), Some("/goal [objective]"));
        assert_eq!(commands[0].source.as_deref(), Some("builtin"));
        assert!(commands[1].description.is_empty());
        assert_eq!(parse_slash_commands(&json!({})), Vec::new());
        assert_eq!(SlashCommand::default().name, "");
    }

    #[test]
    fn detects_slash_query_only_before_arguments() {
        assert_eq!(slash_query("/"), Some(""));
        assert_eq!(slash_query("  /comp"), Some("comp"));
        assert_eq!(slash_query("/goal ship it"), None);
        assert_eq!(slash_query("hello /comp"), None);
        assert_eq!(slash_query(""), None);
    }

    #[test]
    fn filters_commands_by_prefix() {
        let commands = vec![
            SlashCommand {
                name: "goal".to_owned(),
                ..Default::default()
            },
            SlashCommand {
                name: "compact".to_owned(),
                ..Default::default()
            },
            SlashCommand {
                name: "init".to_owned(),
                ..Default::default()
            },
        ];
        let all: Vec<&str> = filter_slash_commands(&commands, "")
            .into_iter()
            .map(|command| command.name.as_str())
            .collect();
        assert_eq!(all, vec!["goal", "compact", "init"]);
        let co: Vec<&str> = filter_slash_commands(&commands, "co")
            .into_iter()
            .map(|command| command.name.as_str())
            .collect();
        assert_eq!(co, vec!["compact"]);
        assert!(filter_slash_commands(&commands, "zzz").is_empty());
    }
}
