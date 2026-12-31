//! 代理 / No Proxy / 自定义 CA 的子进程环境注入（W2-02）。
//!
//! 对齐旧桌面 `runtime-tools/agentProxyEnv.ts` 与 `node.ts` 的 spawn env 语义：
//! - `httpProxyMode=manual`：只使用手填地址，留空即直连（通过 `NIBI_HTTP_PROXY_MODE` 告知内核，
//!   避免回落到系统代理）；`system`：不注入显式代理地址，由内核自己探测操作系统代理。
//! - `No Proxy`：manual 模式始终合并隐式回环直连规则；system 模式在未显式配置时留空，
//!   让内核合并系统代理忽略列表与回环规则。
//! - 自定义 CA：同时注入 `NODE_EXTRA_CA_CERTS` 与 `NIBI_AGENT_CA_CERT`；清空时移除。
//!
//! 注入前先移除从宿主进程继承的代理/证书环境变量，确保设置页是唯一出口策略来源，
//! 不把用户 shell 里的 `HTTP_PROXY` 等变量带进内核子进程。

use std::process::Command;

use crate::settings::{self, NativeSettings};

/// 需要先从子进程环境里清掉的代理/证书键（大小写两种标准写法都清）。
const SCRUBBED_ENV_KEYS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "NIBI_HTTP_PROXY",
    "NIBI_HTTP_PROXY_MODE",
    "NO_PROXY",
    "no_proxy",
    "NIBI_NO_PROXY",
    "NODE_EXTRA_CA_CERTS",
    "NIBI_AGENT_CA_CERT",
];

const IMPLICIT_NO_PROXY_HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

/// 代理地址归一：去首尾空白；无 `scheme://` 时补 `http://`；空值返回 `None`。
pub fn normalize_proxy_value(value: Option<&str>) -> Option<String> {
    let trimmed = value?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if has_scheme(trimmed) {
        return Some(trimmed.to_owned());
    }
    Some(format!("http://{trimmed}"))
}

fn has_scheme(value: &str) -> bool {
    let Some((scheme, _)) = value.split_once("://") else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

/// No Proxy 归一：按逗号拆 token，去空白、去空项后用逗号重连。
pub fn normalize_no_proxy_value(value: Option<&str>) -> Option<String> {
    let raw = value?;
    let tokens: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .collect();
    (!tokens.is_empty()).then(|| tokens.join(","))
}

/// 合并隐式直连规则（`localhost,127.0.0.1,::1`）与用户规则，去重保序。
pub fn merge_implicit_no_proxy(value: Option<&str>) -> String {
    let mut merged: Vec<String> = IMPLICIT_NO_PROXY_HOSTS
        .iter()
        .map(|host| (*host).to_owned())
        .collect();
    if let Some(raw) = value {
        for token in raw
            .split(',')
            .map(str::trim)
            .filter(|token| !token.is_empty())
        {
            if !merged.iter().any(|existing| existing == token) {
                merged.push(token.to_owned());
            }
        }
    }
    merged.join(",")
}

/// 旧 `buildAgentRuntimeEnv` 的逐项实现（不依赖系统探测）。
pub fn build_agent_runtime_env(
    http_proxy: Option<&str>,
    http_proxy_mode: Option<&str>,
    no_proxy: Option<&str>,
    ca_cert_path: Option<&str>,
) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = Vec::new();
    if let Some(proxy) = normalize_proxy_value(http_proxy) {
        for key in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NIBI_HTTP_PROXY"] {
            env.push((key.to_owned(), proxy.clone()));
        }
    }
    let mode = if http_proxy_mode == Some("manual") {
        "manual"
    } else {
        "system"
    };
    env.push(("NIBI_HTTP_PROXY_MODE".to_owned(), mode.to_owned()));
    if no_proxy.is_some()
        && let Some(no_proxy) = normalize_no_proxy_value(no_proxy)
    {
        for key in ["NO_PROXY", "no_proxy", "NIBI_NO_PROXY"] {
            env.push((key.to_owned(), no_proxy.clone()));
        }
    }
    if let Some(ca) = ca_cert_path.map(str::trim).filter(|path| !path.is_empty()) {
        for key in ["NODE_EXTRA_CA_CERTS", "NIBI_AGENT_CA_CERT"] {
            env.push((key.to_owned(), ca.to_owned()));
        }
    }
    env
}

/// 把当前 `setting.json` 的网络设置翻译成 spawn env 补丁。
pub fn agent_network_env(settings: &NativeSettings) -> Vec<(String, String)> {
    let mode = settings::resolve_http_proxy_mode(settings);
    let proxy = (mode == "manual")
        .then_some(settings.http_proxy.as_deref())
        .flatten();
    let no_proxy = if mode == "manual" {
        Some(merge_implicit_no_proxy(
            settings.http_proxy_no_proxy.as_deref(),
        ))
    } else {
        settings
            .http_proxy_no_proxy
            .as_deref()
            .map(|value| merge_implicit_no_proxy(Some(value)))
    };
    let ca_cert_path = settings.http_proxy_ca_cert_path.as_deref();
    build_agent_runtime_env(proxy, Some(mode), no_proxy.as_deref(), ca_cert_path)
}

/// 清除继承变量后应用计算好的网络环境。
pub fn apply_network_env(command: &mut Command, env: &[(String, String)]) {
    for key in SCRUBBED_ENV_KEYS {
        command.env_remove(key);
    }
    for (key, value) in env {
        command.env(key, value);
    }
}

/// 从当前设置读取并应用到子进程命令（内核 app-server / 登录 / CLI）。
pub fn apply_child_network_env(command: &mut Command) {
    let settings = settings::load_settings();
    let env = agent_network_env(&settings);
    apply_network_env(command, &env);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_map(env: &[(String, String)]) -> std::collections::BTreeMap<String, String> {
        env.iter().cloned().collect()
    }

    #[test]
    fn proxy_normalization_adds_scheme_and_preserves_explicit_schemes() {
        assert_eq!(normalize_proxy_value(None), None);
        assert_eq!(normalize_proxy_value(Some("   ")), None);
        assert_eq!(
            normalize_proxy_value(Some(" http://127.0.0.1:7890 ")).as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            normalize_proxy_value(Some("127.0.0.1:7890")).as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            normalize_proxy_value(Some("socks5://127.0.0.1:1080")).as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
    }

    #[test]
    fn no_proxy_normalization_and_implicit_loopback_merge() {
        assert_eq!(normalize_no_proxy_value(None), None);
        assert_eq!(
            normalize_no_proxy_value(Some(" localhost, 127.0.0.1 ,.example.com ")).as_deref(),
            Some("localhost,127.0.0.1,.example.com")
        );
        assert_eq!(merge_implicit_no_proxy(None), "localhost,127.0.0.1,::1");
        assert_eq!(
            merge_implicit_no_proxy(Some("localhost, .example.com ,::1,corp.local")),
            "localhost,127.0.0.1,::1,.example.com,corp.local"
        );
    }

    #[test]
    fn runtime_env_matches_old_proxy_ca_contract() {
        assert!(
            build_agent_runtime_env(None, None, None, None)
                .contains(&("NIBI_HTTP_PROXY_MODE".to_owned(), "system".to_owned()))
        );

        let full = env_map(&build_agent_runtime_env(
            Some("http://127.0.0.1:7890"),
            None,
            Some("localhost,127.0.0.1"),
            Some(" /tmp/root-ca.pem "),
        ));
        for key in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NIBI_HTTP_PROXY"] {
            assert_eq!(
                full.get(key).map(String::as_str),
                Some("http://127.0.0.1:7890")
            );
        }
        assert_eq!(
            full.get("NIBI_HTTP_PROXY_MODE").map(String::as_str),
            Some("system")
        );
        for key in ["NO_PROXY", "no_proxy", "NIBI_NO_PROXY"] {
            assert_eq!(
                full.get(key).map(String::as_str),
                Some("localhost,127.0.0.1")
            );
        }
        assert_eq!(
            full.get("NODE_EXTRA_CA_CERTS").map(String::as_str),
            Some("/tmp/root-ca.pem")
        );
        assert_eq!(
            full.get("NIBI_AGENT_CA_CERT").map(String::as_str),
            Some("/tmp/root-ca.pem")
        );

        let manual_empty = build_agent_runtime_env(Some(""), Some("manual"), None, None);
        assert_eq!(
            manual_empty,
            vec![("NIBI_HTTP_PROXY_MODE".to_owned(), "manual".to_owned())]
        );

        let ca_only = env_map(&build_agent_runtime_env(
            None,
            None,
            None,
            Some("/tmp/ca.pem"),
        ));
        assert_eq!(
            ca_only.get("NIBI_HTTP_PROXY_MODE").map(String::as_str),
            Some("system")
        );
        assert_eq!(
            ca_only.get("NODE_EXTRA_CA_CERTS").map(String::as_str),
            Some("/tmp/ca.pem")
        );
        assert!(!ca_only.contains_key("HTTP_PROXY"));
    }

    #[test]
    fn settings_env_respects_modes_and_ca() {
        let default_env = env_map(&agent_network_env(&NativeSettings::default()));
        assert_eq!(
            default_env.get("NIBI_HTTP_PROXY_MODE").map(String::as_str),
            Some("system")
        );
        assert!(!default_env.contains_key("HTTP_PROXY"));
        // system 模式未显式配置 no_proxy 时留给内核合并系统代理忽略列表。
        assert!(!default_env.contains_key("NO_PROXY"));

        let manual = NativeSettings {
            http_proxy_mode: Some("manual".to_owned()),
            ..NativeSettings::default()
        };
        let manual_env = env_map(&agent_network_env(&manual));
        assert_eq!(
            manual_env.get("NIBI_HTTP_PROXY_MODE").map(String::as_str),
            Some("manual")
        );
        assert!(!manual_env.contains_key("HTTP_PROXY"));
        assert_eq!(
            manual_env.get("NO_PROXY").map(String::as_str),
            Some("localhost,127.0.0.1,::1")
        );

        let manual = NativeSettings {
            http_proxy_mode: Some("manual".to_owned()),
            http_proxy: Some("127.0.0.1:7890".to_owned()),
            http_proxy_no_proxy: Some("corp.local".to_owned()),
            http_proxy_ca_cert_path: Some("/tmp/ca.pem".to_owned()),
            ..NativeSettings::default()
        };
        let manual_env = env_map(&agent_network_env(&manual));
        assert_eq!(
            manual_env.get("HTTP_PROXY").map(String::as_str),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            manual_env.get("NO_PROXY").map(String::as_str),
            Some("localhost,127.0.0.1,::1,corp.local")
        );
        assert_eq!(
            manual_env.get("NIBI_AGENT_CA_CERT").map(String::as_str),
            Some("/tmp/ca.pem")
        );

        // 缺少显式模式时按旧语义推断：填了地址=manual。
        let legacy = NativeSettings {
            http_proxy_mode: None,
            http_proxy: Some("http://127.0.0.1:7890".to_owned()),
            ..NativeSettings::default()
        };
        let legacy_env = env_map(&agent_network_env(&legacy));
        assert_eq!(
            legacy_env.get("NIBI_HTTP_PROXY_MODE").map(String::as_str),
            Some("manual")
        );
        assert_eq!(
            legacy_env.get("NIBI_HTTP_PROXY").map(String::as_str),
            Some("http://127.0.0.1:7890")
        );
    }

    #[test]
    fn applies_env_and_scrubs_inherited_proxy_variables() {
        let mut command = Command::new("echo");
        command.env("HTTP_PROXY", "http://inherited:1");
        command.env("NODE_EXTRA_CA_CERTS", "/inherited.pem");
        command.env("NIBI_HTTP_PROXY", "http://inherited:2");
        let env = vec![
            ("NIBI_HTTP_PROXY_MODE".to_owned(), "manual".to_owned()),
            ("HTTPS_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned()),
        ];
        apply_network_env(&mut command, &env);
        let vars: std::collections::BTreeMap<String, Option<String>> = command
            .get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect();
        // `Command::get_envs` 同时返回显式设置与移除标记；移除标记的值为 None。
        assert_eq!(vars.get("HTTP_PROXY"), Some(&None));
        assert_eq!(vars.get("NODE_EXTRA_CA_CERTS"), Some(&None));
        assert_eq!(vars.get("NIBI_HTTP_PROXY"), Some(&None));
        assert_eq!(
            vars.get("HTTPS_PROXY").and_then(|value| value.as_deref()),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            vars.get("NIBI_HTTP_PROXY_MODE")
                .and_then(|value| value.as_deref()),
            Some("manual")
        );
    }
}
