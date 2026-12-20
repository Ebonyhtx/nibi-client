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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VisibleSlashCommand {
    Compact,
    SelectionSide {
        text: String,
    },
    SendGoal {
        objective: String,
        display_text: String,
    },
    ResumeGoal,
    EmptyGoal,
    UnsupportedGoal {
        action: String,
    },
}

/// 识别 v4 可见斜杠命令（`/compact`、`/compress`、`/goal`、`/target`）。
/// 有附件或上下文附件时返回 None，让输入按普通消息发送。
pub fn parse_visible_slash_command(
    content: &str,
    has_attachments: bool,
) -> Option<VisibleSlashCommand> {
    if has_attachments {
        return None;
    }
    let display_text = content.trim();
    if !display_text.starts_with('/') {
        return None;
    }
    let body = &display_text[1..];
    let mut parts = body.splitn(2, char::is_whitespace);
    let command = parts.next()?.to_ascii_lowercase();
    let args = parts.next().unwrap_or_default().trim();
    if command == "compact" || command == "compress" {
        return Some(VisibleSlashCommand::Compact);
    }
    if command == "side" || command == "btw" {
        return Some(VisibleSlashCommand::SelectionSide {
            text: args.to_owned(),
        });
    }
    if command != "goal" && command != "target" {
        return None;
    }
    if args.is_empty() {
        return Some(VisibleSlashCommand::EmptyGoal);
    }
    let action = args
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if action == "resume" {
        return Some(VisibleSlashCommand::ResumeGoal);
    }
    if matches!(action.as_str(), "pause" | "clear" | "show") {
        return Some(VisibleSlashCommand::UnsupportedGoal { action });
    }
    let objective = if action == "replace" {
        args.strip_prefix(args.split_whitespace().next().unwrap_or_default())
            .unwrap_or_default()
            .trim()
            .to_owned()
    } else {
        args.to_owned()
    };
    if objective.is_empty() {
        return Some(VisibleSlashCommand::EmptyGoal);
    }
    Some(VisibleSlashCommand::SendGoal {
        objective,
        display_text: display_text.to_owned(),
    })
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
    use super::{
        SlashCommand, VisibleSlashCommand, filter_slash_commands, parse_slash_commands,
        parse_visible_slash_command, slash_query,
    };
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

    #[test]
    fn parses_visible_goal_and_compact_slash_commands() {
        assert_eq!(
            parse_visible_slash_command("/compact", false),
            Some(VisibleSlashCommand::Compact)
        );
        assert_eq!(
            parse_visible_slash_command("/compress now", false),
            Some(VisibleSlashCommand::Compact)
        );
        assert_eq!(parse_visible_slash_command("/compact", true), None);
        assert_eq!(
            parse_visible_slash_command("/goal ship it", false),
            Some(VisibleSlashCommand::SendGoal {
                objective: "ship it".to_owned(),
                display_text: "/goal ship it".to_owned(),
            })
        );
        assert_eq!(
            parse_visible_slash_command("/TARGET replace finish docs", false),
            Some(VisibleSlashCommand::SendGoal {
                objective: "finish docs".to_owned(),
                display_text: "/TARGET replace finish docs".to_owned(),
            })
        );
        assert_eq!(
            parse_visible_slash_command("/goal", false),
            Some(VisibleSlashCommand::EmptyGoal)
        );
        assert_eq!(
            parse_visible_slash_command("/goal replace", false),
            Some(VisibleSlashCommand::EmptyGoal)
        );
        assert_eq!(
            parse_visible_slash_command("/goal resume", false),
            Some(VisibleSlashCommand::ResumeGoal)
        );
        assert_eq!(
            parse_visible_slash_command("/goal pause", false),
            Some(VisibleSlashCommand::UnsupportedGoal {
                action: "pause".to_owned()
            })
        );
        assert_eq!(
            parse_visible_slash_command("/side help me", false),
            Some(VisibleSlashCommand::SelectionSide {
                text: "help me".to_owned()
            })
        );
        assert_eq!(
            parse_visible_slash_command(" /BTW  ", false),
            Some(VisibleSlashCommand::SelectionSide {
                text: String::new()
            })
        );
        assert_eq!(parse_visible_slash_command("/side x", true), None);
        assert_eq!(parse_visible_slash_command("/sidecar x", false), None);
        assert_eq!(parse_visible_slash_command("/custom arg", false), None);
        assert_eq!(parse_visible_slash_command("hello /goal x", false), None);
    }
    #[test]
    fn workflow_slash_command_is_presented_and_passed_through_to_kernel() {
        let commands = parse_slash_commands(&json!({
            "slashCommands": [{
                "name": "workflow",
                "description": "Design and launch a dynamic workflow for a task.",
                "inputHint": "/workflow [what the workflow should accomplish]",
                "source": "builtin"
            }]
        }));
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "workflow");
        assert_eq!(
            commands[0].input_hint.as_deref(),
            Some("/workflow [what the workflow should accomplish]")
        );
        assert_eq!(filter_slash_commands(&commands, "wo").len(), 1);
        // `/workflow` 的展开（dynamic-workflows skill 前言 + CreateWorkflow 提示）由内核
        // session 斜杠管线负责；原生壳不能本地拦截或改写，否则等待确认/队列逻辑会绕过内核展开。
        assert_eq!(
            parse_visible_slash_command("/workflow ship it", false),
            None
        );
        assert_eq!(parse_visible_slash_command("/workflow", false), None);
    }
}
