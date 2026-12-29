//! `nibi-rs serve` 参数解析、非回环高熵 Token 门禁与常量时间比较。
//!
//! 安全规则：
//! - 绑定非回环地址（如 `0.0.0.0`、`::`、局域网 IP）且未显式传入 `--no-token` 时，
//!   强制生成高熵 token（基于 `UuidSource::uuid()` 两个 OS 随机 v4 UUID + `nibi_kernel_base::random::u64()`
//!   经 SHA-256 摘要，不使用弱时间戳）；
//! - 所有 token 值均封装为 [`RedactedString`]，禁止出现在 `Debug`、日志或错误文本中；
//! - 所有 token 校验统一经 [`tokens_equal_constant_time`] 执行（SHA-256 归一化后定长异或，不短路泄露前缀）。

use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use nibi_kernel_base::secret::{EnvSnapshot, RedactedString};
use nibi_kernel_node_store::UuidSource;
use sha2::{Digest, Sha256};

/// 默认监听地址（回环地址）。
pub(crate) const DEFAULT_HOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
/// 默认监听端口（支持 `--port 0` 自动选端口）。
pub(crate) const DEFAULT_PORT: u16 = 3030;

/// `serve` 支持的子动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServeAction {
    Start,
    Status,
    Stop,
    Restart,
    Manifest,
}

/// 平台守护服务单元模板类型（仅生成文本，不擅自安装）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServicePlatform {
    Systemd,
    Launchd,
    Schtasks,
}

/// 解析后的 `serve` 配置。`auth_token` 使用 [`RedactedString`] 避免误打印。
#[derive(Debug, Clone)]
pub(crate) struct ServeArgs {
    pub action: ServeAction,
    pub workspace: PathBuf,
    pub host: IpAddr,
    pub port: u16,
    pub auth_token: Option<RedactedString>,
    pub token_file: Option<PathBuf>,
    pub token_generated: bool,
    pub no_token: bool,
    pub web: bool,
    pub daemon: bool,
    pub daemon_worker: bool,
    pub wait: bool,
    pub state_dir: PathBuf,
    pub service_template: Option<ServicePlatform>,
}

/// 判断 IP 是否严格属于回环地址（规范化 IPv4-mapped IPv6，如 `::ffff:127.0.0.1`）。
pub(crate) fn is_loopback_ip(ip: IpAddr) -> bool {
    ip.to_canonical().is_loopback()
}

/// 解析 `--host` 字符串（仅接受 IP 字面量与 `localhost`，不在解析期触发 DNS）。
pub(crate) fn parse_host(raw: &str) -> anyhow::Result<IpAddr> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("--host cannot be empty");
    }
    let normalized = trimmed
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(trimmed);
    if normalized.eq_ignore_ascii_case("localhost") {
        return Ok(DEFAULT_HOST);
    }
    normalized
        .parse::<IpAddr>()
        .with_context(|| format!("invalid --host IP address: {trimmed}"))
}

/// 基于注入的 OS 随机 [`UuidSource`] + SHA-256 生成 256 位十六进制高熵 token（无时间戳弱随机）。
pub(crate) fn generate_csprng_token(uuids: &dyn UuidSource) -> RedactedString {
    let mut hasher = Sha256::new();
    hasher.update(b"nibi-rs-serve-token-v1:");
    hasher.update(uuids.uuid().as_bytes());
    hasher.update(b":");
    hasher.update(uuids.uuid().as_bytes());
    hasher.update(b":");
    hasher.update(nibi_kernel_base::random::u64().to_le_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    RedactedString::new(hex)
}

/// 常量时间 token 比较（对齐 `packages/server/src/http.ts:257-261`）：
/// 先分别做 SHA-256 消除长度差异，再对 32 字节全量异或累加并用 `black_box` 防止短路优化泄露前缀。
pub(crate) fn tokens_equal_constant_time(candidate: &str, expected: &str) -> bool {
    let candidate_digest = Sha256::digest(candidate.as_bytes());
    let expected_digest = Sha256::digest(expected.as_bytes());
    let mut diff: u8 = 0;
    for (left, right) in candidate_digest.iter().zip(expected_digest.iter()) {
        diff |= left ^ right;
    }
    std::hint::black_box(diff) == 0
}

/// 解析 `nibi-rs serve` 后的参数切片。
pub(crate) fn parse(
    args: &[String],
    env: &EnvSnapshot,
    cwd: &Path,
    uuids: &dyn UuidSource,
) -> anyhow::Result<ServeArgs> {
    let mut action = ServeAction::Start;
    let mut action_explicit = false;
    let mut workspace: Option<PathBuf> = None;
    let mut host = DEFAULT_HOST;
    let mut port = DEFAULT_PORT;
    let mut explicit_token: Option<RedactedString> = None;
    let mut token_file: Option<PathBuf> = None;
    let mut no_token = false;
    let mut web = false;
    let mut daemon = false;
    let mut daemon_worker = false;
    let mut wait = false;
    let mut state_dir: Option<PathBuf> = None;
    let mut service_template: Option<ServicePlatform> = None;

    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "start" | "status" | "stop" | "restart" | "manifest" if !action_explicit => {
                action = match arg {
                    "start" => ServeAction::Start,
                    "status" => ServeAction::Status,
                    "stop" => ServeAction::Stop,
                    "restart" => ServeAction::Restart,
                    _ => ServeAction::Manifest,
                };
                action_explicit = true;
            }
            "--workspace" => {
                let value = next_value(args, &mut index, "--workspace")?;
                workspace = Some(PathBuf::from(value));
            }
            "--host" => {
                let value = next_value(args, &mut index, "--host")?;
                host = parse_host(value)?;
            }
            "--port" => {
                let value = next_value(args, &mut index, "--port")?;
                port = value
                    .parse::<u16>()
                    .with_context(|| format!("invalid --port value: {value}"))?;
            }
            "--token" => {
                let value = next_value(args, &mut index, "--token")?.trim();
                if value.is_empty() {
                    bail!("--token cannot be empty");
                }
                explicit_token = Some(RedactedString::new(value));
            }
            "--token-file" => {
                let value = next_value(args, &mut index, "--token-file")?.trim();
                if value.is_empty() {
                    bail!("--token-file cannot be empty");
                }
                token_file = Some(PathBuf::from(value));
            }
            "--no-token" => {
                no_token = true;
            }
            "--web" => {
                web = true;
            }
            "--daemon" => {
                daemon = true;
            }
            "--daemon-worker" => {
                daemon_worker = true;
            }
            "--wait" => {
                wait = true;
            }
            "--state-dir" => {
                let value = next_value(args, &mut index, "--state-dir")?;
                if value.trim().is_empty() {
                    bail!("--state-dir cannot be empty");
                }
                state_dir = Some(PathBuf::from(value));
            }
            "--service-template" => {
                let value = next_value(args, &mut index, "--service-template")?;
                service_template = Some(match value {
                    "systemd" => ServicePlatform::Systemd,
                    "launchd" => ServicePlatform::Launchd,
                    "schtasks" => ServicePlatform::Schtasks,
                    other => {
                        bail!(
                            "unsupported --service-template: {other} (expected systemd|launchd|schtasks)"
                        )
                    }
                });
            }
            other => {
                if let Some(value) = other.strip_prefix("--workspace=") {
                    if value.trim().is_empty() {
                        bail!("--workspace cannot be empty");
                    }
                    workspace = Some(PathBuf::from(value));
                } else if let Some(value) = other.strip_prefix("--host=") {
                    host = parse_host(value)?;
                } else if let Some(value) = other.strip_prefix("--port=") {
                    port = value
                        .parse::<u16>()
                        .with_context(|| format!("invalid --port value: {value}"))?;
                } else if let Some(value) = other.strip_prefix("--token=") {
                    let trimmed = value.trim();
                    if trimmed.is_empty() {
                        bail!("--token cannot be empty");
                    }
                    explicit_token = Some(RedactedString::new(trimmed));
                } else if let Some(value) = other.strip_prefix("--token-file=") {
                    let trimmed = value.trim();
                    if trimmed.is_empty() {
                        bail!("--token-file cannot be empty");
                    }
                    token_file = Some(PathBuf::from(trimmed));
                } else if let Some(value) = other.strip_prefix("--state-dir=") {
                    if value.trim().is_empty() {
                        bail!("--state-dir cannot be empty");
                    }
                    state_dir = Some(PathBuf::from(value));
                } else if let Some(value) = other.strip_prefix("--service-template=") {
                    service_template = Some(match value {
                        "systemd" => ServicePlatform::Systemd,
                        "launchd" => ServicePlatform::Launchd,
                        "schtasks" => ServicePlatform::Schtasks,
                        unknown => {
                            bail!(
                                "unsupported --service-template: {unknown} (expected systemd|launchd|schtasks)"
                            )
                        }
                    });
                } else {
                    bail!("unknown serve argument: {other}");
                }
            }
        }
        index += 1;
    }

    if explicit_token.is_some() && no_token {
        bail!("--token and --no-token cannot be used together");
    }
    if token_file.is_some() && no_token {
        bail!("--token-file and --no-token cannot be used together");
    }
    if explicit_token.is_some() && token_file.is_some() {
        bail!("--token and --token-file cannot be used together");
    }

    let workspace = workspace
        .or_else(|| {
            env.get("NIBI_SERVER_WORKSPACE")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| cwd.to_path_buf());

    let state_dir = state_dir
        .or_else(|| {
            env.get("NIBI_SERVER_STATE_DIR")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| workspace.join(".nibi").join("serve"));

    // 允许环境变量提供默认 token（与 packages/server/src/http.ts 的 NIBI_SERVER_TOKEN 对齐）。
    let env_token = if no_token || explicit_token.is_some() || token_file.is_some() {
        None
    } else {
        env.get("NIBI_SERVER_TOKEN")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(RedactedString::new)
    };

    let mut auth_token = explicit_token.or(env_token);
    let mut token_generated = false;

    // 安全门禁：非回环地址监听且未显式 --no-token / --token-file 时，必须具备高熵 ingress token。
    if matches!(action, ServeAction::Start | ServeAction::Restart)
        && !is_loopback_ip(host)
        && !no_token
        && token_file.is_none()
        && auth_token.is_none()
    {
        auth_token = Some(generate_csprng_token(uuids));
        token_generated = true;
    }

    Ok(ServeArgs {
        action,
        workspace,
        host,
        port,
        auth_token,
        token_file,
        token_generated,
        no_token,
        web,
        daemon,
        daemon_worker,
        wait,
        state_dir,
        service_template,
    })
}

fn next_value<'a>(args: &'a [String], index: &mut usize, flag: &str) -> anyhow::Result<&'a str> {
    let next = *index + 1;
    let Some(value) = args.get(next) else {
        bail!("missing value for {flag}");
    };
    *index = next;
    Ok(value.as_str())
}
