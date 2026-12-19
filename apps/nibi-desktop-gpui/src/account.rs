//! NIBI 账号面板的数据解析与本地凭据探测。
//!
//! 登录/退出通过 `nibi-rs login --no-browser --json` 与 `nibi-rs logout --json`
//! 子进程完成（复用内核的 Device Flow、代理出口与本地加密凭据）；本模块只解析结果并
//! 判断本机是否已有账号凭据文件（不读取或输出任何密钥内容）。

use std::path::PathBuf;

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginOutcome {
    pub user_label: String,
    pub email: Option<String>,
    pub membership_plan: Option<String>,
    pub membership_status: Option<String>,
    pub membership_expires_at: Option<String>,
    pub license_expires_at: Option<String>,
    pub warnings: Vec<String>,
    pub credentials_path: Option<String>,
}

impl LoginOutcome {
    pub fn membership_label(&self) -> String {
        let status = self
            .membership_status
            .as_deref()
            .map(|status| match status {
                "active" => "有效",
                "expired" => "已过期",
                "unknown" => "未知",
                other => other,
            });
        match (self.membership_plan.as_deref(), status) {
            (Some(plan), Some(status)) => format!("会员：{plan}（{status}）"),
            (Some(plan), None) => format!("会员：{plan}"),
            (None, Some(status)) => format!("会员：{status}"),
            (None, None) => "会员：未知".to_owned(),
        }
    }

    pub fn expiry_label(&self) -> Option<String> {
        self.license_expires_at
            .as_deref()
            .filter(|value| !value.is_empty())
            .map(|value| format!("授权到期：{value}"))
            .or_else(|| {
                self.membership_expires_at
                    .as_deref()
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("会员到期：{value}"))
            })
    }
}

fn non_empty<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key]
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

pub fn parse_login_result(text: &str) -> Result<LoginOutcome, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|error| format!("解析登录结果失败：{error}"))?;
    if non_empty(&value, "status") != Some("signed_in") {
        return Err("登录结果缺少 signed_in 状态".to_owned());
    }
    let account = &value["account"];
    let name = non_empty(account, "name");
    let email = non_empty(account, "email").map(str::to_owned);
    let user_id = non_empty(account, "user_id");
    let user_label = name
        .or(email.as_deref())
        .or(user_id)
        .unwrap_or("NIBI")
        .to_owned();
    let membership = &value["membership"];
    let warnings = value["warnings"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok(LoginOutcome {
        user_label,
        email,
        membership_plan: non_empty(membership, "plan").map(str::to_owned),
        membership_status: non_empty(membership, "status").map(str::to_owned),
        membership_expires_at: non_empty(membership, "expiresAt").map(str::to_owned),
        license_expires_at: non_empty(&value, "licenseExpiresAt").map(str::to_owned),
        warnings,
        credentials_path: non_empty(&value, "credentialsPath").map(str::to_owned),
    })
}

pub fn parse_logout_result(text: &str) -> Result<Option<String>, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|error| format!("解析退出结果失败：{error}"))?;
    if non_empty(&value, "status") != Some("signed_out") {
        return Err("退出结果缺少 signed_out 状态".to_owned());
    }
    Ok(non_empty(&value, "credentialsPath").map(str::to_owned))
}

fn home_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("USERPROFILE").map(PathBuf::from)
    } else {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

fn credential_path_for(home: &std::path::Path, data_base: Option<&str>) -> PathBuf {
    let base = data_base
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.to_path_buf());
    base.join(".nibi/v2/credentials.json")
}

pub fn credentials_path() -> Option<PathBuf> {
    let home = home_dir()?;
    let data_base = std::env::var("NIBI_DATA_BASE_DIR").ok();
    Some(credential_path_for(&home, data_base.as_deref()))
}

/// 本机凭据文件里是否已有 NIBI 账号条目（不读取令牌内容，只判断键是否存在）。
pub fn local_credentials_present() -> bool {
    let Some(path) = credentials_path() else {
        return false;
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return false;
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    ["oauth:nibi:user_info", "oauth:nibi:access_token"]
        .iter()
        .any(|key| {
            map.get(*key)
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
        })
}

pub fn open_url(url: &str) -> Result<(), String> {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("只能打开 http(s) 链接".to_owned());
    }
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("rundll32");
        command.args(["url.dll,FileProtocolHandler", url]);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000);
    }
    command
        .spawn()
        .map(drop)
        .map_err(|error| format!("打开浏览器失败：{error}"))
}

#[cfg(test)]
mod tests {
    use super::{LoginOutcome, credential_path_for, parse_login_result, parse_logout_result};
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn parses_signed_in_result_and_membership() {
        let outcome = parse_login_result(
            &json!({
                "status": "signed_in",
                "account": {"user_id": "u1", "name": "Nibi User", "email": "u@example.com"},
                "membership": {"plan": "pro", "status": "active", "expiresAt": "2027-01-01T00:00:00Z"},
                "licenseExpiresAt": "2027-01-01T00:00:00Z",
                "credentialsPath": "/home/u/.nibi/v2/credentials.json",
                "warnings": [" license sync delayed ", ""]
            })
            .to_string(),
        )
        .expect("login result");
        assert_eq!(outcome.user_label, "Nibi User");
        assert_eq!(outcome.email.as_deref(), Some("u@example.com"));
        assert_eq!(outcome.membership_label(), "会员：pro（有效）");
        assert_eq!(
            outcome.expiry_label().as_deref(),
            Some("授权到期：2027-01-01T00:00:00Z")
        );
        assert_eq!(outcome.warnings, vec!["license sync delayed"]);
        assert!(parse_login_result("not json").is_err());
        assert!(parse_login_result(&json!({"status": "signed_out"}).to_string()).is_err());

        let minimal = parse_login_result(
            &json!({"status": "signed_in", "account": {"user_id": "u2"}, "membership": null})
                .to_string(),
        )
        .expect("minimal");
        assert_eq!(minimal.user_label, "u2");
        assert_eq!(minimal.membership_label(), "会员：未知");
        let empty = LoginOutcome {
            user_label: "NIBI".to_owned(),
            email: None,
            membership_plan: None,
            membership_status: Some("expired".to_owned()),
            membership_expires_at: Some("2026-01-01".to_owned()),
            license_expires_at: None,
            warnings: Vec::new(),
            credentials_path: None,
        };
        assert_eq!(empty.membership_label(), "会员：已过期");
        assert_eq!(
            empty.expiry_label().as_deref(),
            Some("会员到期：2026-01-01")
        );
    }

    #[test]
    fn parses_logout_result_and_credentials_path() {
        assert_eq!(
            parse_logout_result(
                &json!({"status": "signed_out", "credentialsPath": "/c.json"}).to_string()
            )
            .expect("logout"),
            Some("/c.json".to_owned())
        );
        assert!(parse_logout_result(&json!({"status": "signed_in"}).to_string()).is_err());
        assert_eq!(
            credential_path_for(Path::new("/home/u"), None),
            Path::new("/home/u/.nibi/v2/credentials.json")
        );
        assert_eq!(
            credential_path_for(Path::new("/home/u"), Some(" /data/base ")),
            Path::new("/data/base/.nibi/v2/credentials.json")
        );
    }
}
