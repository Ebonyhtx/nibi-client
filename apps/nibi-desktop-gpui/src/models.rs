//! 读取个人 `provider_config.json` 的模型目录（Provider 名称、模型顺序与思考档位）。
//!
//! 账号 overlay 与内置模板由后续原生 Provider 层补齐；这里先覆盖本机已配置的 api-key Provider。

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    pub provider: String,
    pub provider_name: String,
    pub model: String,
    pub thought_levels: Vec<String>,
}

pub fn load_model_catalog() -> Vec<ModelOption> {
    read_provider_config()
        .map(|config| parse_model_catalog(&config))
        .unwrap_or_default()
}

pub fn default_thought_for(levels: &[String], current: &str) -> String {
    if !current.is_empty() && levels.iter().any(|level| level == current) {
        return current.to_owned();
    }
    if let Some(last) = levels.last() {
        return last.clone();
    }
    if !current.is_empty() {
        return current.to_owned();
    }
    "medium".to_owned()
}

fn read_provider_config() -> Option<Value> {
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE")
    } else {
        std::env::var_os("HOME")
    }?;
    let path = PathBuf::from(home).join(".nibi/v2/provider_config.json");
    let metadata = std::fs::metadata(&path).ok()?;
    if metadata.len() > 8 * 1024 * 1024 {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn parse_model_catalog(root: &Value) -> Vec<ModelOption> {
    let config = root.get("config").unwrap_or(root);
    let Some(provider_rules) = config["providerConfigRules"]["providerRules"].as_array() else {
        return Vec::new();
    };
    let provider_order: Vec<&str> = config["providerOrder"]
        .as_array()
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut ordered_rules: Vec<&Value> = provider_rules.iter().collect();
    ordered_rules.sort_by_key(|rule| {
        let id = rule["providerId"].as_str().unwrap_or_default();
        provider_order
            .iter()
            .position(|entry| *entry == id)
            .unwrap_or(usize::MAX)
    });

    let thought_levels = thought_level_map(config);
    let mut options = Vec::new();
    for rule in ordered_rules {
        if rule["enabled"].as_bool() == Some(false) {
            continue;
        }
        let Some(provider) = rule["providerId"].as_str().filter(|id| !id.is_empty()) else {
            continue;
        };
        let provider_config = &rule["config"];
        let provider_name = rule["providerName"]
            .as_str()
            .filter(|name| !name.is_empty())
            .unwrap_or(provider);
        for model in model_ids(provider_config) {
            options.push(ModelOption {
                provider: provider.to_owned(),
                provider_name: provider_name.to_owned(),
                thought_levels: thought_levels
                    .get(&(provider.to_owned(), model.clone()))
                    .cloned()
                    .unwrap_or_default(),
                model,
            });
        }
    }
    options
}

fn model_ids(config: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    let mut push = |value: &str| {
        if !value.is_empty() && !ids.iter().any(|existing| existing == value) {
            ids.push(value.to_owned());
        }
    };
    for field in ["personalModelIds", "builtinModelIds"] {
        if let Some(items) = config[field].as_array() {
            for item in items {
                if let Some(id) = item.as_str() {
                    push(id);
                }
            }
        }
    }
    match &config["models"] {
        Value::Array(items) => {
            for item in items {
                if let Some(id) = item
                    .as_str()
                    .or_else(|| item["id"].as_str())
                    .or_else(|| item["modelId"].as_str())
                {
                    push(id);
                }
            }
        }
        Value::Object(entries) => {
            for id in entries.keys() {
                push(id);
            }
        }
        _ => {}
    }
    let order: Vec<&str> = config["modelOrder"]
        .as_array()
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut ordered = Vec::with_capacity(ids.len());
    for id in order {
        if ids.iter().any(|existing| existing == id)
            && !ordered.iter().any(|existing| existing == id)
        {
            ordered.push(id.to_owned());
        }
    }
    for id in ids {
        if !ordered.iter().any(|existing| existing == &id) {
            ordered.push(id);
        }
    }
    ordered
}

fn thought_level_map(config: &Value) -> HashMap<(String, String), Vec<String>> {
    let mut map = HashMap::new();
    let Some(rules) = config["modelConfigRules"]["providerModelRules"].as_array() else {
        return map;
    };
    for rule in rules {
        let Some(provider) = rule["providerId"].as_str() else {
            continue;
        };
        let Some(model) = rule["modelId"].as_str() else {
            continue;
        };
        let levels: Vec<String> = rule["config"]["optionSpecs"]["reasoningLevel"]["values"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if !levels.is_empty() {
            map.insert((provider.to_owned(), model.to_owned()), levels);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_provider_order_models_and_thought_levels() {
        let root = json!({
            "schemaVersion": 1,
            "config": {
                "providerOrder": ["second"],
                "providerConfigRules": {
                    "providerRules": [
                        {
                            "providerId": "first",
                            "providerName": "First",
                            "enabled": false,
                            "config": {"personalModelIds": ["hidden"]}
                        },
                        {
                            "providerId": "second",
                            "providerName": "Second",
                            "config": {
                                "personalModelIds": ["m1", "m2"],
                                "builtinModelIds": ["m3"],
                                "modelOrder": ["m2", "m1"]
                            }
                        },
                        {
                            "providerId": "third",
                            "config": {"personalModelIds": ["m4"]}
                        }
                    ]
                },
                "modelConfigRules": {
                    "providerModelRules": [
                        {
                            "providerId": "second",
                            "modelId": "m2",
                            "config": {
                                "optionSpecs": {
                                    "reasoningLevel": {"values": ["low", "high"]}
                                }
                            }
                        }
                    ]
                }
            }
        });
        let catalog = parse_model_catalog(&root);
        let keys: Vec<String> = catalog
            .iter()
            .map(|option| format!("{}/{}", option.provider, option.model))
            .collect();
        assert_eq!(keys, ["second/m2", "second/m1", "second/m3", "third/m4"]);
        assert_eq!(catalog[0].thought_levels, ["low", "high"]);
        assert_eq!(catalog[3].provider_name, "third");
    }

    #[test]
    fn default_thought_keeps_supported_or_falls_back_to_last() {
        let levels = vec!["low".to_owned(), "high".to_owned()];
        assert_eq!(default_thought_for(&levels, "low"), "low");
        assert_eq!(default_thought_for(&levels, "medium"), "high");
        assert_eq!(default_thought_for(&[], "medium"), "medium");
        assert_eq!(default_thought_for(&[], ""), "medium");
    }
}
