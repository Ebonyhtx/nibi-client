//! 单实例锁与本地 IPC 转交（W0-05）。
//!
//! - 锁：Windows 用命名互斥量（`Local\NIBI.Desktop.GPUI.<配置目录哈希>`），其他平台用
//!   `<config_dir>/gpui-desktop.lock` 文件锁；锁由主实例持有到进程退出。
//! - IPC：主实例监听 `127.0.0.1` 随机端口，把端口与一次性 token 写入
//!   `<config_dir>/gpui-desktop-ipc.json`；第二实例读取端点，把解析好的
//!   [`LaunchRequest`] 通过一行 JSON 转交给主实例，随后退出。
//! - 主实例在后台线程接收转交请求，通过 `smol::channel` 交给窗口层（聚焦窗口并路由深链/工作区）。

use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use smol::channel::{Receiver, Sender, unbounded};

use crate::launch::LaunchRequest;

const ENDPOINT_FILE: &str = "gpui-desktop-ipc.json";
#[cfg(not(windows))]
const LOCK_FILE: &str = "gpui-desktop.lock";
const CONNECT_TIMEOUT: Duration = Duration::from_millis(300);
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_ENDPOINT_BYTES: u64 = 8 * 1024;
pub const FORWARD_RETRY_TIMEOUT: Duration = Duration::from_secs(3);

/// 主实例的 IPC 服务与单实例锁守卫。
pub struct LaunchServer {
    guard: Option<LaunchGuard>,
    receiver: Option<Receiver<LaunchRequest>>,
}

/// 主实例存活期间必须持有的清理守卫：删除自己的端点文件后释放单实例锁。
pub struct LaunchGuard {
    endpoint_file: PathBuf,
    token: String,
    _lock: InstanceLock,
}

impl LaunchServer {
    /// 尝试成为主实例。返回 `Ok(None)` 表示锁已被另一个实例持有（当前进程是第二实例）。
    pub fn try_acquire(config_dir: &Path) -> Result<Option<Self>, String> {
        std::fs::create_dir_all(config_dir)
            .map_err(|error| format!("无法创建配置目录 {}：{error}", config_dir.display()))?;
        let Some(lock) = InstanceLock::try_acquire(config_dir)? else {
            return Ok(None);
        };
        let listener = TcpListener::bind((IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
            .map_err(|error| format!("无法启动单实例 IPC 监听：{error}"))?;
        let port = listener
            .local_addr()
            .map_err(|error| format!("无法读取单实例 IPC 端口：{error}"))?
            .port();
        let token = make_token();
        let endpoint_file = config_dir.join(ENDPOINT_FILE);
        write_endpoint(&endpoint_file, port, &token)?;

        let (sender, receiver) = unbounded();
        let listener_token = token.clone();
        let spawn_result = thread::Builder::new()
            .name("nibi-single-instance-ipc".to_owned())
            .spawn(move || serve_connections(listener, listener_token, sender));
        if let Err(error) = spawn_result {
            let _ = std::fs::remove_file(&endpoint_file);
            return Err(format!("无法启动单实例 IPC 线程：{error}"));
        }

        Ok(Some(Self {
            guard: Some(LaunchGuard {
                endpoint_file,
                token,
                _lock: lock,
            }),
            receiver: Some(receiver),
        }))
    }

    pub fn into_parts(mut self) -> (Receiver<LaunchRequest>, LaunchGuard) {
        let receiver = self.receiver.take().expect("launch receiver");
        let guard = self.guard.take().expect("launch guard");
        (receiver, guard)
    }
}

impl Drop for LaunchGuard {
    fn drop(&mut self) {
        remove_own_endpoint(&self.endpoint_file, &self.token);
    }
}

/// 把启动请求转交给已运行的主实例；主实例还在启动时会在 `timeout` 内重试端点发现/连接。
pub fn forward_to_primary(
    config_dir: &Path,
    request: &LaunchRequest,
    timeout: Duration,
) -> Result<(), String> {
    let endpoint_file = config_dir.join(ENDPOINT_FILE);
    let deadline = Instant::now() + timeout;
    loop {
        let error = match try_forward_once(&endpoint_file, request) {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        if Instant::now() >= deadline {
            return Err(format!("无法把启动请求转交给已运行的 NIBI 实例：{error}"));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn try_forward_once(endpoint_file: &Path, request: &LaunchRequest) -> Result<(), String> {
    let metadata =
        std::fs::metadata(endpoint_file).map_err(|error| format!("读取单实例端点失败：{error}"))?;
    if metadata.len() > MAX_ENDPOINT_BYTES {
        return Err("单实例端点文件过大".to_owned());
    }
    let text = std::fs::read_to_string(endpoint_file)
        .map_err(|error| format!("读取单实例端点失败：{error}"))?;
    let endpoint: Value =
        serde_json::from_str(&text).map_err(|error| format!("解析单实例端点失败：{error}"))?;
    let port = endpoint["port"]
        .as_u64()
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port != 0)
        .ok_or_else(|| "单实例端点缺少有效端口".to_owned())?;
    let token = endpoint["token"]
        .as_str()
        .filter(|token| !token.is_empty())
        .ok_or_else(|| "单实例端点缺少 token".to_owned())?;

    let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let mut stream =
        TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(IO_TIMEOUT))
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(|error| error.to_string())?;
    let payload = json!({
        "token": token,
        "request": request.to_json(),
    });
    let mut line = payload.to_string();
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|error| format!("发送启动请求失败：{error}"))?;
    stream.flush().map_err(|error| error.to_string())?;
    let mut response = String::new();
    BufReader::new(stream)
        .read_line(&mut response)
        .map_err(|error| format!("等待主实例确认失败：{error}"))?;
    let response: Value =
        serde_json::from_str(&response).map_err(|error| format!("主实例响应无法解析：{error}"))?;
    if response["ok"].as_bool() == Some(true) {
        Ok(())
    } else {
        Err("主实例拒绝了启动请求".to_owned())
    }
}

fn serve_connections(listener: TcpListener, token: String, sender: Sender<LaunchRequest>) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            break;
        };
        let _ = handle_connection(stream, &token, &sender);
    }
}

fn handle_connection(
    stream: TcpStream,
    token: &str,
    sender: &Sender<LaunchRequest>,
) -> Result<(), String> {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let Ok(clone) = stream.try_clone() else {
        return Err("无法复制 IPC 连接".to_owned());
    };
    let mut line = String::new();
    let mut reader = BufReader::new(clone);
    reader
        .read_line(&mut line)
        .map_err(|error| format!("读取启动请求失败：{error}"))?;
    let mut writer = stream;
    let Ok(payload) = serde_json::from_str::<Value>(&line) else {
        let _ = writeln!(writer, "{}", json!({"ok": false, "error": "invalid json"}));
        return Ok(());
    };
    if payload["token"].as_str() != Some(token) {
        let _ = writeln!(writer, "{}", json!({"ok": false, "error": "unauthorized"}));
        return Ok(());
    }
    let request = LaunchRequest::from_json(&payload["request"]);
    let accepted = sender.try_send(request).is_ok();
    let _ = writeln!(writer, "{}", json!({"ok": accepted}));
    Ok(())
}

fn write_endpoint(endpoint_file: &Path, port: u16, token: &str) -> Result<(), String> {
    let temp = endpoint_file.with_extension(format!("tmp-{}", std::process::id()));
    let body = json!({"port": port, "token": token}).to_string();
    std::fs::write(&temp, body).map_err(|error| format!("写入单实例端点失败：{error}"))?;
    if let Err(error) = std::fs::rename(&temp, endpoint_file) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("发布单实例端点失败：{error}"));
    }
    Ok(())
}

fn remove_own_endpoint(endpoint_file: &Path, token: &str) {
    let Ok(text) = std::fs::read_to_string(endpoint_file) else {
        return;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    if value["token"].as_str() == Some(token) {
        let _ = std::fs::remove_file(endpoint_file);
    }
}

fn make_token() -> String {
    static TOKEN_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let sequence = TOKEN_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let pid = u64::from(std::process::id());
    let stack_marker = 0u8;
    let stack = (&stack_marker as *const u8) as usize as u64;
    let mut first = fnv1a64(nanos.to_le_bytes().as_slice());
    first ^= fnv1a64(pid.to_le_bytes().as_slice()).rotate_left(17);
    first ^= fnv1a64(stack.to_le_bytes().as_slice()).rotate_left(41);
    first ^= fnv1a64(sequence.to_le_bytes().as_slice()).rotate_left(23);
    let second = fnv1a64(first.to_le_bytes().as_slice()).rotate_left(7) ^ nanos as u64 ^ sequence;
    format!("{first:016x}{second:016x}")
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(windows)]
struct InstanceLock {
    handle: isize,
}

#[cfg(windows)]
impl InstanceLock {
    fn try_acquire(config_dir: &Path) -> Result<Option<Self>, String> {
        use windows_sys::Win32::Foundation::{
            CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, SetLastError,
        };
        use windows_sys::Win32::System::Threading::CreateMutexW;

        let normalized = config_dir
            .to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase();
        let name = format!(
            "Local\\NIBI.Desktop.GPUI.{:016x}",
            fnv1a64(normalized.as_bytes())
        );
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` 以 NUL 结尾且在调用期间存活；句柄由本结构拥有，Drop 时关闭。
        unsafe {
            SetLastError(0);
            let handle = CreateMutexW(std::ptr::null(), 0, wide.as_ptr());
            if handle.is_null() {
                return Err(format!(
                    "创建单实例命名互斥量失败：{}",
                    std::io::Error::last_os_error()
                ));
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                return Ok(None);
            }
            Ok(Some(Self {
                handle: handle as isize,
            }))
        }
    }
}

#[cfg(windows)]
impl Drop for InstanceLock {
    fn drop(&mut self) {
        // SAFETY: 句柄来自成功的 CreateMutexW，只在这里关闭一次。
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.handle as _);
        }
    }
}

#[cfg(not(windows))]
struct InstanceLock {
    file: std::fs::File,
}

#[cfg(not(windows))]
impl InstanceLock {
    fn try_acquire(config_dir: &Path) -> Result<Option<Self>, String> {
        use std::fs::OpenOptions;
        use std::fs::TryLockError;

        let path = config_dir.join(LOCK_FILE);
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| format!("打开单实例锁文件失败：{error}"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(format!("获取单实例锁失败：{error}")),
        }
    }
}

#[cfg(not(windows))]
impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-si-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp config dir");
        dir
    }

    #[test]
    fn second_instance_forwards_launch_request_and_primary_reacquires_after_drop() {
        let dir = temp_config_dir("forward");
        let server = LaunchServer::try_acquire(&dir)
            .expect("acquire")
            .expect("primary");
        assert!(
            LaunchServer::try_acquire(&dir)
                .expect("second attempt")
                .is_none(),
            "同一配置目录第二次获取锁应失败"
        );

        let request = LaunchRequest {
            deep_link: Some("nibi://share/import?code=xyz".to_owned()),
            open_workspace: Some(dir.to_string_lossy().into_owned()),
        };
        forward_to_primary(&dir, &request, Duration::from_secs(2)).expect("forward");
        let received = server
            .receiver
            .as_ref()
            .expect("receiver")
            .recv_blocking()
            .expect("primary receives request");
        assert_eq!(received, request);

        let (receiver, guard) = server.into_parts();
        // 守卫 Drop 后释放锁并删除端点文件，下一次启动可重新成为主实例。
        drop(guard);
        let next = LaunchServer::try_acquire(&dir)
            .expect("re-acquire")
            .expect("primary again");
        drop(next);
        drop(receiver);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn launch_request_json_round_trip_keeps_only_known_fields() {
        let request = LaunchRequest {
            deep_link: None,
            open_workspace: Some("/tmp/ws".to_owned()),
        };
        let json = request.to_json();
        assert_eq!(LaunchRequest::from_json(&json), request);
        assert!(json.get("other").is_none());
    }

    #[test]
    fn unique_tokens_are_hex_and_fresh() {
        let first = make_token();
        let second = make_token();
        assert_eq!(first.len(), 32);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }

    #[test]
    fn parsed_endpoint_rejects_bad_payloads() {
        let dir = temp_config_dir("endpoint");
        let missing = dir.join("missing.json");
        assert!(try_forward_once(&missing, &LaunchRequest::default()).is_err());
        let bad = dir.join(ENDPOINT_FILE);
        std::fs::write(&bad, r#"{"port":0,"token":""}"#).expect("write bad endpoint");
        assert!(try_forward_once(&bad, &LaunchRequest::default()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
