//! Provider 面板：模型 Provider 列表（`nibi-rs provider list --json`）与内置模板目录
//! （编译时嵌入 `config/provider/nibi-builtin.json` 的 `templateRules`）。

use serde_json::Value;

const BUILTIN_PROVIDER_CONFIG: &str = include_str!("../../../config/provider/nibi-builtin.json");

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderEntry {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub protocol: String,
    pub models: Vec<String>,
    pub has_key: bool,
    pub account: bool,
    pub personal: bool,
    pub enabled: bool,
    pub template: Option<String>,
    pub default_reasoning: Option<String>,
}

impl ProviderEntry {
    pub fn protocol_label(&self) -> &str {
        match self.protocol.as_str() {
            "anthropic-messages" => "Anthropic Messages",
            "openai-chat-completions" => "OpenAI Chat Completions",
            "openai-responses" => "OpenAI Responses",
            other if !other.is_empty() => other,
            _ => "未知协议",
        }
    }

    pub fn key_label(&self) -> &'static str {
        if self.account {
            "账号授权"
        } else if self.has_key {
            "已配置密钥"
        } else {
            "未配置密钥"
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderTemplate {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub protocol: String,
    pub models: Vec<String>,
    pub api_key_url: Option<String>,
}

impl ProviderTemplate {
    pub fn protocol_label(&self) -> &str {
        match self.protocol.as_str() {
            "anthropic-messages" => "Anthropic Messages",
            "openai-chat-completions" => "OpenAI Chat Completions",
            "openai-responses" => "OpenAI Responses",
            other => other,
        }
    }
}

pub fn parse_provider_list(text: &str) -> Result<Vec<ProviderEntry>, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|error| format!("解析 Provider 列表失败：{error}"))?;
    let Some(items) = value.as_array() else {
        return Err("Provider 列表不是 JSON 数组".to_owned());
    };
    Ok(items
        .iter()
        .filter_map(|item| {
            let id = item["id"].as_str()?.trim();
            if id.is_empty() {
                return None;
            }
            Some(ProviderEntry {
                id: id.to_owned(),
                name: item["name"].as_str().unwrap_or_default().to_owned(),
                base_url: item["baseUrl"].as_str().unwrap_or_default().to_owned(),
                protocol: item["protocol"].as_str().unwrap_or_default().to_owned(),
                models: string_list(&item["models"]),
                has_key: item["hasKey"].as_bool().unwrap_or(false),
                account: item["account"].as_bool().unwrap_or(false),
                personal: item["personal"].as_bool().unwrap_or(false),
                enabled: item["enabled"].as_bool().unwrap_or(false),
                template: item["template"]
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned),
                default_reasoning: item["defaultReasoning"]
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned),
            })
        })
        .collect())
}

fn string_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn builtin_provider_config_json() -> Value {
    serde_json::from_str::<Value>(BUILTIN_PROVIDER_CONFIG).unwrap_or_else(|_| Value::Null)
}

pub fn load_provider_templates() -> Vec<ProviderTemplate> {
    parse_templates(&builtin_provider_config_json())
}

pub fn parse_templates(value: &Value) -> Vec<ProviderTemplate> {
    value["config"]["providerConfigRules"]["templateRules"]
        .as_array()
        .map(|templates| {
            templates
                .iter()
                .filter_map(|template| {
                    let id = template["templateId"].as_str()?.trim();
                    if id.is_empty() {
                        return None;
                    }
                    let name = template["templateNameMap"]["zh-CN"]
                        .as_str()
                        .or_else(|| template["templateNameMap"]["en-US"].as_str())
                        .filter(|name| !name.trim().is_empty())
                        .unwrap_or(id)
                        .trim()
                        .to_owned();
                    Some(ProviderTemplate {
                        id: id.to_owned(),
                        name,
                        base_url: template["config"]["api"]["baseUrl"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        protocol: template["config"]["api"]["type"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        models: string_list(&template["config"]["builtinModelIds"]),
                        api_key_url: template["config"]["access"]["apiKeyManagementUrl"]
                            .as_str()
                            .map(str::trim)
                            .filter(|url| !url.is_empty())
                            .map(str::to_owned),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn fetch_providers() -> Result<Vec<ProviderEntry>, String> {
    let output = crate::kernel::run_provider_cli(&["list", "--json"], None)?;
    parse_provider_list(&output)
}

pub fn add_provider_from_template(
    template: &ProviderTemplate,
    name: &str,
    api_key: Option<&str>,
) -> Result<String, String> {
    let name = name.trim();
    let name = if name.is_empty() {
        template.name.as_str()
    } else {
        name
    };
    if name.contains(['\n', '\r']) {
        return Err("Provider 名称不能包含换行".to_owned());
    }
    let key = api_key.map(str::trim).filter(|key| !key.is_empty());
    let mut args = vec![
        "add",
        "--name",
        name,
        "--template",
        template.id.as_str(),
        "--json",
    ];
    if key.is_some() {
        args.push("--api-key-stdin");
    }
    crate::kernel::run_provider_cli(&args, key)
}

pub fn set_provider_key(id: &str, api_key: &str) -> Result<String, String> {
    let key = api_key.trim();
    if key.is_empty() {
        return Err("API Key 不能为空".to_owned());
    }
    if key.contains(['\n', '\r']) {
        return Err("API Key 不能包含换行".to_owned());
    }
    crate::kernel::run_provider_cli(&["key", id, "--api-key-stdin", "--json"], Some(key))
}

pub fn remove_provider(id: &str) -> Result<String, String> {
    crate::kernel::run_provider_cli(&["remove", id, "--json"], None)
}

pub fn use_provider(id: &str) -> Result<String, String> {
    crate::kernel::run_provider_cli(&["use", id, "--json"], None)
}

#[cfg(test)]
mod tests {
    use super::{load_provider_templates, parse_provider_list, parse_templates};
    use serde_json::json;

    #[test]
    fn parses_provider_list_output() {
        let items = parse_provider_list(
            r#"[
                {
                    "id": "magpie",
                    "name": "magpie",
                    "baseUrl": "http://127.0.0.1:3425",
                    "protocol": "anthropic-messages",
                    "models": ["m1", "m2"],
                    "hasKey": true,
                    "account": false,
                    "personal": true,
                    "enabled": true,
                    "template": null,
                    "defaultReasoning": "max"
                },
                {"id": "  "},
                {"id": "acct", "name": "账号", "account": true, "hasKey": false}
            ]"#,
        )
        .expect("provider list");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "magpie");
        assert_eq!(items[0].models, vec!["m1", "m2"]);
        assert!(items[0].has_key);
        assert!(items[0].personal);
        assert_eq!(items[0].protocol_label(), "Anthropic Messages");
        assert_eq!(items[0].key_label(), "已配置密钥");
        assert_eq!(items[1].key_label(), "账号授权");
        assert!(parse_provider_list("not json").is_err());
        assert!(parse_provider_list("{}").is_err());
    }

    #[test]
    fn parses_templates_with_fallback_name_and_empty_config() {
        let templates = parse_templates(&json!({
            "config": {"providerConfigRules": {"templateRules": [
                {
                    "templateId": "deepseek",
                    "templateNameMap": {"zh-CN": "DeepSeek", "en-US": "DeepSeek"},
                    "config": {
                        "access": {"type": "api-key", "apiKeyManagementUrl": "https://platform.deepseek.com"},
                        "api": {"type": "openai-chat-completions", "baseUrl": "https://api.deepseek.com"},
                        "builtinModelIds": ["deepseek-chat"]
                    }
                },
                {"templateId": "bare", "config": {}},
                {"templateNameMap": {}}
            ]}}
        }));
        assert_eq!(templates.len(), 2);
        assert_eq!(templates[0].name, "DeepSeek");
        assert_eq!(templates[0].protocol_label(), "OpenAI Chat Completions");
        assert_eq!(
            templates[0].api_key_url.as_deref(),
            Some("https://platform.deepseek.com")
        );
        assert_eq!(templates[0].models, vec!["deepseek-chat"]);
        assert_eq!(templates[1].id, "bare");
        assert_eq!(templates[1].name, "bare");
    }

    #[test]
    fn embedded_builtin_templates_are_available() {
        let templates = load_provider_templates();
        assert!(templates.len() >= 20, "expected builtin templates");
        assert!(templates.iter().any(|template| template.id == "deepseek"));
        assert!(
            templates
                .iter()
                .all(|template| !template.id.is_empty() && !template.base_url.is_empty())
        );
    }
}
