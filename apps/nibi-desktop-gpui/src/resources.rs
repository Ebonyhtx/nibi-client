//! 「插件与 MCP」面板读取的三份协议投影：`mcp/list`、`plugins/referenceCatalogWithCategory`
//! 与 `skills/referenceCatalog`。只保留面板展示需要的字段。

use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpServerEntry {
    pub name: String,
    pub status: String,
    pub transport: String,
    pub tool_count: u64,
    pub error: Option<String>,
    pub failure_kind: Option<String>,
}

impl McpServerEntry {
    pub fn status_label(&self) -> &str {
        match self.status.as_str() {
            "connected" => "已连接",
            "connecting" => "连接中",
            "failed" => "失败",
            "disabled" => "已停用",
            "needs_auth" | "needsAuth" => "需要授权",
            other if !other.is_empty() => other,
            _ => "未知",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginCatalogEntry {
    pub plugin_id: String,
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub marketplace: String,
    pub category: String,
    pub enabled: bool,
    pub conflicting: bool,
    pub skill_names: Vec<String>,
    pub mcp_servers: Vec<String>,
    pub subagent_names: Vec<String>,
}

impl PluginCatalogEntry {
    pub fn title(&self) -> &str {
        if self.display_name.is_empty() {
            &self.name
        } else {
            &self.display_name
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillCatalogEntry {
    pub name: String,
    pub description: String,
    pub scope: String,
    pub enabled: bool,
    pub plugin_name: Option<String>,
}

impl SkillCatalogEntry {
    pub fn scope_label(&self) -> &str {
        match self.scope.as_str() {
            "workspace" => "工作区",
            "user" => "用户",
            "plugin" => "插件",
            other if !other.is_empty() => other,
            _ => "技能",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResourceSnapshot {
    pub mcp_servers: Vec<McpServerEntry>,
    pub plugins: Vec<PluginCatalogEntry>,
    pub skills: Vec<SkillCatalogEntry>,
}

impl ResourceSnapshot {
    pub fn enabled_plugin_count(&self) -> usize {
        self.plugins.iter().filter(|plugin| plugin.enabled).count()
    }

    pub fn enabled_skill_count(&self) -> usize {
        self.skills.iter().filter(|skill| skill.enabled).count()
    }
}

pub fn parse_mcp_servers(value: &Value) -> Vec<McpServerEntry> {
    let Some(statuses) = value.get("statuses").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut entries = statuses
        .iter()
        .map(|(name, status)| McpServerEntry {
            name: name.clone(),
            status: status["status"].as_str().unwrap_or_default().to_owned(),
            transport: status["transport"].as_str().unwrap_or_default().to_owned(),
            tool_count: status["toolCount"].as_u64().unwrap_or(0),
            error: status["error"]
                .as_str()
                .map(str::trim)
                .filter(|error| !error.is_empty())
                .map(str::to_owned),
            failure_kind: status["failureKind"]
                .as_str()
                .filter(|kind| !kind.is_empty())
                .map(str::to_owned),
        })
        .collect::<Vec<_>>();
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    entries
}

pub fn parse_plugins(value: &Value) -> Vec<PluginCatalogEntry> {
    value
        .get("plugins")
        .and_then(Value::as_array)
        .map(|plugins| {
            plugins
                .iter()
                .filter_map(|plugin| {
                    let plugin_id = plugin["pluginId"].as_str()?.trim();
                    if plugin_id.is_empty() {
                        return None;
                    }
                    let name = plugin["name"].as_str().unwrap_or_default().to_owned();
                    let display_name = plugin["displayName"]
                        .as_str()
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .unwrap_or(&name)
                        .to_owned();
                    Some(PluginCatalogEntry {
                        plugin_id: plugin_id.to_owned(),
                        name,
                        display_name,
                        description: plugin["description"]
                            .as_str()
                            .map(str::trim)
                            .unwrap_or_default()
                            .to_owned(),
                        marketplace: plugin["marketplace"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        category: plugin["category"].as_str().unwrap_or_default().to_owned(),
                        enabled: plugin["enabled"].as_bool().unwrap_or(false),
                        conflicting: plugin["conflictingPluginIds"]
                            .as_array()
                            .is_some_and(|ids| !ids.is_empty()),
                        skill_names: string_list(&plugin["skillQualifiedNames"]),
                        mcp_servers: string_list(&plugin["mcpServerNames"]),
                        subagent_names: string_list(&plugin["subagentNames"]),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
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

pub fn parse_skills(value: &Value) -> Vec<SkillCatalogEntry> {
    value
        .get("skills")
        .and_then(Value::as_array)
        .map(|skills| {
            skills
                .iter()
                .filter_map(|skill| {
                    let name = skill["name"].as_str()?.trim();
                    if name.is_empty() {
                        return None;
                    }
                    Some(SkillCatalogEntry {
                        name: name.to_owned(),
                        description: skill["description"]
                            .as_str()
                            .map(str::trim)
                            .unwrap_or_default()
                            .to_owned(),
                        scope: skill["scope"].as_str().unwrap_or_default().to_owned(),
                        enabled: skill["enabled"].as_bool().unwrap_or(false),
                        plugin_name: skill["pluginName"]
                            .as_str()
                            .map(str::trim)
                            .filter(|name| !name.is_empty())
                            .map(str::to_owned),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{McpServerEntry, parse_mcp_servers, parse_plugins, parse_skills};
    use serde_json::json;

    #[test]
    fn parses_mcp_statuses_sorted_with_error() {
        let value = json!({
            "statuses": {
                "zeta": {"status": "connected", "transport": "stdio", "toolCount": 3, "updatedAt": "2026-12-19T00:00:00Z"},
                "alpha": {"status": "failed", "transport": "http", "toolCount": 0, "error": "  dial failed ", "failureKind": "transport"}
            }
        });
        let servers = parse_mcp_servers(&value);
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].name, "alpha");
        assert_eq!(servers[0].status_label(), "失败");
        assert_eq!(servers[0].error.as_deref(), Some("dial failed"));
        assert_eq!(servers[0].failure_kind.as_deref(), Some("transport"));
        assert_eq!(servers[1].name, "zeta");
        assert_eq!(servers[1].status_label(), "已连接");
        assert_eq!(servers[1].tool_count, 3);
        assert_eq!(McpServerEntry::default().status_label(), "未知");
    }

    #[test]
    fn parses_plugin_catalog_with_display_fallback() {
        let value = json!({
            "authority": "workspace",
            "plugins": [
                {
                    "pluginId": "math-modeling@nibi-official",
                    "name": "math-modeling",
                    "displayName": "数学建模",
                    "description": "竞赛交付",
                    "marketplace": "nibi-official",
                    "category": "official",
                    "enabled": true,
                    "conflictingPluginIds": [],
                    "skillQualifiedNames": ["math-modeling:problem"],
                    "mcpServerNames": ["math"],
                    "subagentNames": ["analyst"]
                },
                {
                    "pluginId": "bare@local",
                    "name": "bare",
                    "marketplace": "local",
                    "enabled": false,
                    "conflictingPluginIds": ["bare@other"],
                    "skillQualifiedNames": [],
                    "mcpServerNames": [],
                    "subagentNames": []
                },
                {"name": "missing-id"}
            ]
        });
        let plugins = parse_plugins(&value);
        assert_eq!(plugins.len(), 2);
        assert_eq!(plugins[0].title(), "数学建模");
        assert_eq!(plugins[0].category, "official");
        assert!(plugins[0].enabled);
        assert_eq!(plugins[0].mcp_servers, vec!["math"]);
        assert_eq!(plugins[0].subagent_names, vec!["analyst"]);
        assert_eq!(plugins[1].title(), "bare");
        assert!(!plugins[1].enabled);
        assert!(plugins[1].conflicting);
    }

    #[test]
    fn parses_skills_and_counts_enabled() {
        let value = json!({
            "authority": "workspace",
            "skills": [
                {"id": "nibi-agent:workspace:a", "name": "a", "description": "desc", "scope": "workspace", "enabled": true},
                {"id": "nibi-agent:plugin:b", "name": "b", "description": "", "scope": "plugin", "enabled": false, "pluginName": "p"}
            ]
        });
        let skills = parse_skills(&value);
        assert_eq!(skills.len(), 2);
        assert_eq!(skills[0].scope_label(), "工作区");
        assert_eq!(skills[1].scope_label(), "插件");
        assert_eq!(skills[1].plugin_name.as_deref(), Some("p"));
        let snapshot = super::ResourceSnapshot {
            plugins: parse_plugins(
                &json!({"plugins": [{"pluginId": "a@b", "name": "a", "enabled": true}, {"pluginId": "c@d", "name": "c", "enabled": false}]}),
            ),
            skills,
            ..Default::default()
        };
        assert_eq!(snapshot.enabled_plugin_count(), 1);
        assert_eq!(snapshot.enabled_skill_count(), 1);
    }
}
