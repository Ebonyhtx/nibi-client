//! Chrome 浏览器数据导入（W2-08）：Profile 发现、Cookie 快照与跨平台解密、导入目标写入。
//! 只迁移 Cookie（以及由宿主另行处理的 LocalStorage）；不读取历史、书签、密码。
//! Cookie 值与解密材料只在内存中使用，绝不写入日志或持久化结果。

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use serde_json::{Value, json};

use crate::browser::{
    BrowserViewportPreference, SitePermissionSnapshot, SitePermissionStore, SitePermissionValue,
};

pub const COOKIE_IMPORT_CONCURRENCY: usize = 32;
const CHROME_EPOCH_OFFSET_MICROSECONDS: i64 = 11_644_473_600_000_000;
const IMPORTED_SESSION_COOKIE_MAX_AGE_SECONDS: i64 = 400 * 24 * 60 * 60;
const DATABASE_SNAPSHOT_COPY_ATTEMPTS: usize = 3;
const PROFILE_DIRECTORY_PATTERN_PREFIX: &str = "Profile ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeBrowserKind {
    Chrome,
    ChromeBeta,
    ChromeDev,
    ChromeCanary,
    ChromeForTesting,
    Chromium,
}

impl ChromeBrowserKind {
    pub const ALL: [Self; 6] = [
        Self::Chrome,
        Self::ChromeBeta,
        Self::ChromeDev,
        Self::ChromeCanary,
        Self::ChromeForTesting,
        Self::Chromium,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::ChromeBeta => "chrome-beta",
            Self::ChromeDev => "chrome-dev",
            Self::ChromeCanary => "chrome-canary",
            Self::ChromeForTesting => "chrome-for-testing",
            Self::Chromium => "chromium",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromePlatform {
    Windows,
    MacOs,
    Linux,
}

impl ChromePlatform {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChromeInstallationCandidate {
    pub browser: ChromeBrowserKind,
    pub user_data_dir: PathBuf,
    pub executable_paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChromeDiscoveryEnv {
    pub platform: ChromePlatform,
    pub home_dir: PathBuf,
    pub local_app_data: Option<PathBuf>,
    pub program_files: Vec<PathBuf>,
    pub config_root: PathBuf,
    pub chrome_executable_override: Option<PathBuf>,
    pub chrome_user_data_dir: Option<PathBuf>,
}

impl ChromeDiscoveryEnv {
    pub fn from_process() -> Self {
        let platform = ChromePlatform::current();
        let home_dir = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_default();
        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| {
                (platform == ChromePlatform::Windows)
                    .then(|| home_dir.join("AppData").join("Local"))
            });
        let program_files = std::env::var_os("PROGRAMFILES")
            .map(PathBuf::from)
            .into_iter()
            .chain(std::env::var_os("PROGRAMFILES(X86)").map(PathBuf::from))
            .chain(local_app_data.clone())
            .collect();
        let config_root = std::env::var_os("CHROME_CONFIG_HOME")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".config"));
        let chrome_executable_override = std::env::var_os("CHROME_PATH")
            .or_else(|| std::env::var_os("CHROME_EXECUTABLE"))
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let chrome_user_data_dir = std::env::var_os("CHROME_USER_DATA_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        Self {
            platform,
            home_dir,
            local_app_data,
            program_files,
            config_root,
            chrome_executable_override,
            chrome_user_data_dir,
        }
    }
}

fn windows_product_parts(browser: ChromeBrowserKind) -> &'static [&'static str] {
    match browser {
        ChromeBrowserKind::Chrome => &["Google", "Chrome"],
        ChromeBrowserKind::ChromeBeta => &["Google", "Chrome Beta"],
        ChromeBrowserKind::ChromeDev => &["Google", "Chrome Dev"],
        ChromeBrowserKind::ChromeCanary => &["Google", "Chrome SxS"],
        ChromeBrowserKind::ChromeForTesting => &["Google", "Chrome for Testing"],
        ChromeBrowserKind::Chromium => &["Chromium"],
    }
}

fn mac_product_directory(browser: ChromeBrowserKind) -> &'static str {
    match browser {
        ChromeBrowserKind::Chrome => "Chrome",
        ChromeBrowserKind::ChromeBeta => "Chrome Beta",
        ChromeBrowserKind::ChromeDev => "Chrome Dev",
        ChromeBrowserKind::ChromeCanary => "Chrome Canary",
        ChromeBrowserKind::ChromeForTesting => "Chrome for Testing",
        ChromeBrowserKind::Chromium => "Chromium",
    }
}

fn mac_application_name(browser: ChromeBrowserKind) -> &'static str {
    match browser {
        ChromeBrowserKind::Chrome => "Google Chrome",
        ChromeBrowserKind::ChromeBeta => "Google Chrome Beta",
        ChromeBrowserKind::ChromeDev => "Google Chrome Dev",
        ChromeBrowserKind::ChromeCanary => "Google Chrome Canary",
        ChromeBrowserKind::ChromeForTesting => "Google Chrome for Testing",
        ChromeBrowserKind::Chromium => "Chromium",
    }
}

fn linux_product_directory(browser: ChromeBrowserKind) -> &'static str {
    match browser {
        ChromeBrowserKind::Chrome => "google-chrome",
        ChromeBrowserKind::ChromeBeta => "google-chrome-beta",
        ChromeBrowserKind::ChromeDev => "google-chrome-unstable",
        ChromeBrowserKind::ChromeCanary => "google-chrome-canary",
        ChromeBrowserKind::ChromeForTesting => "google-chrome-for-testing",
        ChromeBrowserKind::Chromium => "chromium",
    }
}

fn linux_executable_paths(browser: ChromeBrowserKind) -> Vec<PathBuf> {
    let paths: &[&str] = match browser {
        ChromeBrowserKind::Chrome => &[
            "/usr/bin/google-chrome",
            "/usr/bin/google-chrome-stable",
            "/opt/google/chrome/google-chrome",
            "/opt/google/chrome/chrome",
        ],
        ChromeBrowserKind::ChromeBeta => &[
            "/usr/bin/google-chrome-beta",
            "/opt/google/chrome-beta/google-chrome-beta",
            "/opt/google/chrome-beta/chrome",
        ],
        ChromeBrowserKind::ChromeDev => &[
            "/usr/bin/google-chrome-unstable",
            "/opt/google/chrome-unstable/google-chrome-unstable",
            "/opt/google/chrome-unstable/chrome",
        ],
        ChromeBrowserKind::ChromeCanary => &["/usr/bin/google-chrome-canary"],
        ChromeBrowserKind::ChromeForTesting => &["/usr/bin/google-chrome-for-testing"],
        ChromeBrowserKind::Chromium => &[
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/usr/lib/chromium/chromium",
            "/usr/lib/chromium-browser/chromium-browser",
        ],
    };
    paths.iter().map(PathBuf::from).collect()
}

pub fn build_standard_chrome_installations(
    env: &ChromeDiscoveryEnv,
) -> Vec<ChromeInstallationCandidate> {
    match env.platform {
        ChromePlatform::Windows => {
            let local_app_data = env
                .local_app_data
                .clone()
                .unwrap_or_else(|| env.home_dir.join("AppData").join("Local"));
            let mut roots: Vec<PathBuf> = Vec::new();
            for root in &env.program_files {
                if !roots.contains(root) {
                    roots.push(root.clone());
                }
            }
            if !roots.contains(&local_app_data) {
                roots.push(local_app_data.clone());
            }
            ChromeBrowserKind::ALL
                .iter()
                .map(|browser| {
                    let product = windows_product_parts(*browser);
                    let mut user_data = local_app_data.clone();
                    for part in product {
                        user_data.push(part);
                    }
                    user_data.push("User Data");
                    let executable_paths = roots
                        .iter()
                        .map(|root| {
                            let mut path = root.clone();
                            for part in product {
                                path.push(part);
                            }
                            path.push("Application");
                            path.push("chrome.exe");
                            path
                        })
                        .collect();
                    ChromeInstallationCandidate {
                        browser: *browser,
                        user_data_dir: user_data,
                        executable_paths,
                    }
                })
                .collect()
        }
        ChromePlatform::MacOs => ChromeBrowserKind::ALL
            .iter()
            .map(|browser| {
                let product = mac_product_directory(*browser);
                let application = mac_application_name(*browser);
                let support_root = if *browser == ChromeBrowserKind::Chromium {
                    env.home_dir.join("Library").join("Application Support")
                } else {
                    env.home_dir
                        .join("Library")
                        .join("Application Support")
                        .join("Google")
                };
                let executable_paths = vec![
                    PathBuf::from("/Applications")
                        .join(format!("{application}.app"))
                        .join("Contents")
                        .join("MacOS")
                        .join(application),
                    env.home_dir
                        .join("Applications")
                        .join(format!("{application}.app"))
                        .join("Contents")
                        .join("MacOS")
                        .join(application),
                ];
                ChromeInstallationCandidate {
                    browser: *browser,
                    user_data_dir: support_root.join(product),
                    executable_paths,
                }
            })
            .collect(),
        ChromePlatform::Linux => {
            let mut installations: Vec<ChromeInstallationCandidate> = ChromeBrowserKind::ALL
                .iter()
                .map(|browser| ChromeInstallationCandidate {
                    browser: *browser,
                    user_data_dir: env.config_root.join(linux_product_directory(*browser)),
                    executable_paths: linux_executable_paths(*browser),
                })
                .collect();
            if let Some(user_data_dir) = &env.chrome_user_data_dir {
                let mut paths = installations
                    .first()
                    .map(|item| item.executable_paths.clone())
                    .unwrap_or_default();
                paths.extend(linux_executable_paths(ChromeBrowserKind::Chromium));
                installations.insert(
                    0,
                    ChromeInstallationCandidate {
                        browser: ChromeBrowserKind::Chrome,
                        user_data_dir: user_data_dir.clone(),
                        executable_paths: paths,
                    },
                );
            }
            installations.extend([
                ChromeInstallationCandidate {
                    browser: ChromeBrowserKind::Chromium,
                    user_data_dir: env
                        .home_dir
                        .join("snap")
                        .join("chromium")
                        .join("common")
                        .join("chromium"),
                    executable_paths: linux_executable_paths(ChromeBrowserKind::Chromium),
                },
                ChromeInstallationCandidate {
                    browser: ChromeBrowserKind::Chrome,
                    user_data_dir: env
                        .home_dir
                        .join(".var")
                        .join("app")
                        .join("com.google.Chrome")
                        .join("config")
                        .join("google-chrome"),
                    executable_paths: linux_executable_paths(ChromeBrowserKind::Chrome),
                },
                ChromeInstallationCandidate {
                    browser: ChromeBrowserKind::Chromium,
                    user_data_dir: env
                        .home_dir
                        .join(".var")
                        .join("app")
                        .join("org.chromium.Chromium")
                        .join("config")
                        .join("chromium"),
                    executable_paths: linux_executable_paths(ChromeBrowserKind::Chromium),
                },
            ]);
            installations
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChromeProfileSource {
    pub browser: ChromeBrowserKind,
    pub executable_path: Option<PathBuf>,
    pub profile_directory: String,
    pub profile_path: PathBuf,
    pub user_data_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChromeProfileDiscovery {
    Found(ChromeProfileSource),
    Error(&'static str),
}

const PROFILE_NOT_FOUND: &str = "chrome_profile_not_found";
const PROFILE_AMBIGUOUS: &str = "chrome_profile_ambiguous";
const EXECUTABLE_NOT_FOUND: &str = "chrome_executable_not_found";

fn path_exists(path: &Path) -> bool {
    path.exists()
}

fn profile_dir_name_is_candidate(name: &str) -> bool {
    if name == "Default" {
        return true;
    }
    let Some(rest) = name.strip_prefix(PROFILE_DIRECTORY_PATTERN_PREFIX) else {
        return false;
    };
    !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit())
}

fn read_profile_directory_candidates(user_data_dir: &Path) -> (Option<String>, Vec<String>) {
    let local_state_path = user_data_dir.join("Local State");
    let mut last_used = None;
    let mut names: BTreeSet<String> = BTreeSet::new();
    if let Ok(text) = fs::read_to_string(&local_state_path)
        && let Ok(value) = serde_json::from_str::<Value>(&text)
        && let Some(profile) = value.get("profile")
    {
        if let Some(last) = profile.get("last_used").and_then(Value::as_str)
            && !last.is_empty()
        {
            last_used = Some(last.to_owned());
        }
        if let Some(info_cache) = profile.get("info_cache").and_then(Value::as_object) {
            for name in info_cache.keys() {
                if profile_dir_name_is_candidate(name) {
                    names.insert(name.clone());
                }
            }
        }
    }
    let Ok(entries) = fs::read_dir(user_data_dir) else {
        return (last_used, Vec::new());
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if profile_dir_name_is_candidate(name) && entry.path().is_dir() {
            names.insert(name.to_owned());
        }
    }
    let profiles: Vec<String> = names
        .into_iter()
        .filter(|name| user_data_dir.join(name).is_dir())
        .collect();
    (last_used, profiles)
}

fn profile_has_importable_data(profile_path: &Path) -> bool {
    [
        profile_path.join("Network").join("Cookies"),
        profile_path.join("Cookies"),
        profile_path.join("Local Storage").join("leveldb"),
    ]
    .iter()
    .any(|candidate| path_exists(candidate))
}

fn select_profile_directory(
    profiles: &[String],
    last_used: Option<&str>,
) -> Option<Result<String, ()>> {
    if let Some(last_used) = last_used
        && profiles.iter().any(|profile| profile == last_used)
    {
        return Some(Ok(last_used.to_owned()));
    }
    if profiles.iter().any(|profile| profile == "Default") {
        return Some(Ok("Default".to_owned()));
    }
    match profiles {
        [] => None,
        [only] => Some(Ok(only.clone())),
        _ => Some(Err(())),
    }
}

/// 按标准安装位置与当前环境发现可导入的 Chrome Profile。
/// 只读取目录结构与 `Local State`，不读取 Cookie 值。
pub fn discover_chrome_profile(env: &ChromeDiscoveryEnv) -> ChromeProfileDiscovery {
    let mut installations = build_standard_chrome_installations(env);
    if let Some(executable) = &env.chrome_executable_override
        && let Some(first) = installations.first_mut()
    {
        first.executable_paths.insert(0, executable.clone());
    }
    let default_executable = if env.platform == ChromePlatform::Windows {
        None
    } else {
        let from_override = env
            .chrome_executable_override
            .clone()
            .filter(|path| path_exists(path));
        let from_candidates = installations
            .iter()
            .flat_map(|installation| installation.executable_paths.iter())
            .find(|path| path_exists(path))
            .cloned();
        match from_override.or(from_candidates) {
            Some(path) => Some(path),
            None => return ChromeProfileDiscovery::Error(EXECUTABLE_NOT_FOUND),
        }
    };
    for installation in &installations {
        if !installation.user_data_dir.is_dir() {
            continue;
        }
        let (last_used, profiles) = read_profile_directory_candidates(&installation.user_data_dir);
        let importable: Vec<String> = profiles
            .into_iter()
            .filter(|name| profile_has_importable_data(&installation.user_data_dir.join(name)))
            .collect();
        let Some(selected) = select_profile_directory(&importable, last_used.as_deref()) else {
            continue;
        };
        let Ok(profile_directory) = selected else {
            return ChromeProfileDiscovery::Error(PROFILE_AMBIGUOUS);
        };
        let executable_path = installation
            .executable_paths
            .iter()
            .find(|path| path_exists(path))
            .cloned()
            .or_else(|| default_executable.clone());
        return ChromeProfileDiscovery::Found(ChromeProfileSource {
            browser: installation.browser,
            executable_path,
            profile_path: installation.user_data_dir.join(&profile_directory),
            profile_directory,
            user_data_dir: installation.user_data_dir.clone(),
        });
    }
    ChromeProfileDiscovery::Error(PROFILE_NOT_FOUND)
}

// ── Chrome Cookie 映射、快照与解密 ─────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeSameSite {
    NoRestriction,
    Lax,
    Strict,
    Unspecified,
}

impl ChromeSameSite {
    pub fn from_raw(value: i64) -> Self {
        match value {
            0 => Self::NoRestriction,
            1 => Self::Lax,
            2 => Self::Strict,
            _ => Self::Unspecified,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoRestriction => "no_restriction",
            Self::Lax => "lax",
            Self::Strict => "strict",
            Self::Unspecified => "unspecified",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChromeCookieRow {
    pub host_key: String,
    pub name: String,
    pub path: String,
    pub expires_utc: i64,
    pub is_secure: bool,
    pub is_http_only: bool,
    pub same_site: ChromeSameSite,
    pub value: String,
    pub encrypted_value: Vec<u8>,
}

impl ChromeCookieRow {
    pub fn encrypted_prefix(&self) -> Option<String> {
        let bytes = &self.encrypted_value;
        (bytes.len() >= 3).then(|| String::from_utf8_lossy(&bytes[..3]).into_owned())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChromeCookieDetails {
    pub url: String,
    pub name: String,
    pub value: String,
    pub domain: Option<String>,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: ChromeSameSite,
    pub expiration_date: i64,
}

pub fn chrome_cookie_details(
    row: &ChromeCookieRow,
    value: &str,
    imported_at: i64,
) -> ChromeCookieDetails {
    let host = row.host_key.trim_start_matches('.');
    let secure = row.is_secure;
    let path = if row.path.is_empty() {
        "/"
    } else {
        row.path.as_str()
    };
    let expiration_date = if row.expires_utc == 0 {
        imported_at + IMPORTED_SESSION_COOKIE_MAX_AGE_SECONDS
    } else {
        (row.expires_utc - CHROME_EPOCH_OFFSET_MICROSECONDS) / 1_000_000
    };
    ChromeCookieDetails {
        url: format!("{}://{host}{path}", if secure { "https" } else { "http" }),
        name: row.name.clone(),
        value: value.to_owned(),
        domain: row.host_key.starts_with('.').then(|| row.host_key.clone()),
        path: path.to_owned(),
        secure,
        http_only: row.is_http_only,
        same_site: row.same_site,
        expiration_date,
    }
}

pub fn resolve_cookie_database_path(profile_path: &Path) -> Option<PathBuf> {
    [
        profile_path.join("Network").join("Cookies"),
        profile_path.join("Cookies"),
    ]
    .into_iter()
    .find(|candidate| path_exists(candidate))
}

fn temporary_snapshot_dir() -> PathBuf {
    std::env::temp_dir().join(format!(
        "nibi-browser-import-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ))
}

fn copy_if_exists(source: &Path, target: &Path) -> io::Result<()> {
    if !source.exists() {
        return Ok(());
    }
    fs::copy(source, target).map(|_| ())
}

fn is_locked_error(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
        || error.raw_os_error().is_some_and(|code| {
            // Windows sharing violation / lock violation, POSIX EAGAIN.
            matches!(code, 5 | 32 | 33 | 11)
        })
}

fn snapshot_cookie_database(source: &Path) -> Result<PathBuf, String> {
    let temp_dir = temporary_snapshot_dir();
    fs::create_dir_all(&temp_dir).map_err(|_| "chrome_cookie_snapshot_failed".to_owned())?;
    let snapshot = temp_dir.join("database.sqlite");
    let mut last_error: Option<io::Error> = None;
    for attempt in 0..DATABASE_SNAPSHOT_COPY_ATTEMPTS {
        let staged = temp_dir.join(format!("source-{}.sqlite", attempt + 1));
        let result = (|| -> io::Result<()> {
            fs::copy(source, &staged)?;
            copy_if_exists(
                &source.with_file_name(format!(
                    "{}-wal",
                    source
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("Cookies")
                )),
                &PathBuf::from(format!("{}-wal", staged.display())),
            )?;
            fs::copy(&staged, &snapshot)?;
            Ok(())
        })();
        let _ = fs::remove_file(&staged);
        let _ = fs::remove_file(PathBuf::from(format!("{}-wal", staged.display())));
        match result {
            Ok(()) => return Ok(snapshot),
            Err(error) => {
                let locked = is_locked_error(&error);
                last_error = Some(error);
                if !locked {
                    let _ = fs::remove_dir_all(&temp_dir);
                    return Err("chrome_cookie_snapshot_failed".to_owned());
                }
            }
        }
    }
    let _ = fs::remove_dir_all(&temp_dir);
    Err(if last_error.is_some_and(|error| is_locked_error(&error)) {
        "chrome_profile_locked".to_owned()
    } else {
        "chrome_cookie_snapshot_failed".to_owned()
    })
}

fn read_cookie_rows(database_path: &Path) -> Result<(Vec<ChromeCookieRow>, i64), String> {
    let connection = rusqlite::Connection::open_with_flags(
        database_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| "chrome_cookie_snapshot_failed".to_owned())?;
    let schema_version: i64 = connection
        .query_row("SELECT value FROM meta WHERE key = 'version'", [], |row| {
            let value: Option<String> = row.get(0)?;
            Ok(value
                .and_then(|value| value.trim().parse::<i64>().ok())
                .unwrap_or(0))
        })
        .unwrap_or(0);
    let mut statement = connection
        .prepare(
            "SELECT host_key, name, path, expires_utc, is_secure, is_httponly, samesite, value, encrypted_value FROM cookies",
        )
        .map_err(|_| "chrome_cookie_snapshot_failed".to_owned())?;
    let rows = statement
        .query_map([], |row| {
            let value: Option<String> = row.get(7)?;
            let encrypted: Option<Vec<u8>> = row.get(8)?;
            let expires: Option<i64> = row.get(3)?;
            let secure: Option<i64> = row.get(4)?;
            let http_only: Option<i64> = row.get(5)?;
            let same_site: Option<i64> = row.get(6)?;
            let host_key: Option<String> = row.get(0)?;
            let name: Option<String> = row.get(1)?;
            let path: Option<String> = row.get(2)?;
            Ok(ChromeCookieRow {
                host_key: host_key.unwrap_or_default(),
                name: name.unwrap_or_default(),
                path: path.unwrap_or_default(),
                expires_utc: expires.unwrap_or(0),
                is_secure: secure.unwrap_or(0) == 1,
                is_http_only: http_only.unwrap_or(0) == 1,
                same_site: ChromeSameSite::from_raw(same_site.unwrap_or(-1)),
                value: value.unwrap_or_default(),
                encrypted_value: encrypted.unwrap_or_default(),
            })
        })
        .map_err(|_| "chrome_cookie_snapshot_failed".to_owned())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "chrome_cookie_snapshot_failed".to_owned())?;
    Ok((rows, schema_version))
}

fn strip_chrome_host_digest(mut plaintext: Vec<u8>, schema_version: i64) -> Vec<u8> {
    if schema_version >= 24 && plaintext.len() >= 32 {
        plaintext.drain(..32);
    }
    plaintext
}

fn cbc_decrypt(
    secret: &str,
    iterations: u32,
    encrypted: &[u8],
    schema_version: i64,
) -> Result<String, String> {
    use aes::Aes128;
    use cbc::cipher::block_padding::Pkcs7;
    use cbc::cipher::{BlockDecryptMut, KeyIvInit};
    if encrypted.len() < 3 || &encrypted[..3] != b"v10" {
        return Err("chrome_cookie_encryption_unsupported".to_owned());
    }
    let mut key = [0u8; 16];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA1,
        std::num::NonZeroU32::new(iterations)
            .ok_or_else(|| "chrome_cookie_encryption_unsupported".to_owned())?,
        b"saltysalt",
        secret.as_bytes(),
        &mut key,
    );
    let iv = [0x20u8; 16];
    let mut buffer = encrypted[3..].to_vec();
    let decrypted = cbc::Decryptor::<Aes128>::new(&key.into(), &iv.into())
        .decrypt_padded_mut::<Pkcs7>(&mut buffer)
        .map_err(|_| "chrome_cookie_encryption_unsupported".to_owned())?
        .to_vec();
    String::from_utf8(strip_chrome_host_digest(decrypted, schema_version))
        .map_err(|_| "chrome_cookie_encryption_unsupported".to_owned())
}

fn gcm_decrypt(
    master_key: &[u8],
    accepted_prefixes: &[&str],
    encrypted: &[u8],
    schema_version: i64,
) -> Result<String, String> {
    use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
    if master_key.len() != 32 || encrypted.len() < 3 + 12 + 16 {
        return Err("chrome_cookie_encryption_unsupported".to_owned());
    }
    let prefix = std::str::from_utf8(&encrypted[..3])
        .map_err(|_| "chrome_cookie_encryption_unsupported".to_owned())?;
    if !accepted_prefixes.contains(&prefix) {
        return Err("chrome_cookie_encryption_unsupported".to_owned());
    }
    let nonce_bytes: [u8; 12] = encrypted[3..15]
        .try_into()
        .map_err(|_| "chrome_cookie_encryption_unsupported".to_owned())?;
    let mut in_out = encrypted[15..].to_vec();
    let unbound = UnboundKey::new(&AES_256_GCM, master_key)
        .map_err(|_| "chrome_cookie_encryption_unsupported".to_owned())?;
    let key = LessSafeKey::new(unbound);
    let plaintext_len = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::empty(),
            &mut in_out,
        )
        .map_err(|_| "chrome_cookie_encryption_unsupported".to_owned())?
        .len();
    in_out.truncate(plaintext_len);
    String::from_utf8(strip_chrome_host_digest(in_out, schema_version))
        .map_err(|_| "chrome_cookie_encryption_unsupported".to_owned())
}

#[cfg(windows)]
fn dpapi_unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptUnprotectData};
    if data.is_empty() {
        return Err("chrome_master_key_unavailable".to_owned());
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe { CryptUnprotectData(&input, None, None, None, None, 0, &mut output) }
        .map_err(|_| "chrome_master_key_unavailable".to_owned())?;
    let bytes = if output.pbData.is_null() {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() }
    };
    unsafe {
        let _ = LocalFree(Some(HLOCAL(output.pbData as *mut _)));
    }
    Ok(bytes)
}

#[cfg(not(windows))]
fn dpapi_unprotect(_data: &[u8]) -> Result<Vec<u8>, String> {
    Err("chrome_master_key_unavailable".to_owned())
}

fn read_windows_chrome_master_key(user_data_dir: &Path) -> Result<Vec<u8>, String> {
    let text = fs::read_to_string(user_data_dir.join("Local State"))
        .map_err(|_| "chrome_master_key_missing".to_owned())?;
    let value: Value =
        serde_json::from_str(&text).map_err(|_| "chrome_master_key_missing".to_owned())?;
    let encoded = value
        .get("os_crypt")
        .and_then(|crypt| crypt.get("encrypted_key"))
        .and_then(Value::as_str)
        .ok_or_else(|| "chrome_master_key_missing".to_owned())?;
    let mut decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| "chrome_master_key_missing".to_owned())?;
    if decoded.starts_with(b"DPAPI") {
        decoded.drain(..5);
    }
    dpapi_unprotect(&decoded)
}

fn read_mac_chrome_safe_storage_secret() -> Result<String, String> {
    let output = Command::new("security")
        .args(["find-generic-password", "-w", "-s", "Chrome Safe Storage"])
        .output()
        .map_err(|_| "chrome_cookie_access_denied".to_owned())?;
    if !output.status.success() {
        return Err(match output.status.code() {
            Some(36 | 51 | 128) => "chrome_cookie_access_denied".to_owned(),
            _ => "chrome_cookie_protection_unsupported".to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

enum CookieDecryptor {
    Cbc {
        secret: String,
        iterations: u32,
    },
    Gcm {
        master_key: Vec<u8>,
        accepted_prefixes: Vec<&'static str>,
    },
}

impl CookieDecryptor {
    fn decrypt(&self, encrypted: &[u8], schema_version: i64) -> Result<String, String> {
        match self {
            Self::Cbc { secret, iterations } => {
                cbc_decrypt(secret, *iterations, encrypted, schema_version)
            }
            Self::Gcm {
                master_key,
                accepted_prefixes,
            } => gcm_decrypt(master_key, accepted_prefixes, encrypted, schema_version),
        }
    }
}

fn resolve_legacy_decryptor(
    platform: ChromePlatform,
    user_data_dir: &Path,
) -> Result<CookieDecryptor, String> {
    match platform {
        ChromePlatform::Windows => {
            let master_key = read_windows_chrome_master_key(user_data_dir)?;
            Ok(CookieDecryptor::Gcm {
                master_key,
                accepted_prefixes: vec!["v10", "v11"],
            })
        }
        ChromePlatform::MacOs => {
            let secret = read_mac_chrome_safe_storage_secret()?;
            Ok(CookieDecryptor::Cbc {
                secret,
                iterations: 1003,
            })
        }
        ChromePlatform::Linux => Ok(CookieDecryptor::Cbc {
            secret: "peanuts".to_owned(),
            iterations: 1,
        }),
    }
}

pub fn has_encrypted_cookie_prefix(rows: &[ChromeCookieRow], prefix: &str) -> bool {
    rows.iter()
        .any(|row| row.encrypted_prefix().as_deref() == Some(prefix))
}

pub trait ChromeCookieTarget {
    fn set_cookie(&mut self, cookie: &ChromeCookieDetails) -> Result<(), String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChromeCookieImportStats {
    pub imported: usize,
    pub skipped: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChromeCookieImportOutcome {
    pub database_found: bool,
    pub issues: Vec<&'static str>,
    pub row_count: usize,
    pub stats: ChromeCookieImportStats,
}

fn push_issue(issues: &mut Vec<&'static str>, issue: &'static str) {
    if !issues.contains(&issue) {
        issues.push(issue);
    }
}

/// 读取 Chrome Cookie 数据库快照并写入目标会话。返回稳定错误码与统计；不暴露 Cookie 值。
pub fn import_chrome_cookies(
    platform: ChromePlatform,
    profile_path: &Path,
    allow_elevated_decryption: bool,
    target: &mut dyn ChromeCookieTarget,
) -> Result<ChromeCookieImportOutcome, String> {
    let Some(database_path) = resolve_cookie_database_path(profile_path) else {
        return Ok(ChromeCookieImportOutcome {
            database_found: false,
            ..Default::default()
        });
    };
    let user_data_dir = profile_path.parent().unwrap_or(profile_path);
    let snapshot_path = snapshot_cookie_database(&database_path)?;
    let snapshot_dir = snapshot_path.parent().map(Path::to_path_buf);
    let result = (|| -> Result<ChromeCookieImportOutcome, String> {
        let (rows, schema_version) = read_cookie_rows(&snapshot_path)?;
        let mut issues: Vec<&'static str> = Vec::new();
        let mut app_bound_decryptor: Option<CookieDecryptor> = None;
        if platform == ChromePlatform::Windows && has_encrypted_cookie_prefix(&rows, "v20") {
            if !allow_elevated_decryption {
                push_issue(&mut issues, "chrome_cookie_elevation_required");
            } else {
                // GPUI 壳尚未接入 Windows App-Bound 原生 helper；明确失败而不是静默写入半批。
                push_issue(&mut issues, "chrome_cookie_app_bound_decryption_failed");
            }
            let skipped = rows.len();
            return Ok(ChromeCookieImportOutcome {
                database_found: true,
                issues,
                row_count: rows.len(),
                stats: ChromeCookieImportStats {
                    imported: 0,
                    skipped,
                    failed: 0,
                },
            });
        }
        if platform == ChromePlatform::Linux && has_encrypted_cookie_prefix(&rows, "v11") {
            push_issue(&mut issues, "chrome_cookie_protection_unsupported");
        }
        let needs_legacy = rows.iter().any(|row| {
            row.value.is_empty()
                && !row.encrypted_value.is_empty()
                && row.encrypted_prefix().as_deref() != Some("v20")
        });
        let mut legacy_decryptor: Option<CookieDecryptor> = None;
        if needs_legacy {
            match resolve_legacy_decryptor(platform, user_data_dir) {
                Ok(decryptor) => legacy_decryptor = Some(decryptor),
                Err(error) if error == "chrome_cookie_access_denied" => return Err(error),
                Err(_) => push_issue(&mut issues, "chrome_cookie_protection_unsupported"),
            }
        }
        let imported_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let mut details: Vec<ChromeCookieDetails> = Vec::new();
        let mut skipped = 0usize;
        let mut protected_cookie_skipped = false;
        for row in &rows {
            let mut value = row.value.clone();
            if value.is_empty() && !row.encrypted_value.is_empty() {
                let prefix = row.encrypted_prefix();
                let decryptor = if prefix.as_deref() == Some("v20") {
                    app_bound_decryptor.as_ref()
                } else {
                    legacy_decryptor.as_ref()
                };
                let Some(decryptor) = decryptor else {
                    skipped += 1;
                    protected_cookie_skipped = true;
                    continue;
                };
                match decryptor.decrypt(&row.encrypted_value, schema_version) {
                    Ok(decrypted) => value = decrypted,
                    Err(_) => {
                        skipped += 1;
                        protected_cookie_skipped = true;
                        continue;
                    }
                }
            }
            if value.is_empty() {
                skipped += 1;
                continue;
            }
            details.push(chrome_cookie_details(row, &value, imported_at));
        }
        if protected_cookie_skipped && issues.is_empty() {
            push_issue(&mut issues, "chrome_cookie_protection_unsupported");
        }
        let mut stats = ChromeCookieImportStats {
            imported: 0,
            skipped,
            failed: 0,
        };
        for batch in details.chunks(COOKIE_IMPORT_CONCURRENCY) {
            for cookie in batch {
                match target.set_cookie(cookie) {
                    Ok(()) => stats.imported += 1,
                    Err(_) => stats.failed += 1,
                }
            }
        }
        let _ = &mut app_bound_decryptor;
        Ok(ChromeCookieImportOutcome {
            database_found: true,
            issues,
            row_count: rows.len(),
            stats,
        })
    })();
    if let Some(dir) = snapshot_dir {
        let _ = fs::remove_dir_all(dir);
    }
    result
}

// ── LocalStorage 来源发现与统计（值迁移由宿主浏览器执行） ───────────────────────

pub const MAX_LOCAL_STORAGE_ORIGINS: usize = 1_000;

/// 从 Chrome LocalStorage LevelDB 文件里只提取 `META:<origin>` 标记，不解析任何值。
pub fn discover_chrome_local_storage_origins(profile_path: &Path) -> Vec<String> {
    let leveldb_path = profile_path.join("Local Storage").join("leveldb");
    let Ok(entries) = fs::read_dir(&leveldb_path) else {
        return Vec::new();
    };
    let mut origins: BTreeSet<String> = BTreeSet::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let content: String = bytes.iter().map(|byte| *byte as char).collect();
        let mut rest = content.as_str();
        while let Some(index) = rest.find("META:") {
            rest = &rest[index + 5..];
            let candidate: String = rest
                .chars()
                .take_while(|character| {
                    character.is_ascii_alphanumeric()
                        || matches!(character, ':' | '/' | '.' | '-' | '_' | '[' | ']')
                })
                .collect();
            let candidate = candidate.trim_end_matches(['.', '-']).to_owned();
            if let Ok(parsed) = url::Url::parse(&candidate)
                && matches!(parsed.scheme(), "http" | "https")
                && parsed.origin().ascii_serialization() == candidate
            {
                origins.insert(candidate);
                if origins.len() >= MAX_LOCAL_STORAGE_ORIGINS {
                    return origins.into_iter().collect();
                }
            }
        }
    }
    origins.into_iter().collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChromeLocalStorageStats {
    pub origins_imported: usize,
    pub entries_imported: usize,
    pub origins_skipped: usize,
    pub origins_failed: usize,
    pub error: Option<&'static str>,
}

// ── 完整导入结果（契约同旧壳） ────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChromeBrowserDataImportResult {
    pub success: bool,
    pub cookies: ChromeCookieImportStats,
    pub local_storage: ChromeLocalStorageStats,
    pub issues: Vec<&'static str>,
    pub error: Option<&'static str>,
}

impl ChromeBrowserDataImportResult {
    pub fn failed(error: &'static str) -> Self {
        Self {
            success: false,
            cookies: ChromeCookieImportStats::default(),
            local_storage: ChromeLocalStorageStats::default(),
            issues: Vec::new(),
            error: Some(error),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut object = serde_json::Map::new();
        object.insert("success".to_owned(), json!(self.success));
        object.insert(
            "cookies".to_owned(),
            json!({
                "imported": self.cookies.imported,
                "skipped": self.cookies.skipped,
                "failed": self.cookies.failed,
            }),
        );
        let mut local_storage = serde_json::Map::new();
        local_storage.insert(
            "originsImported".to_owned(),
            json!(self.local_storage.origins_imported),
        );
        local_storage.insert(
            "entriesImported".to_owned(),
            json!(self.local_storage.entries_imported),
        );
        local_storage.insert(
            "originsSkipped".to_owned(),
            json!(self.local_storage.origins_skipped),
        );
        local_storage.insert(
            "originsFailed".to_owned(),
            json!(self.local_storage.origins_failed),
        );
        if let Some(error) = self.local_storage.error {
            local_storage.insert("error".to_owned(), json!(error));
        }
        object.insert("localStorage".to_owned(), Value::Object(local_storage));
        if !self.issues.is_empty() {
            object.insert("issues".to_owned(), json!(self.issues));
        }
        if let Some(error) = self.error {
            object.insert("error".to_owned(), json!(error));
        }
        Value::Object(object)
    }
}

/// 组合 Cookie 导入与 LocalStorage 导入结果，保持旧壳的 success/error 规则。
/// 若调用方未能提供 LocalStorage 统计（全为 0）但确实发现来源，如实标记失败而不是静默成功。
pub fn finish_chrome_import(
    cookie_outcome: Option<&ChromeCookieImportOutcome>,
    local_storage: ChromeLocalStorageStats,
    local_storage_origins_present: usize,
) -> ChromeBrowserDataImportResult {
    let mut issues: Vec<&'static str> = Vec::new();
    let (database_found, row_count, cookies) = match cookie_outcome {
        Some(outcome) => {
            for issue in &outcome.issues {
                push_issue(&mut issues, issue);
            }
            (outcome.database_found, outcome.row_count, outcome.stats)
        }
        None => (false, 0, ChromeCookieImportStats::default()),
    };
    let mut local_storage = local_storage;
    if local_storage_origins_present > 0
        && local_storage.origins_imported == 0
        && local_storage.origins_skipped == 0
        && local_storage.origins_failed == 0
    {
        // 宿主尚未执行 LocalStorage 值迁移：如实标记失败与错误码，不静默报成功。
        local_storage.origins_skipped = local_storage_origins_present;
        local_storage.error = Some("chrome_local_storage_import_failed");
    }
    if let Some(error) = local_storage.error {
        push_issue(&mut issues, error);
    }
    let success = (database_found && row_count == 0)
        || cookies.imported > 0
        || local_storage.origins_imported > 0;
    let mut error = None;
    if !success {
        error = [
            "chrome_cookie_elevation_required",
            "chrome_cookie_elevation_cancelled",
            "chrome_cookie_helper_verification_failed",
            "chrome_cookie_app_bound_decryption_failed",
            "chrome_cookie_protection_unsupported",
        ]
        .into_iter()
        .find(|issue| issues.contains(issue))
        .or(local_storage.error)
        .or(Some("chrome_browser_data_import_unavailable"));
    }
    ChromeBrowserDataImportResult {
        success,
        cookies,
        local_storage,
        issues,
        error,
    }
}

// ── 清理数据与权限清理辅助 ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserDataClearMode {
    Cache,
    All,
}

impl BrowserDataClearMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "cache" => Some(Self::Cache),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cache => "cache",
            Self::All => "all",
        }
    }
}

/// 清理站点权限：全部清除时一并清空站点权限与最近访问；缓存清理不动登录态与权限。
pub fn clear_browser_permissions_if_needed(
    mode: BrowserDataClearMode,
    store: &mut SitePermissionStore,
) -> Result<(), String> {
    if mode == BrowserDataClearMode::All {
        store.clear()?;
    }
    Ok(())
}

pub fn trim_site_permissions_snapshot(snapshot: &SitePermissionSnapshot) -> SitePermissionSnapshot {
    snapshot
        .iter()
        .filter_map(|(origin, permissions)| {
            let filtered: std::collections::BTreeMap<String, SitePermissionValue> = permissions
                .iter()
                .filter(|(permission, _)| crate::browser::is_prompt_permission(permission))
                .map(|(permission, value)| (permission.clone(), *value))
                .collect();
            (!filtered.is_empty()).then(|| (origin.clone(), filtered))
        })
        .collect()
}

/// 供导入前保存一份视口偏好（不改写其它字段）。
pub fn viewport_preference_json(value: BrowserViewportPreference) -> Value {
    value.to_json()
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::Aes128;
    use cbc::cipher::block_padding::Pkcs7;
    use cbc::cipher::{BlockEncryptMut, KeyIvInit};
    use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};

    struct MemoryTarget {
        cookies: Vec<ChromeCookieDetails>,
    }

    impl ChromeCookieTarget for MemoryTarget {
        fn set_cookie(&mut self, cookie: &ChromeCookieDetails) -> Result<(), String> {
            self.cookies.push(cookie.clone());
            Ok(())
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nibi-browser-data-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn env_for(platform: ChromePlatform, home: &Path) -> ChromeDiscoveryEnv {
        ChromeDiscoveryEnv {
            platform,
            home_dir: home.to_path_buf(),
            local_app_data: Some(home.join("AppData").join("Local")),
            program_files: vec![home.join("Program Files")],
            config_root: home.join(".config"),
            chrome_executable_override: None,
            chrome_user_data_dir: None,
        }
    }

    #[test]
    fn discovers_profiles_with_last_used_default_and_ambiguity() {
        let home = temp_dir("discover");
        let env = env_for(ChromePlatform::Windows, &home);
        let user_data = home
            .join("AppData")
            .join("Local")
            .join("Google")
            .join("Chrome")
            .join("User Data");
        fs::create_dir_all(user_data.join("Default").join("Network")).expect("default");
        fs::create_dir_all(user_data.join("Profile 1").join("Network")).expect("profile1");
        fs::write(
            user_data.join("Profile 1").join("Network").join("Cookies"),
            b"x",
        )
        .expect("cookie");
        fs::write(
            user_data.join("Local State"),
            r#"{"profile":{"last_used":"Profile 1","info_cache":{"Default":{},"Profile 1":{}}}}"#,
        )
        .expect("state");
        // Default 没有可导入数据 → 只选 Profile 1；即便 last_used 不在可导入集合也回退 Default。
        match discover_chrome_profile(&env) {
            ChromeProfileDiscovery::Found(source) => {
                assert_eq!(source.profile_directory, "Profile 1");
                assert_eq!(source.browser, ChromeBrowserKind::Chrome);
            }
            other => panic!("expected profile 1, got {other:?}"),
        }
        fs::write(
            user_data.join("Default").join("Network").join("Cookies"),
            b"y",
        )
        .expect("cookie");
        fs::write(
            user_data.join("Local State"),
            r#"{"profile":{"last_used":"Default","info_cache":{"Default":{},"Profile 1":{}}}}"#,
        )
        .expect("state");
        match discover_chrome_profile(&env) {
            ChromeProfileDiscovery::Found(source) => {
                assert_eq!(source.profile_directory, "Default")
            }
            other => panic!("expected default, got {other:?}"),
        }
        fs::remove_file(user_data.join("Local State")).expect("remove state");
        // Default 始终优先于多个其它 Profile。
        match discover_chrome_profile(&env) {
            ChromeProfileDiscovery::Found(source) => {
                assert_eq!(source.profile_directory, "Default")
            }
            other => panic!("expected default, got {other:?}"),
        }
        fs::remove_dir_all(user_data.join("Default")).expect("remove default");
        fs::create_dir_all(user_data.join("Profile 2").join("Network")).expect("profile2");
        fs::write(
            user_data.join("Profile 2").join("Network").join("Cookies"),
            b"z",
        )
        .expect("cookie");
        assert_eq!(
            discover_chrome_profile(&env),
            ChromeProfileDiscovery::Error(PROFILE_AMBIGUOUS)
        );
        fs::remove_dir_all(user_data.join("Profile 1")).expect("remove profile1");
        match discover_chrome_profile(&env) {
            ChromeProfileDiscovery::Found(source) => {
                assert_eq!(source.profile_directory, "Profile 2")
            }
            other => panic!("expected sole profile2, got {other:?}"),
        }
        let empty_home = temp_dir("discover-empty");
        let empty_env = env_for(ChromePlatform::Windows, &empty_home);
        assert_eq!(
            discover_chrome_profile(&empty_env),
            ChromeProfileDiscovery::Error(PROFILE_NOT_FOUND)
        );
        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&empty_home);
    }

    #[test]
    fn maps_cookie_fields_and_expiry() {
        let row = ChromeCookieRow {
            host_key: ".example.com".to_owned(),
            name: "sid".to_owned(),
            path: "/app".to_owned(),
            expires_utc: CHROME_EPOCH_OFFSET_MICROSECONDS + 1_700_000_000 * 1_000_000,
            is_secure: true,
            is_http_only: true,
            same_site: ChromeSameSite::from_raw(1),
            value: "v".to_owned(),
            encrypted_value: Vec::new(),
        };
        let details = chrome_cookie_details(&row, "v", 1_000);
        assert_eq!(details.url, "https://example.com/app");
        assert_eq!(details.domain.as_deref(), Some(".example.com"));
        assert_eq!(details.expiration_date, 1_700_000_000);
        assert_eq!(details.same_site, ChromeSameSite::Lax);
        let session_row = ChromeCookieRow {
            host_key: "plain.test".to_owned(),
            path: String::new(),
            expires_utc: 0,
            is_secure: false,
            ..row
        };
        let session = chrome_cookie_details(&session_row, "v", 1_000);
        assert_eq!(session.url, "http://plain.test/");
        assert_eq!(session.domain, None);
        assert_eq!(
            session.expiration_date,
            1_000 + IMPORTED_SESSION_COOKIE_MAX_AGE_SECONDS
        );
        assert_eq!(ChromeSameSite::from_raw(2).as_str(), "strict");
        assert_eq!(ChromeSameSite::from_raw(9).as_str(), "unspecified");
    }

    #[test]
    fn decrypts_legacy_cbc_and_windows_gcm_cookies() {
        let plaintext = b"cookie-secret";
        let mut buffer = plaintext.to_vec();
        buffer.resize(plaintext.len() + 16, 0);
        let len = plaintext.len();
        let mut key = [0u8; 16];
        ring::pbkdf2::derive(
            ring::pbkdf2::PBKDF2_HMAC_SHA1,
            std::num::NonZeroU32::new(1).unwrap(),
            b"saltysalt",
            b"peanuts",
            &mut key,
        );
        let iv = [0x20u8; 16];
        let ciphertext = cbc::Encryptor::<Aes128>::new(&key.into(), &iv.into())
            .encrypt_padded_mut::<Pkcs7>(&mut buffer, len)
            .expect("encrypt");
        let mut encrypted = b"v10".to_vec();
        encrypted.extend_from_slice(ciphertext);
        assert_eq!(
            cbc_decrypt("peanuts", 1, &encrypted, 24).as_deref(),
            Ok("cookie-secret")
        );
        // schema >= 24 去掉 32 字节 host digest
        let mut dig = vec![7u8; 32];
        dig.extend_from_slice(plaintext);
        let mut buffer = dig.clone();
        buffer.resize(dig.len() + 16, 0);
        let len = dig.len();
        let ciphertext = cbc::Encryptor::<Aes128>::new(&key.into(), &iv.into())
            .encrypt_padded_mut::<Pkcs7>(&mut buffer, len)
            .expect("encrypt");
        let mut encrypted = b"v10".to_vec();
        encrypted.extend_from_slice(ciphertext);
        assert_eq!(
            cbc_decrypt("peanuts", 1, &encrypted, 24).as_deref(),
            Ok("cookie-secret")
        );
        assert_ne!(
            cbc_decrypt("peanuts", 1, &encrypted, 23).as_deref(),
            Ok("cookie-secret")
        );

        let master = [9u8; 32];
        let nonce = [3u8; 12];
        let unbound = UnboundKey::new(&AES_256_GCM, &master).expect("key");
        let key = LessSafeKey::new(unbound);
        let mut in_out = b"win-cookie".to_vec();
        let tag = key
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::empty(),
                &mut in_out,
            )
            .expect("seal");
        let mut encrypted = b"v10".to_vec();
        encrypted.extend_from_slice(&nonce);
        encrypted.extend_from_slice(&in_out);
        encrypted.extend_from_slice(tag.as_ref());
        assert_eq!(
            gcm_decrypt(&master, &["v10", "v11"], &encrypted, 23).as_deref(),
            Ok("win-cookie")
        );
        assert!(gcm_decrypt(&master, &["v20"], &encrypted, 23).is_err());
        assert!(gcm_decrypt(&[1u8; 32], &["v10"], &encrypted, 23).is_err());
    }

    #[test]
    fn imports_cookies_from_sqlite_snapshot_with_skip_and_failures() {
        let dir = temp_dir("cookies");
        let profile = dir.join("Default");
        let network = profile.join("Network");
        fs::create_dir_all(&network).expect("network");
        let db_path = network.join("Cookies");
        let connection = rusqlite::Connection::open(&db_path).expect("db");
        connection
            .execute_batch(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
                 INSERT INTO meta VALUES ('version','24');
                 CREATE TABLE cookies (host_key TEXT, name TEXT, path TEXT, expires_utc INTEGER, is_secure INTEGER, is_httponly INTEGER, samesite INTEGER, value TEXT, encrypted_value BLOB);",
            )
            .expect("schema");
        let mut digest = vec![5u8; 32];
        digest.extend_from_slice(b"enc-value");
        let mut buffer = digest.clone();
        buffer.resize(digest.len() + 16, 0);
        let len = digest.len();
        let mut key = [0u8; 16];
        ring::pbkdf2::derive(
            ring::pbkdf2::PBKDF2_HMAC_SHA1,
            std::num::NonZeroU32::new(1).unwrap(),
            b"saltysalt",
            b"peanuts",
            &mut key,
        );
        let iv = [0x20u8; 16];
        let ciphertext = cbc::Encryptor::<Aes128>::new(&key.into(), &iv.into())
            .encrypt_padded_mut::<Pkcs7>(&mut buffer, len)
            .expect("encrypt");
        let mut encrypted = b"v10".to_vec();
        encrypted.extend_from_slice(ciphertext);
        connection
            .execute(
                "INSERT INTO cookies VALUES ('example.com','plain','/',0,0,0,0,'plain-value',X''), ('example.com','enc','/',0,1,1,2,'',?1), ('example.com','empty','/',0,0,0,0,'',X'')",
                rusqlite::params![encrypted],
            )
            .expect("insert");
        drop(connection);
        let mut target = MemoryTarget {
            cookies: Vec::new(),
        };
        let outcome = import_chrome_cookies(ChromePlatform::Linux, &profile, false, &mut target)
            .expect("import");
        assert!(outcome.database_found);
        assert_eq!(outcome.row_count, 3);
        assert_eq!(outcome.stats.imported, 2);
        assert_eq!(outcome.stats.skipped, 1);
        assert_eq!(outcome.stats.failed, 0);
        assert!(outcome.issues.is_empty());
        assert_eq!(target.cookies.len(), 2);
        assert!(
            target
                .cookies
                .iter()
                .any(|cookie| cookie.name == "enc" && cookie.value == "enc-value")
        );
        assert!(
            target
                .cookies
                .iter()
                .any(|cookie| cookie.name == "plain" && cookie.value == "plain-value")
        );

        // v20 App-Bound 必须整批跳过：不写入同批的普通 Cookie。
        let connection = rusqlite::Connection::open(&db_path).expect("db");
        connection
            .execute(
                "INSERT INTO cookies VALUES ('example.com','ab','/',0,0,0,0,'',X'763230')",
                [],
            )
            .expect("insert v20");
        drop(connection);
        let mut target = MemoryTarget {
            cookies: Vec::new(),
        };
        let outcome = import_chrome_cookies(ChromePlatform::Windows, &profile, false, &mut target)
            .expect("import");
        assert_eq!(outcome.stats.imported, 0);
        assert_eq!(outcome.stats.skipped, 4);
        assert!(outcome.issues.contains(&"chrome_cookie_elevation_required"));
        assert!(target.cookies.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovers_local_storage_origins_and_finishes_import_result() {
        let dir = temp_dir("localstorage");
        let leveldb = dir.join("Default").join("Local Storage").join("leveldb");
        fs::create_dir_all(&leveldb).expect("leveldb");
        fs::write(
            leveldb.join("000005.log"),
            b"\x00META:https://app.example.com\x01META:http://localhost:5173\x02META:javascript:alert(1)\x03META:http://",
        )
        .expect("log");
        let profile = dir.join("Default");
        let origins = discover_chrome_local_storage_origins(&profile);
        assert_eq!(
            origins,
            vec!["http://localhost:5173", "https://app.example.com"]
        );
        let failed = finish_chrome_import(None, ChromeLocalStorageStats::default(), origins.len());
        assert!(!failed.success);
        assert_eq!(failed.local_storage.origins_skipped, 2);
        assert_eq!(
            failed.local_storage.error,
            Some("chrome_local_storage_import_failed")
        );
        assert_eq!(failed.error, Some("chrome_local_storage_import_failed"));
        assert!(
            failed
                .issues
                .contains(&"chrome_local_storage_import_failed")
        );
        let empty_rows = finish_chrome_import(
            Some(&ChromeCookieImportOutcome {
                database_found: true,
                issues: Vec::new(),
                row_count: 0,
                stats: ChromeCookieImportStats::default(),
            }),
            ChromeLocalStorageStats::default(),
            0,
        );
        assert!(empty_rows.success);
        assert_eq!(empty_rows.error, None);
        let json = empty_rows.to_json();
        assert_eq!(json["success"], json!(true));
        assert_eq!(json["cookies"]["imported"], json!(0));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_clear_mode_and_filters_site_permissions() {
        assert_eq!(
            BrowserDataClearMode::parse("cache"),
            Some(BrowserDataClearMode::Cache)
        );
        assert_eq!(
            BrowserDataClearMode::parse("all"),
            Some(BrowserDataClearMode::All)
        );
        assert_eq!(BrowserDataClearMode::parse("other"), None);
        let mut snapshot = SitePermissionSnapshot::new();
        let mut perms = std::collections::BTreeMap::new();
        perms.insert("geolocation".to_owned(), SitePermissionValue::Allow);
        perms.insert(
            "clipboard-sanitized-write".to_owned(),
            SitePermissionValue::Deny,
        );
        snapshot.insert("https://a.test".to_owned(), perms);
        let trimmed = trim_site_permissions_snapshot(&snapshot);
        assert!(trimmed["https://a.test"].contains_key("geolocation"));
        assert!(!trimmed["https://a.test"].contains_key("clipboard-sanitized-write"));
        let store = SitePermissionStore::with_record(snapshot);
        assert_eq!(
            store.get("https://a.test", "geolocation"),
            Some(SitePermissionValue::Allow)
        );
    }
}
