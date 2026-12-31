//! 强制升级门禁与磁盘 LKG（Last-Known-Good）（W2-11）。
//!
//! 对齐 `packages/desktop/src/main/forceUpdateGuard.ts` 与 `forceUpdateLkg.ts`：
//! - 请求 `GET <origin>/api/v1/client/configs?app_version=<ver>&platform=<os>-<arch>`，
//!   2 秒超时、1 MiB 响应体上限、校验 `code == 0` 后提取 `data.configs.forceUpdate.minimalVersion`；
//! - 仅在成功解析 `code == 0` 时原子写入 `<config_dir>/force-update-lkg.json`（Unix `0600`）；
//! - 仅在网络失败/超时/异常响应时读取 LKG，7 天有效期内要求强更才阻断，过期或缺失保持 fail-open；
//! - 强更命中后提供当前版本 vs 最低版本信息、手动升级落地页 URL（`<origin>/cn` 或 `<origin>/en`）。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::http::{HttpRequest, HttpTransport};
use crate::i18n::Locale;
use crate::updater::{DEFAULT_GITHUB_RELEASES_PAGE_URL, compare_semver};

pub const NIBI_CLIENT_CONFIG_API_PATH: &str = "/api/v1/client/configs";
pub const FORCE_UPDATE_CONFIG_TIMEOUT_SECS: u64 = 2;
pub const FORCE_UPDATE_MAX_RESPONSE_BYTES: usize = 1024 * 1024;
pub const FORCE_UPDATE_LKG_FILENAME: &str = "force-update-lkg.json";
pub const FORCE_UPDATE_LKG_MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForceUpdateRequirement {
    pub current_version: String,
    pub minimal_version: String,
    pub from_lkg: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredForceUpdateLkg {
    version: u32,
    minimal_version: Option<String>,
    fetched_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForceUpdateLkg {
    pub minimal_version: Option<String>,
    pub fetched_at: i64,
    pub fresh: bool,
}

pub fn resolve_force_update_config_url(
    endpoint_origin: &str,
    current_version: &str,
    platform: &str,
) -> Result<String, String> {
    let origin = endpoint_origin.trim().trim_end_matches('/');
    if origin.is_empty() {
        return Err("未配置强制升级端点，已跳过中心化强更检查".to_owned());
    }
    let mut url = Url::parse(&format!("{origin}{NIBI_CLIENT_CONFIG_API_PATH}"))
        .map_err(|error| format!("构造强更配置 URL 失败：{error}"))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("app_version", current_version.trim());
        pairs.append_pair("platform", platform.trim());
    }
    Ok(url.to_string())
}

pub fn resolve_force_update_download_url(endpoint_origin: &str, locale: Locale) -> String {
    let origin = endpoint_origin.trim().trim_end_matches('/');
    if origin.is_empty() {
        return format!("{DEFAULT_GITHUB_RELEASES_PAGE_URL}/latest");
    }
    match crate::i18n::to_zh_or_en_locale(locale) {
        Locale::ZhCn => format!("{origin}/cn"),
        _ => format!("{origin}/en"),
    }
}

pub fn resolve_force_update_requirement(
    current_version: &str,
    minimal_version: Option<&str>,
    from_lkg: bool,
) -> Option<ForceUpdateRequirement> {
    let minimal = minimal_version?.trim();
    if minimal.is_empty() {
        return None;
    }
    let ord = compare_semver(current_version, minimal)?;
    if ord != std::cmp::Ordering::Less {
        return None;
    }
    Some(ForceUpdateRequirement {
        current_version: current_version.trim().to_owned(),
        minimal_version: minimal.to_owned(),
        from_lkg,
    })
}

fn minimal_version_from_config_object(config: &Value) -> Option<String> {
    config
        .get("forceUpdate")
        .and_then(|v| v.get("minimalVersion"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// 解析 `/api/v1/client/configs` 响应体：存在数字 `code` 时仅 `code == 0` 才可信。
pub fn extract_minimal_version_from_response(value: &Value) -> Result<Option<String>, String> {
    let Some(obj) = value.as_object() else {
        return Err("强更配置响应不是 JSON 对象".to_owned());
    };
    if let Some(code) = obj.get("code").and_then(Value::as_i64)
        && code != 0
    {
        return Err(format!("NIBI client config 返回非零状态码：{code}"));
    }
    let from_data = obj
        .get("data")
        .and_then(|d| d.get("configs"))
        .and_then(minimal_version_from_config_object);
    Ok(from_data.or_else(|| minimal_version_from_config_object(value)))
}

pub fn lkg_file_path(config_dir: &Path) -> PathBuf {
    config_dir.join(FORCE_UPDATE_LKG_FILENAME)
}

pub fn read_force_update_lkg(config_dir: &Path, now_ms: i64) -> Option<ForceUpdateLkg> {
    let raw = fs::read_to_string(lkg_file_path(config_dir)).ok()?;
    let parsed: StoredForceUpdateLkg = serde_json::from_str(&raw).ok()?;
    if parsed.version != 1 || parsed.fetched_at <= 0 {
        return None;
    }
    let age = now_ms - parsed.fetched_at;
    Some(ForceUpdateLkg {
        minimal_version: parsed
            .minimal_version
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        fetched_at: parsed.fetched_at,
        fresh: (0..=FORCE_UPDATE_LKG_MAX_AGE_MS).contains(&age),
    })
}

pub fn write_force_update_lkg(
    config_dir: &Path,
    minimal_version: Option<&str>,
    now_ms: i64,
) -> Result<(), String> {
    let stored = StoredForceUpdateLkg {
        version: 1,
        minimal_version: minimal_version
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        fetched_at: now_ms,
    };
    fs::create_dir_all(config_dir).map_err(|error| format!("创建强更 LKG 目录失败：{error}"))?;
    let target = lkg_file_path(config_dir);
    let tmp = config_dir.join(format!(
        "{FORCE_UPDATE_LKG_FILENAME}.{}.{now_ms}.tmp",
        std::process::id()
    ));
    let body = format!(
        "{}\n",
        serde_json::to_string(&stored).map_err(|error| format!("序列化强更 LKG 失败：{error}"))?
    );
    // 原因：先写入再 chmod 存在短暂默认 umask 权限窗口，且先 remove 目标会在 rename 失败时破坏已有 LKG。
    // 修复：Unix 上创建临时文件时直接以 0600 打开并显式校验错误；通过 fs::rename 原子替换目标。
    {
        use std::io::Write as _;
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp)
            .map_err(|error| format!("创建强更 LKG 临时文件失败：{error}"))?;
        file.write_all(body.as_bytes()).map_err(|error| {
            let _ = fs::remove_file(&tmp);
            format!("写入强更 LKG 临时文件失败：{error}")
        })?;
        file.sync_all().map_err(|error| {
            let _ = fs::remove_file(&tmp);
            format!("刷盘强更 LKG 临时文件失败：{error}")
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).map_err(|error| {
                let _ = fs::remove_file(&tmp);
                format!("设置强更 LKG 临时文件权限失败：{error}")
            })?;
        }
    }
    fs::rename(&tmp, &target).map_err(|error| {
        let _ = fs::remove_file(&tmp);
        format!("原子提交强更 LKG 失败：{error}")
    })
}

/// 查询远端强更配置并维护磁盘 LKG；未配置自建端点时默认静默跳过（零网络请求、不读旧 LKG），
/// 配置了自建端点且网络失败/异常时按新鲜 LKG 降级，无有效 LKG 则 fail-open。
pub fn evaluate_force_update(
    transport: &dyn HttpTransport,
    endpoint_origin: &str,
    current_version: &str,
    platform: &str,
    config_dir: Option<&Path>,
    now_ms: i64,
) -> Option<ForceUpdateRequirement> {
    if endpoint_origin.trim().is_empty() {
        return None;
    }
    let remote_result = (|| -> Result<Option<String>, String> {
        let url = resolve_force_update_config_url(endpoint_origin, current_version, platform)?;
        let request = HttpRequest::get(url).timeout(FORCE_UPDATE_CONFIG_TIMEOUT_SECS);
        let response = transport.execute(&request)?;
        if !(200..300).contains(&response.status) {
            return Err(format!("强更配置请求返回 HTTP {}", response.status));
        }
        if response.body.len() > FORCE_UPDATE_MAX_RESPONSE_BYTES {
            return Err("强更配置响应体超过 1 MiB 上限".to_owned());
        }
        let json_val: Value = serde_json::from_slice(&response.body)
            .map_err(|error| format!("强更配置响应不是合法 JSON：{error}"))?;
        extract_minimal_version_from_response(&json_val)
    })();

    match remote_result {
        Ok(minimal_version) => {
            if let Some(dir) = config_dir
                && let Err(error) = write_force_update_lkg(dir, minimal_version.as_deref(), now_ms)
            {
                crate::logging::warn("force-update", &error);
            }
            resolve_force_update_requirement(current_version, minimal_version.as_deref(), false)
        }
        Err(error) => {
            if let Some(dir) = config_dir
                && let Some(lkg) = read_force_update_lkg(dir, now_ms)
                && lkg.fresh
                && let Some(req) = resolve_force_update_requirement(
                    current_version,
                    lkg.minimal_version.as_deref(),
                    true,
                )
            {
                crate::logging::warn(
                    "force-update",
                    &format!(
                        "远端配置读取失败（{error}），按新鲜 LKG 执行强更裁决 minimal={}",
                        req.minimal_version
                    ),
                );
                return Some(req);
            }
            crate::logging::warn(
                "force-update",
                &format!("读取远端强制升级配置失败，按 fail-open 跳过校验：{error}"),
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HttpResponse;
    use std::sync::Mutex;

    struct FakeTransport {
        response: Mutex<Result<HttpResponse, String>>,
    }

    impl FakeTransport {
        fn ok_json(status: u16, body: &str) -> Self {
            Self {
                response: Mutex::new(Ok(HttpResponse {
                    status,
                    headers: Vec::new(),
                    body: body.as_bytes().to_vec(),
                })),
            }
        }

        fn err(msg: &str) -> Self {
            Self {
                response: Mutex::new(Err(msg.to_owned())),
            }
        }
    }

    impl HttpTransport for FakeTransport {
        fn execute(&self, _request: &HttpRequest) -> Result<HttpResponse, String> {
            self.response.lock().unwrap().clone()
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nibi-fu-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_client_config_and_rejects_nonzero_code() {
        let ok = serde_json::json!({
            "code": 0,
            "data": { "configs": { "forceUpdate": { "minimalVersion": "4.5" } } }
        });
        assert_eq!(
            extract_minimal_version_from_response(&ok)
                .unwrap()
                .as_deref(),
            Some("4.5")
        );

        let bad = serde_json::json!({
            "code": 500,
            "data": { "configs": { "forceUpdate": { "minimalVersion": "9.0.0" } } }
        });
        assert!(extract_minimal_version_from_response(&bad).is_err());

        let req = resolve_force_update_requirement("4.3.0", Some("4.5"), false).unwrap();
        assert_eq!(req.minimal_version, "4.5");
        assert!(resolve_force_update_requirement("4.5.0", Some("4.5"), false).is_none());
    }

    #[test]
    fn lkg_writes_on_success_blocks_offline_when_fresh_and_expires_after_7_days() {
        let dir = temp_dir("lkg");
        let now = 1_800_000_000_000i64;
        let ok_transport = FakeTransport::ok_json(
            200,
            r#"{"code":0,"data":{"configs":{"forceUpdate":{"minimalVersion":"4.4.0"}}}}"#,
        );
        let req = evaluate_force_update(
            &ok_transport,
            "https://updates.example.com",
            "4.3.0",
            "linux-x86_64",
            Some(&dir),
            now,
        )
        .expect("must require update");
        assert!(!req.from_lkg);
        assert_eq!(req.minimal_version, "4.4.0");

        // 离线后 1 天内仍用新鲜 LKG 拦截
        let offline = FakeTransport::err("timeout");
        let from_lkg = evaluate_force_update(
            &offline,
            "https://updates.example.com",
            "4.3.0",
            "linux-x86_64",
            Some(&dir),
            now + 86_400_000,
        )
        .expect("fresh lkg blocks");
        assert!(from_lkg.from_lkg);
        assert_eq!(from_lkg.minimal_version, "4.4.0");

        // 超过 7 天 LKG 过期 → fail-open
        let expired = evaluate_force_update(
            &offline,
            "https://updates.example.com",
            "4.3.0",
            "linux-x86_64",
            Some(&dir),
            now + FORCE_UPDATE_LKG_MAX_AGE_MS + 1,
        );
        assert!(expired.is_none());

        // HTTP 500 或非零 code 不污染已有 LKG
        let bad_http = FakeTransport::ok_json(500, "internal error");
        let still_lkg = evaluate_force_update(
            &bad_http,
            "https://updates.example.com",
            "4.3.0",
            "linux-x86_64",
            Some(&dir),
            now + 1000,
        )
        .expect("500 keeps existing fresh lkg");
        assert!(still_lkg.from_lkg);

        // 未配置自建端点时默认静默关闭（即使存在新鲜 LKG 也不阻断、不发网络请求）
        let skipped = evaluate_force_update(
            &ok_transport,
            "",
            "4.3.0",
            "linux-x86_64",
            Some(&dir),
            now + 1000,
        );
        assert!(skipped.is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_config_and_localized_manual_download_urls() {
        assert!(resolve_force_update_config_url("", "4.3.0", "windows-x86_64").is_err());
        assert_eq!(
            resolve_force_update_download_url("", Locale::ZhCn),
            "https://github.com/Ebonyhtx/nibi-client/releases/latest"
        );
        let cfg = resolve_force_update_config_url(
            "https://updates.example.com/",
            "4.3.0",
            "windows-x86_64",
        )
        .unwrap();
        assert!(cfg.starts_with("https://updates.example.com/api/v1/client/configs?"));
        assert!(cfg.contains("app_version=4.3.0"));
        assert!(cfg.contains("platform=windows-x86_64"));
        assert_eq!(
            resolve_force_update_download_url("https://updates.example.com", Locale::ZhCn),
            "https://updates.example.com/cn"
        );
        assert_eq!(
            resolve_force_update_download_url("https://updates.example.com", Locale::EnUs),
            "https://updates.example.com/en"
        );
    }
}
