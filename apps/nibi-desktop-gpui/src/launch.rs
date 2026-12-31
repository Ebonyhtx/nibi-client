//! 启动参数与 `nibi://` 深链解析（W0-05）。
//!
//! 口径与 Electron `packages/desktop/src/main/desktopDeepLinkUrl.ts` 对齐：
//! - 只认 `nibi://...` / `nibi:/...` / `nibi:...` 深链（含 `--open-url=` 内嵌、拆分 argv、
//!   xdg 多轮百分号编码）与 `--open-workspace <path>` / `--open-workspace=<path>`；
//! - 深链路由四类：OAuth 回调、支付回调、打开工作区、分享导入；
//! - `--open-workspace` 路径保持 argv 字面值，不做 URL 解码。

use std::path::Path;

pub const OPEN_WORKSPACE_ARG: &str = "--open-workspace";
pub const DEEP_LINK_ADDITIONAL_DATA_KEY: &str = "deepLinkUrl";
pub const OPEN_WORKSPACE_ADDITIONAL_DATA_KEY: &str = "openWorkspacePath";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchRequest {
    pub deep_link: Option<String>,
    pub open_workspace: Option<String>,
}

impl LaunchRequest {
    pub fn from_args(args: &[String]) -> Self {
        Self {
            deep_link: extract_deep_link_url_from_args(args),
            open_workspace: extract_open_workspace_path_from_args(args),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.deep_link.is_none() && self.open_workspace.is_none()
    }

    /// 第二实例转交 / 本地 IPC 的 JSON 形状。
    pub fn to_json(&self) -> serde_json::Value {
        let mut object = serde_json::Map::new();
        if let Some(url) = &self.deep_link {
            object.insert(
                DEEP_LINK_ADDITIONAL_DATA_KEY.to_owned(),
                serde_json::Value::String(url.clone()),
            );
        }
        if let Some(path) = &self.open_workspace {
            object.insert(
                OPEN_WORKSPACE_ADDITIONAL_DATA_KEY.to_owned(),
                serde_json::Value::String(path.clone()),
            );
        }
        serde_json::Value::Object(object)
    }

    pub fn from_json(value: &serde_json::Value) -> Self {
        let deep_link = value[DEEP_LINK_ADDITIONAL_DATA_KEY]
            .as_str()
            .and_then(|raw| extract_deep_link_url_from_args(&[raw.to_owned()]));
        let open_workspace = value[OPEN_WORKSPACE_ADDITIONAL_DATA_KEY]
            .as_str()
            .and_then(|raw| {
                extract_open_workspace_path_from_args(&[format!("{OPEN_WORKSPACE_ARG}={raw}")])
            });
        Self {
            deep_link,
            open_workspace,
        }
    }

    /// 深链优先于 `--open-workspace`（与 Electron 第二实例转交顺序一致）。
    pub fn route(&self) -> Option<LaunchRoute> {
        if let Some(url) = &self.deep_link {
            return Some(LaunchRoute::DeepLink(DeepLinkRoute::parse(url)));
        }
        self.open_workspace
            .as_ref()
            .map(|path| LaunchRoute::OpenWorkspace(path.clone()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchRoute {
    DeepLink(DeepLinkRoute),
    OpenWorkspace(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeepLinkRoute {
    OAuthCallback {
        url: String,
        state: Option<String>,
        code: Option<String>,
    },
    PaymentCallback {
        url: String,
        provider: Option<String>,
        channel: Option<String>,
        status: Option<String>,
    },
    WorkspaceOpen {
        url: String,
        path: Option<String>,
    },
    ShareImport {
        url: String,
        code: Option<String>,
    },
    Unknown {
        url: String,
    },
}

impl DeepLinkRoute {
    pub fn parse(url: &str) -> Self {
        let Some(parsed) = ParsedNibiUrl::parse(url) else {
            return Self::Unknown {
                url: url.to_owned(),
            };
        };
        let (host, path) = parsed.host_and_path();
        match host.as_str() {
            "oauth" if path == "/callback" => Self::OAuthCallback {
                url: url.to_owned(),
                state: parsed.query_param("state"),
                code: parsed
                    .query_param("code")
                    .or_else(|| parsed.query_param("authCode")),
            },
            "payment" if path == "/callback" => Self::PaymentCallback {
                url: url.to_owned(),
                provider: parsed.query_param("provider"),
                channel: parsed.query_param("channel"),
                status: parsed.query_param("status"),
            },
            "workspace" if path == "/open" => Self::WorkspaceOpen {
                url: url.to_owned(),
                path: parsed.query_param("path").filter(|path| !path.is_empty()),
            },
            "share" if parsed.host == "share" && path == "/import" => Self::ShareImport {
                url: url.to_owned(),
                code: parsed
                    .query_param("code")
                    .map(|code| code.trim().to_owned())
                    .filter(|code| is_valid_share_code(code)),
            },
            _ => Self::Unknown {
                url: url.to_owned(),
            },
        }
    }

    pub fn url(&self) -> &str {
        match self {
            Self::OAuthCallback { url, .. }
            | Self::PaymentCallback { url, .. }
            | Self::WorkspaceOpen { url, .. }
            | Self::ShareImport { url, .. }
            | Self::Unknown { url } => url,
        }
    }
}

fn is_valid_share_code(code: &str) -> bool {
    let len = code.chars().count();
    (1..=512).contains(&len)
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'-'))
}

struct ParsedNibiUrl<'a> {
    host: String,
    path: String,
    query: &'a str,
}

impl<'a> ParsedNibiUrl<'a> {
    fn parse(url: &'a str) -> Option<Self> {
        if url.len() < 5 || !url[..5].eq_ignore_ascii_case("nibi:") {
            return None;
        }
        let rest = &url[5..];
        let rest = rest.split('#').next().unwrap_or(rest);
        let (before_query, query) = rest.split_once('?').unwrap_or((rest, ""));
        let (host, path) = if let Some(after) = before_query.strip_prefix("//") {
            match after.split_once('/') {
                Some((host, path)) => (host.to_ascii_lowercase(), format!("/{path}")),
                None => (after.to_ascii_lowercase(), String::new()),
            }
        } else {
            let trimmed = before_query.trim_start_matches('/');
            if trimmed.is_empty() {
                return None;
            }
            (String::new(), format!("/{trimmed}"))
        };
        let normalized_path = normalize_path(&path);
        Some(Self {
            host,
            path: normalized_path,
            query,
        })
    }

    fn host_and_path(&self) -> (String, String) {
        if !self.host.is_empty() {
            return (self.host.clone(), self.path.clone());
        }
        let trimmed = self.path.trim_start_matches('/');
        match trimmed.split_once('/') {
            Some((host, rest)) => (
                host.to_ascii_lowercase(),
                normalize_path(&format!("/{rest}")),
            ),
            None => (trimmed.to_ascii_lowercase(), "/".to_owned()),
        }
    }

    fn query_param(&self, key: &str) -> Option<String> {
        query_param_owned(self.query, key)
    }
}

fn normalize_path(path: &str) -> String {
    let without_trailing = path.trim_end_matches('/');
    let trimmed = without_trailing.trim_start_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else {
        format!("/{trimmed}")
    }
}

fn query_values(query: &str) -> Vec<(String, String)> {
    if query.is_empty() {
        return Vec::new();
    }
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (
                percent_decode(key, true).unwrap_or_else(|| key.to_owned()),
                percent_decode(value, true).unwrap_or_else(|| value.to_owned()),
            )
        })
        .collect()
}

/// `application/x-www-form-urlencoded` 风格的查询参数解码（`+` 视为空格）。
fn percent_decode(input: &str, plus_as_space: bool) -> Option<String> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let high = *bytes.get(index + 1)?;
                let low = *bytes.get(index + 2)?;
                let value = hex_value(high)? * 16 + hex_value(low)?;
                output.push(value);
                index += 3;
            }
            b'+' if plus_as_space => {
                output.push(b' ');
                index += 1;
            }
            byte => {
                output.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(output).ok()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_uri_component(value: &str) -> Option<String> {
    if !value.contains('%') {
        return None;
    }
    let decoded = percent_decode(value, false)?;
    (decoded != value).then_some(decoded)
}

fn expand_decoded_candidates(value: &str) -> Vec<String> {
    let mut candidates = vec![value.to_owned()];
    let mut current = value.to_owned();
    for _ in 0..3 {
        let Some(decoded) = decode_uri_component(&current) else {
            break;
        };
        if candidates.contains(&decoded) {
            break;
        }
        candidates.push(decoded.clone());
        current = decoded;
    }
    candidates
}

fn build_arg_candidates(args: &[String]) -> Vec<String> {
    let mut candidates = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut add = |value: String| {
        if seen.insert(value.clone()) {
            candidates.push(value);
        }
    };
    for arg in args {
        add(arg.clone());
    }
    for start in 0..args.len() {
        let mut joined = String::new();
        for (offset, arg) in args[start..].iter().take(5).enumerate() {
            joined.push_str(arg);
            if offset > 0 {
                add(joined.clone());
            }
        }
    }
    candidates
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn extract_from_candidate(value: &str) -> Option<String> {
    let mut trimmed = value.trim();
    if let Some(stripped) = trimmed
        .strip_prefix('"')
        .or_else(|| trimmed.strip_prefix('\''))
    {
        trimmed = stripped;
    }
    if let Some(stripped) = trimmed
        .strip_suffix('"')
        .or_else(|| trimmed.strip_suffix('\''))
    {
        trimmed = stripped;
    }
    let lowercase = trimmed.to_ascii_lowercase();
    let bytes = trimmed.as_bytes();
    let lower_bytes = lowercase.as_bytes();
    let mut search_from = 0;
    while let Some(relative) = lowercase[search_from..].find("nibi:") {
        let index = search_from + relative;
        let boundary_ok = index == 0 || !is_word_byte(bytes[index - 1]);
        if boundary_ok {
            let mut end = index + 5;
            if bytes.get(end) == Some(&b'/') {
                end += 1;
                if bytes.get(end) == Some(&b'/') {
                    end += 1;
                }
            }
            let token_start = end;
            while end < bytes.len()
                && !matches!(
                    bytes[end],
                    b' ' | b'\t' | b'\n' | b'\r' | b'"' | b'\'' | b'<' | b'>'
                )
            {
                end += 1;
            }
            if end > token_start {
                let raw = &trimmed[index..end];
                return Some(normalize_deep_link_token(raw));
            }
        }
        search_from = index + 5;
        if search_from >= lower_bytes.len() {
            break;
        }
    }
    None
}

fn normalize_deep_link_token(raw: &str) -> String {
    let mut output = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'&'
            && index + 4 < bytes.len()
            && bytes[index..index + 4].eq_ignore_ascii_case(b"&amp")
            && bytes.get(index + 4) == Some(&b';')
        {
            output.push('&');
            index += 5;
            continue;
        }
        if bytes[index] == b'\\'
            && bytes
                .get(index + 1)
                .is_some_and(|next| matches!(next, b'&' | b'=' | b'?' | b':' | b'/'))
        {
            output.push(bytes[index + 1] as char);
            index += 2;
            continue;
        }
        let ch = raw[index..].chars().next().expect("valid utf-8 boundary");
        output.push(ch);
        index += ch.len_utf8();
    }
    output
}

fn is_complete_deep_link_url(url: &str) -> bool {
    let Some(parsed) = ParsedNibiUrl::parse(url) else {
        return false;
    };
    let (host, path) = parsed.host_and_path();
    let has = |key: &str| {
        query_values(parsed.query)
            .iter()
            .any(|(name, _)| name == key)
    };
    match host.as_str() {
        "oauth" if path == "/callback" => has("state"),
        "payment" if path == "/callback" => has("provider") && has("channel") && has("status"),
        "workspace" if path == "/open" => has("path"),
        "share" if parsed.host == "share" && path == "/import" => query_values(parsed.query)
            .iter()
            .find(|(name, _)| name == "code")
            .is_some_and(|(_, value)| is_valid_share_code(value.trim())),
        _ => true,
    }
}

pub fn extract_deep_link_url_from_args(args: &[String]) -> Option<String> {
    let mut fallback = None;
    for arg in build_arg_candidates(args) {
        for candidate in expand_decoded_candidates(&arg) {
            let Some(link) = extract_from_candidate(&candidate) else {
                continue;
            };
            if is_complete_deep_link_url(&link) {
                return Some(link);
            }
            if fallback.is_none() {
                fallback = Some(link);
            }
        }
    }
    fallback
}

fn trim_arg_value(value: &str) -> String {
    let trimmed = value.trim();
    let first = trimmed.as_bytes().first().copied();
    let last = trimmed.as_bytes().last().copied();
    if matches!(first, Some(b'"' | b'\'')) && first == last && trimmed.len() >= 2 {
        return trimmed[1..trimmed.len() - 1].to_owned();
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[bytes.len() - 1], b'"' | b'\'')
    {
        let interior = &trimmed[2..trimmed.len() - 1];
        if interior.is_empty() || interior.starts_with('\\') {
            return format!("{}\\", &trimmed[..trimmed.len() - 1]);
        }
    }
    trimmed.to_owned()
}

pub fn extract_open_workspace_path_from_args(args: &[String]) -> Option<String> {
    for (index, arg) in args.iter().enumerate() {
        if arg == OPEN_WORKSPACE_ARG {
            if let Some(value) = args.get(index + 1) {
                let path = trim_arg_value(value);
                if !path.is_empty() {
                    return Some(path);
                }
            }
            continue;
        }
        if let Some(value) = arg.strip_prefix(&format!("{OPEN_WORKSPACE_ARG}=")) {
            let path = trim_arg_value(value);
            if !path.is_empty() {
                return Some(path);
            }
        }
    }
    None
}

/// Electron 在探测文件系统之前就拒绝 UNC / 网络路径，避免确认框之前的挂起或探测副作用。
pub fn is_network_workspace_path(raw: &str) -> bool {
    raw.starts_with(r"\\") || raw.starts_with("//")
}

/// 本地绝对目录校验（与 Electron `isValidLocalWorkspaceDirectory` 对齐：非空、无 NUL、
/// 非 UNC/网络路径、绝对路径、目录存在）。
pub fn is_valid_local_workspace_directory(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || is_network_workspace_path(trimmed) {
        return false;
    }
    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return false;
    }
    std::fs::metadata(path)
        .map(|metadata| metadata.is_dir())
        .unwrap_or(false)
}

fn query_param_owned(query: &str, key: &str) -> Option<String> {
    query_values(query)
        .into_iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn extracts_deep_links_in_supported_route_shapes() {
        let oauth = extract_deep_link_url_from_args(&args(&[
            "nibi-desktop-gpui.exe",
            "nibi://oauth/callback?state=abc&code=xyz",
        ]))
        .expect("oauth link");
        assert!(matches!(
            DeepLinkRoute::parse(&oauth),
            DeepLinkRoute::OAuthCallback { state: Some(ref state), code: Some(ref code), .. }
                if state == "abc" && code == "xyz"
        ));

        for raw in [
            "nibi:/oauth/callback?state=one",
            "nibi:oauth/callback?state=two",
        ] {
            let route = DeepLinkRoute::parse(raw);
            assert!(
                matches!(route, DeepLinkRoute::OAuthCallback { state: Some(_), .. }),
                "{raw}: {route:?}"
            );
        }

        let payment =
            DeepLinkRoute::parse("nibi://payment/callback?provider=alipay&channel=web&status=paid");
        assert!(matches!(
            payment,
            DeepLinkRoute::PaymentCallback {
                provider: Some(_),
                channel: Some(_),
                status: Some(_),
                ..
            }
        ));

        let workspace = DeepLinkRoute::parse("nibi://workspace/open?path=C%3A%5Cwork%20dir");
        assert!(matches!(
            workspace,
            DeepLinkRoute::WorkspaceOpen { path: Some(ref path), .. } if path == r"C:\work dir"
        ));

        let share = DeepLinkRoute::parse("nibi://share/import?code=Ab_1-2.~");
        assert!(matches!(
            share,
            DeepLinkRoute::ShareImport { code: Some(ref code), .. } if code == "Ab_1-2.~"
        ));
        assert!(matches!(
            DeepLinkRoute::parse("nibi://share/import?code=bad/code"),
            DeepLinkRoute::ShareImport { code: None, .. }
        ));
        assert!(matches!(
            DeepLinkRoute::parse("nibi:/share/import?code=abc"),
            DeepLinkRoute::Unknown { .. }
        ));
    }

    #[test]
    fn splits_and_decodes_deep_link_candidates_like_electron() {
        let split = extract_deep_link_url_from_args(&args(&[
            "nibi-desktop-gpui.exe",
            "nibi://oauth/callback?sta",
            "te=deep%20state&code=abc",
        ]))
        .expect("split link");
        let DeepLinkRoute::OAuthCallback { state, .. } = DeepLinkRoute::parse(&split) else {
            panic!("expected oauth: {split}");
        };
        assert_eq!(state.as_deref(), Some("deep state"));

        let encoded = "nibi%3A%2F%2Fworkspace%2Fopen%3Fpath%3DC%253A%255Cwork";
        let decoded = extract_deep_link_url_from_args(&args(&[encoded])).expect("encoded link");
        assert!(matches!(
            DeepLinkRoute::parse(&decoded),
            DeepLinkRoute::WorkspaceOpen { path: Some(ref path), .. } if path == r"C:\work"
        ));

        let inline = extract_deep_link_url_from_args(&args(&[
            "exe",
            "--open-url=nibi://share/import?code=xyz",
        ]))
        .expect("inline link");
        assert_eq!(inline, "nibi://share/import?code=xyz");

        let escaped = extract_deep_link_url_from_args(&args(&[
            "exe",
            r"nibi://payment/callback\?provider=a\&channel=b\&status=paid",
        ]))
        .expect("escaped link");
        assert!(escaped.contains("provider=a&channel=b&status=paid"));
    }

    #[test]
    fn prefers_complete_deep_link_over_earlier_incomplete_candidate() {
        let extracted = extract_deep_link_url_from_args(&args(&[
            "exe",
            "nibi://oauth/callback?code=missing-state",
            "nibi://share/import?code=complete",
        ]))
        .expect("link");
        assert_eq!(extracted, "nibi://share/import?code=complete");

        let fallback = extract_deep_link_url_from_args(&args(&[
            "exe",
            "nibi://oauth/callback?code=missing-state",
        ]))
        .expect("fallback link");
        assert_eq!(fallback, "nibi://oauth/callback?code=missing-state");
    }

    #[test]
    fn extracts_open_workspace_from_argv_without_url_decoding() {
        assert_eq!(
            extract_open_workspace_path_from_args(&args(&[
                "exe",
                "--open-workspace",
                "C:\\My Work\\a%20b",
            ])),
            Some("C:\\My Work\\a%20b".to_owned())
        );
        assert_eq!(
            extract_open_workspace_path_from_args(&args(
                &["exe", "--open-workspace=\"/tmp/a b\"",]
            )),
            Some("/tmp/a b".to_owned())
        );
        assert_eq!(
            extract_open_workspace_path_from_args(&args(&["exe", "--open-workspace=C:\""])),
            Some("C:\\".to_owned())
        );
        assert_eq!(
            extract_open_workspace_path_from_args(&args(&[
                "exe",
                "--open-workspace",
                "",
                "--open-workspace=D:\\repo\\"
            ])),
            Some("D:\\repo\\".to_owned())
        );
        let request = LaunchRequest::from_args(&args(&[
            "exe",
            "--open-url=nibi://share/import?code=xyz",
            "--open-workspace",
            "/tmp/project",
        ]));
        assert_eq!(
            request.deep_link.as_deref(),
            Some("nibi://share/import?code=xyz")
        );
        assert_eq!(request.open_workspace.as_deref(), Some("/tmp/project"));
        let round_trip = LaunchRequest::from_json(&request.to_json());
        assert_eq!(round_trip, request);
    }

    #[test]
    fn validates_local_absolute_directories_and_rejects_network_paths() {
        assert!(is_network_workspace_path(r"\\server\share"));
        assert!(is_network_workspace_path("//server/share"));
        assert!(!is_network_workspace_path("/tmp/project"));

        let dir = std::env::temp_dir();
        let dir_text = dir.to_string_lossy();
        assert!(is_valid_local_workspace_directory(&dir_text));
        assert!(!is_valid_local_workspace_directory(""));
        assert!(!is_valid_local_workspace_directory("relative/path"));
        assert!(!is_valid_local_workspace_directory(r"\\server\share"));
        let missing = dir.join("nibi-gpui-missing-workspace-dir-xyz");
        let _ = std::fs::remove_dir_all(&missing);
        assert!(!is_valid_local_workspace_directory(
            &missing.to_string_lossy()
        ));
    }
}
