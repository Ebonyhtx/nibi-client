//! 共享凭据文件的只读解密（W1-02）。
//!
//! 凭据格式与 `kernel/crates/nibi-platform/src/credentials.rs` 对齐：
//! - `enc:v2:<iv>.<tag>.<ciphertext>`：AES-256-GCM，密钥来自
//!   `<data_base>/.nibi/machine/credential-v2.key`（base64url 文本）或 `NIBI_CREDENTIAL_SECRET`；
//! - `enc:v1:<iv>.<tag>.<ciphertext>`：旧格式，密钥来自 `NIBI_CREDENTIAL_SECRET` 或 Node 的
//!   `nibi-credential-fallback:<platform>:<home>:<username>`；
//! - 无前缀值按明文处理。
//!
//! 只读：解密侧永不创建安装密钥文件，密钥缺失/损坏 fail-closed；错误文案不包含密文或明文。

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::alphabet;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

const PREFIX_V1: &str = "enc:v1:";
const PREFIX_V2: &str = "enc:v2:";
const KEY_BYTES: usize = 32;
const IV_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
const MACHINE_DIR: &str = "machine";
const KEY_FILE: &str = "credential-v2.key";
const CONFIG_ROOT: &str = "v2";
const ENV_CREDENTIAL_SECRET: &str = "NIBI_CREDENTIAL_SECRET";
const MAX_CREDENTIALS_BYTES: u64 = 4 * 1024 * 1024;

/// Node 接受有无填充的 base64url；输出侧不需要编码。
const BASE64URL: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// 读取单个凭据键的明文。文件不存在或键不存在返回 `Ok(None)`；读取/解密失败 fail-closed。
pub(crate) fn load_credential(key: &str) -> Result<Option<String>, String> {
    let Some(paths) = crate::paths::ShellPaths::resolve() else {
        return Ok(None);
    };
    load_credential_at(&paths.credentials_file(), key, paths.home())
}

/// 判断凭据键是否存在且可解密为非空明文。
pub(crate) fn has_credential(key: &str) -> Result<bool, String> {
    Ok(load_credential(key)?.is_some())
}

/// 将单个凭据键以 `enc:v2:`（AES-256-GCM）加密后原子写入 `credentials.json`。
/// 绝不在日志、错误消息或磁盘中写入任何明文。
pub(crate) fn save_credential(key: &str, value: &str) -> Result<(), String> {
    let Some(paths) = crate::paths::ShellPaths::resolve() else {
        return Err("unable to resolve NIBI credentials path".to_owned());
    };
    save_credential_at(&paths.credentials_file(), key, value)
}

/// 从 `credentials.json` 删除单个凭据键（文件或键不存在时为幂等 no-op）。
pub(crate) fn delete_credential(key: &str) -> Result<(), String> {
    let Some(paths) = crate::paths::ShellPaths::resolve() else {
        return Ok(());
    };
    delete_credential_at(&paths.credentials_file(), key)
}

/// 指定凭据文件路径加密写入（测试与内部复用）。
pub(crate) fn save_credential_at(
    credentials_path: &Path,
    key: &str,
    value: &str,
) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("credential key cannot be empty".to_owned());
    }
    let secret = std::env::var(ENV_CREDENTIAL_SECRET)
        .ok()
        .map(|raw| raw.trim().to_owned())
        .filter(|raw| !raw.is_empty());
    save_credential_with_secret(credentials_path, key, value, secret.as_deref())
}

/// 指定凭据文件路径删除单个键（测试与内部复用）。
pub(crate) fn delete_credential_at(credentials_path: &Path, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Ok(());
    }
    let mut map = read_credentials_map_for_write(credentials_path)?;
    if map.remove(key).is_none() {
        return Ok(());
    }
    write_credentials_map_atomic(credentials_path, &map)
}

fn save_credential_with_secret(
    credentials_path: &Path,
    key: &str,
    value: &str,
    explicit_secret: Option<&str>,
) -> Result<(), String> {
    let mut map = read_credentials_map_for_write(credentials_path)?;
    if value.trim().is_empty() {
        if map.remove(key).is_some() {
            write_credentials_map_atomic(credentials_path, &map)?;
        }
        return Ok(());
    }
    let cipher_key = if let Some(secret) = explicit_secret {
        sha256(secret.as_bytes())
    } else {
        load_or_create_install_key(&install_key_path(credentials_path))?
    };
    let encrypted = encrypt_v2_value(&cipher_key, value)?;
    map.insert(key.to_owned(), Value::String(encrypted));
    write_credentials_map_atomic(credentials_path, &map)
}

fn read_credentials_map_for_write(credentials_path: &Path) -> Result<Map<String, Value>, String> {
    let metadata = match std::fs::metadata(credentials_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(format!("unable to read NIBI credentials: {error}")),
    };
    if metadata.len() > MAX_CREDENTIALS_BYTES {
        return Err("unable to read NIBI credentials: file is too large".to_owned());
    }
    let text = std::fs::read_to_string(credentials_path)
        .map_err(|error| format!("unable to read NIBI credentials: {error}"))?;
    let Value::Object(map) = serde_json::from_str::<Value>(&text)
        .map_err(|error| format!("unable to read NIBI credentials: {error}"))?
    else {
        return Err("unable to read NIBI credentials: not an object".to_owned());
    };
    Ok(map)
}

fn write_credentials_map_atomic(
    credentials_path: &Path,
    map: &Map<String, Value>,
) -> Result<(), String> {
    let Some(parent) = credentials_path.parent() else {
        return Err("unable to write NIBI credentials: missing parent directory".to_owned());
    };
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("unable to create NIBI credentials directory: {error}"))?;
    let bytes = serde_json::to_vec_pretty(&Value::Object(map.clone()))
        .map_err(|error| format!("unable to serialize NIBI credentials: {error}"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp = parent.join(format!(
        ".credentials.json.tmp-{}-{stamp}",
        std::process::id()
    ));
    let write_res = (|| -> Result<(), String> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|error| format!("unable to stage NIBI credentials: {error}"))?;
        restrict_file_permissions(&file);
        file.write_all(&bytes)
            .map_err(|error| format!("unable to write NIBI credentials: {error}"))?;
        file.write_all(b"\n")
            .map_err(|error| format!("unable to finalize NIBI credentials: {error}"))?;
        Ok(())
    })();
    if let Err(error) = write_res {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    if let Err(rename_err) = std::fs::rename(&temp, credentials_path) {
        #[cfg(windows)]
        {
            if credentials_path.exists() {
                let _ = std::fs::remove_file(credentials_path);
                if std::fs::rename(&temp, credentials_path).is_ok() {
                    return Ok(());
                }
            }
        }
        let _ = std::fs::remove_file(&temp);
        return Err(format!("unable to commit NIBI credentials: {rename_err}"));
    }
    Ok(())
}

#[cfg(unix)]
fn restrict_file_permissions(file: &std::fs::File) {
    use std::os::unix::fs::PermissionsExt;
    let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_file_permissions(_file: &std::fs::File) {}

fn load_or_create_install_key(path: &Path) -> Result<[u8; KEY_BYTES], String> {
    match load_install_key(path) {
        Ok(key) => return Ok(key),
        Err(_) if !path.exists() => {}
        Err(error) => return Err(error),
    }
    let Some(parent) = path.parent() else {
        return Err("credential encrypt failed: install key path has no parent".to_owned());
    };
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("credential encrypt failed: {error}"))?;
    let mut generated = [0u8; KEY_BYTES];
    SystemRandom::new()
        .fill(&mut generated)
        .map_err(|_| "credential encrypt failed: random install key".to_owned())?;
    let encoded = URL_SAFE_NO_PAD.encode(generated);
    let mut suffix = [0u8; 8];
    SystemRandom::new()
        .fill(&mut suffix)
        .map_err(|_| "credential encrypt failed: random staging suffix".to_owned())?;
    let staged = path.with_file_name(format!(
        ".credential-v2.key.tmp-{}",
        URL_SAFE_NO_PAD.encode(suffix)
    ));
    let stage_res = (|| -> Result<(), String> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)
            .map_err(|error| format!("credential encrypt failed: {error}"))?;
        restrict_file_permissions(&file);
        file.write_all(format!("{encoded}\n").as_bytes())
            .map_err(|error| format!("credential encrypt failed: {error}"))?;
        Ok(())
    })();
    if let Err(error) = stage_res {
        let _ = std::fs::remove_file(&staged);
        return Err(error);
    }
    let published = std::fs::hard_link(&staged, path);
    let _ = std::fs::remove_file(&staged);
    match published {
        Ok(()) => load_install_key(path),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => load_install_key(path),
        Err(error) => Err(format!("credential encrypt failed: {error}")),
    }
}

fn encrypt_v2_value(key: &[u8; KEY_BYTES], plaintext: &str) -> Result<String, String> {
    let mut iv = [0u8; IV_BYTES];
    SystemRandom::new()
        .fill(&mut iv)
        .map_err(|_| "credential encrypt failed: random IV".to_owned())?;
    let cipher = UnboundKey::new(&AES_256_GCM, key)
        .map(LessSafeKey::new)
        .map_err(|_| "credential encrypt failed: AES-256 key length".to_owned())?;
    let mut in_out = plaintext.as_bytes().to_vec();
    let tag = cipher
        .seal_in_place_separate_tag(Nonce::assume_unique_for_key(iv), Aad::empty(), &mut in_out)
        .map_err(|_| "credential encrypt failed: seal".to_owned())?;
    Ok(format!(
        "{PREFIX_V2}{}.{}.{}",
        URL_SAFE_NO_PAD.encode(iv),
        URL_SAFE_NO_PAD.encode(tag.as_ref()),
        URL_SAFE_NO_PAD.encode(&in_out)
    ))
}

/// 指定凭据文件路径读取（付费插件门禁可在测试中注入临时文件）。
pub(crate) fn load_credential_at(
    credentials_path: &Path,
    key: &str,
    home: &Path,
) -> Result<Option<String>, String> {
    let secret = std::env::var(ENV_CREDENTIAL_SECRET)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let username = if cfg!(windows) {
        std::env::var("USERNAME").ok()
    } else {
        std::env::var("USER").ok()
    };
    load_credential_from(
        credentials_path,
        key,
        secret.as_deref(),
        home,
        username.as_deref(),
    )
}

fn load_credential_from(
    credentials_path: &Path,
    key: &str,
    explicit_secret: Option<&str>,
    home: &Path,
    username: Option<&str>,
) -> Result<Option<String>, String> {
    let metadata = match std::fs::metadata(credentials_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("unable to read NIBI credentials: {error}")),
    };
    if metadata.len() > MAX_CREDENTIALS_BYTES {
        return Err("unable to read NIBI credentials: file is too large".to_owned());
    }
    let text = match std::fs::read_to_string(credentials_path) {
        Ok(text) => text,
        Err(error) => return Err(format!("unable to read NIBI credentials: {error}")),
    };
    let Value::Object(map) = serde_json::from_str::<Value>(&text)
        .map_err(|error| format!("unable to read NIBI credentials: {error}"))?
    else {
        return Err("unable to read NIBI credentials: not an object".to_owned());
    };
    let Some(Value::String(raw)) = map.get(key) else {
        return Ok(None);
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let plain = decrypt_value(credentials_path, raw, explicit_secret, home, username)?;
    let plain = plain.trim();
    if plain.is_empty() {
        return Ok(None);
    }
    Ok(Some(plain.to_owned()))
}

/// 数据根迁移暂存区的凭据校验结果；不含明文或密文内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialVerification {
    pub credentials_present: bool,
    pub v1_value_count: usize,
    pub v2_value_count: usize,
    pub verified_v1_key: Option<String>,
    pub verified_v2_key: Option<String>,
    pub key_source: &'static str,
    pub skip_reason: Option<&'static str>,
}

const REPRESENTATIVE_CREDENTIAL_KEYS: [&str; 3] = [
    "oauth:nibi:access_token",
    "nibi-jwttoken",
    "nibi:license:token",
];

/// 对指定 `credentials.json` 做真实解密验证（数据根迁移用）。读取失败/结构非法/无法解密
/// 一律 fail-closed；只报告键名与计数，不返回任何明文或密文。
pub(crate) fn verify_credentials_file(
    credentials_path: &Path,
    explicit_secret: Option<&str>,
    home: &Path,
    username: Option<&str>,
) -> Result<CredentialVerification, String> {
    let metadata = match std::fs::metadata(credentials_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(CredentialVerification {
                credentials_present: false,
                v1_value_count: 0,
                v2_value_count: 0,
                verified_v1_key: None,
                verified_v2_key: None,
                key_source: "none",
                skip_reason: Some("credentials-missing"),
            });
        }
        Err(error) => return Err(format!("凭据校验失败：无法读取凭据文件：{error}")),
    };
    if metadata.len() > MAX_CREDENTIALS_BYTES {
        return Err("凭据校验失败：凭据文件过大".to_owned());
    }
    let text = std::fs::read_to_string(credentials_path)
        .map_err(|error| format!("凭据校验失败：无法读取凭据文件：{error}"))?;
    let Value::Object(map) = serde_json::from_str::<Value>(&text)
        .map_err(|error| format!("凭据校验失败：凭据文件不是合法 JSON：{error}"))?
    else {
        return Err("凭据校验失败：凭据文件结构非法".to_owned());
    };
    let mut entries: Vec<(String, String)> = Vec::with_capacity(map.len());
    for (key, value) in map {
        let Value::String(raw) = value else {
            return Err("凭据校验失败：凭据文件结构非法".to_owned());
        };
        entries.push((key, raw));
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    let v1: Vec<_> = entries
        .iter()
        .filter(|(_, value)| value.starts_with(PREFIX_V1))
        .collect();
    let v2: Vec<_> = entries
        .iter()
        .filter(|(_, value)| value.starts_with(PREFIX_V2))
        .collect();
    let pick = |values: &[&(String, String)]| -> Option<(String, String)> {
        for preferred in REPRESENTATIVE_CREDENTIAL_KEYS {
            if let Some(entry) = values.iter().find(|entry| entry.0 == preferred) {
                return Some((entry.0.clone(), entry.1.clone()));
            }
        }
        values
            .first()
            .map(|entry| (entry.0.clone(), entry.1.clone()))
    };

    let mut verified_v1_key = None;
    if let Some((key, value)) = pick(&v1) {
        decrypt_value(credentials_path, &value, explicit_secret, home, username)
            .map_err(|_| format!("凭据校验失败：暂存区 v1 凭据无法解密（{key}）"))?;
        verified_v1_key = Some(key);
    }
    let mut verified_v2_key = None;
    if let Some((key, value)) = pick(&v2) {
        decrypt_value(credentials_path, &value, explicit_secret, home, username)
            .map_err(|_| format!("凭据校验失败：暂存区 v2 凭据无法解密（{key}）"))?;
        verified_v2_key = Some(key);
    }
    let skip_reason = if entries.is_empty() || (v1.is_empty() && v2.is_empty()) {
        Some("no-encrypted-values")
    } else if v2.is_empty() {
        Some("no-v2-values")
    } else {
        None
    };
    Ok(CredentialVerification {
        credentials_present: true,
        v1_value_count: v1.len(),
        v2_value_count: v2.len(),
        verified_v1_key,
        verified_v2_key,
        key_source: if explicit_secret.is_some() {
            "env-secret"
        } else if !v2.is_empty() {
            "install-key"
        } else {
            "none"
        },
        skip_reason,
    })
}

fn decrypt_value(
    credentials_path: &Path,
    value: &str,
    explicit_secret: Option<&str>,
    home: &Path,
    username: Option<&str>,
) -> Result<String, String> {
    if let Some(payload) = value.strip_prefix(PREFIX_V2) {
        let key = if let Some(secret) = explicit_secret {
            sha256(secret.as_bytes())
        } else {
            load_install_key(&install_key_path(credentials_path))?
        };
        return decrypt_payload(&key, payload);
    }
    if let Some(payload) = value.strip_prefix(PREFIX_V1) {
        let key = if let Some(secret) = explicit_secret {
            sha256(secret.as_bytes())
        } else {
            let platform = if cfg!(windows) {
                "win32"
            } else if cfg!(target_os = "macos") {
                "darwin"
            } else {
                "linux"
            };
            let derived = format!(
                "nibi-credential-fallback:{}:{}:{}",
                platform,
                home.display(),
                username.unwrap_or_default()
            );
            sha256(derived.as_bytes())
        };
        return decrypt_payload(&key, payload);
    }
    Ok(value.to_owned())
}

fn install_key_path(credentials_path: &Path) -> PathBuf {
    let parent = credentials_path.parent().unwrap_or_else(|| Path::new(""));
    if parent.file_name().and_then(|name| name.to_str()) == Some(CONFIG_ROOT) {
        return parent
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join(MACHINE_DIR)
            .join(KEY_FILE);
    }
    parent.join(KEY_FILE)
}

fn load_install_key(path: &Path) -> Result<[u8; KEY_BYTES], String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(
                "credential decrypt failed: v2 ciphertext requires an install key or NIBI_CREDENTIAL_SECRET"
                    .to_owned(),
            );
        }
        Err(error) => return Err(format!("credential decrypt failed: {error}")),
    };
    let raw = text.trim();
    if raw.is_empty() {
        return Err("credential decrypt failed: install key is empty".to_owned());
    }
    let bytes = BASE64URL
        .decode(raw)
        .map_err(|_| "credential decrypt failed: install key has invalid format".to_owned())?;
    bytes
        .try_into()
        .map_err(|_| "credential decrypt failed: install key has invalid length".to_owned())
}

fn decrypt_payload(key: &[u8; KEY_BYTES], payload: &str) -> Result<String, String> {
    let parts: Vec<&str> = payload.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|part| part.is_empty()) {
        return Err("credential decrypt failed: invalid ciphertext format".to_owned());
    }
    let decode = |raw: &str| {
        BASE64URL
            .decode(raw)
            .map_err(|_| "credential decrypt failed: invalid ciphertext format".to_owned())
    };
    let iv: [u8; IV_BYTES] = decode(parts[0])?
        .try_into()
        .map_err(|_| "credential decrypt failed: invalid IV length".to_owned())?;
    let tag = decode(parts[1])?;
    if tag.len() != TAG_BYTES {
        return Err("credential decrypt failed: invalid auth tag length".to_owned());
    }
    let mut data = decode(parts[2])?;
    data.extend_from_slice(&tag);
    let key = UnboundKey::new(&AES_256_GCM, key)
        .map(LessSafeKey::new)
        .map_err(|_| "credential decrypt failed: AES-256 key length".to_owned())?;
    let plain = key
        .open_in_place(Nonce::assume_unique_for_key(iv), Aad::empty(), &mut data)
        .map_err(|_| {
            "credential decrypt failed: key mismatch or corrupted ciphertext".to_owned()
        })?;
    String::from_utf8(plain.to_vec())
        .map_err(|_| "credential decrypt failed: plaintext is not UTF-8".to_owned())
}

fn sha256(value: &[u8]) -> [u8; KEY_BYTES] {
    let digest = Sha256::digest(value);
    let mut key = [0u8; KEY_BYTES];
    key.copy_from_slice(&digest);
    key
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PLAINTEXT: &str = "sk-fixture-国";
    const V2_GOLDEN: &str = "enc:v2:AQIDBAUGBwgJCgsM.BvlaWOS5hq9NzTOeoYdfQQ.3UWB-1kTV5gd2NXAeEc";
    const V1_GOLDEN: &str = "enc:v1:AQIDBAUGBwgJCgsM.Qxhn6gD89BXTmfHZacWjAA.TQUQ1GosLA_J7jTQA_E";
    const V1_SECRET: &str = "nibi-test-credential-secret";

    fn temp_root(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "nibi-gpui-credentials-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join(".nibi").join("v2")).expect("temp config");
        root
    }

    fn write_credentials(root: &Path, value: &str) {
        std::fs::write(
            root.join(".nibi").join("v2").join("credentials.json"),
            json!({"oauth:nibi:access_token": value}).to_string(),
        )
        .expect("write credentials");
    }

    #[test]
    fn decrypts_v2_install_key_golden_vector_without_creating_keys() {
        let root = temp_root("v2");
        let key_path = root.join(".nibi").join("machine").join("credential-v2.key");
        let credentials = root.join(".nibi").join("v2").join("credentials.json");

        // 先验证密钥缺失 fail-closed 且不会创建密钥文件。
        write_credentials(&root, V2_GOLDEN);
        assert!(
            load_credential_from(&credentials, "oauth:nibi:access_token", None, &root, None)
                .is_err()
        );
        assert!(!key_path.exists());

        std::fs::create_dir_all(key_path.parent().expect("machine dir")).expect("mkdir");
        let key: Vec<u8> = (1..=32).collect();
        std::fs::write(
            &key_path,
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(key),
        )
        .expect("write key");
        assert_eq!(
            load_credential_from(&credentials, "oauth:nibi:access_token", None, &root, None)
                .expect("decrypt"),
            Some(PLAINTEXT.to_owned())
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn decrypts_v1_golden_vector_and_plaintext_values() {
        let root = temp_root("v1");
        let credentials = root.join(".nibi").join("v2").join("credentials.json");
        write_credentials(&root, V1_GOLDEN);
        assert_eq!(
            load_credential_from(
                &credentials,
                "oauth:nibi:access_token",
                Some(V1_SECRET),
                &root,
                Some("user")
            )
            .expect("decrypt v1"),
            Some(PLAINTEXT.to_owned())
        );

        write_credentials(&root, "plain-value");
        assert_eq!(
            load_credential_from(
                &credentials,
                "oauth:nibi:access_token",
                None,
                &root,
                Some("user")
            )
            .expect("plaintext"),
            Some("plain-value".to_owned())
        );
        assert_eq!(
            load_credential_from(&credentials, "missing-key", None, &root, Some("user"))
                .expect("missing key"),
            None
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn missing_file_and_empty_value_are_none() {
        let root = temp_root("empty");
        let credentials = root.join(".nibi").join("v2").join("credentials.json");
        assert_eq!(
            load_credential_from(&credentials, "k", None, &root, None).expect("missing file"),
            None
        );
        write_credentials(&root, "   ");
        assert_eq!(
            load_credential_from(&credentials, "oauth:nibi:access_token", None, &root, None)
                .expect("empty"),
            None
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn save_encrypts_with_v2_install_key_and_delete_removes_entry() {
        let root = temp_root("roundtrip");
        let key_path = root.join(".nibi").join("machine").join("credential-v2.key");
        let credentials = root.join(".nibi").join("v2").join("credentials.json");
        let sample = "sk-1234567890abcdefghijklmnopqrstuv";

        save_credential_with_secret(&credentials, "provider:test:apiKey", sample, None)
            .expect("save encrypted");
        assert!(key_path.exists(), "install key should be created on save");
        let raw_on_disk = std::fs::read_to_string(&credentials).expect("read credentials");
        assert!(raw_on_disk.contains(PREFIX_V2));
        assert!(!raw_on_disk.contains(sample));
        assert_eq!(
            load_credential_from(&credentials, "provider:test:apiKey", None, &root, None)
                .expect("load roundtrip"),
            Some(sample.to_owned())
        );

        delete_credential_at(&credentials, "provider:test:apiKey").expect("delete");
        assert_eq!(
            load_credential_from(&credentials, "provider:test:apiKey", None, &root, None)
                .expect("load after delete"),
            None
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
