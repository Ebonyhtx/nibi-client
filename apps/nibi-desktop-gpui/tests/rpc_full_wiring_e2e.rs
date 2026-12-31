//! Full-wiring anti-stub integration E2E tests over the real loopback RFC 6455 WebSocket RPC
//! bridge (`RpcBridge`), verifying real disk persistence, SQLite storage, AES-256-GCM encryption,
//! Git worktrees/checkpoints/identity, `notify` file watching, loopback HTTP/webhook/updater
//! flows, native CUA broker probing, custom protocols, and real `nibi-rs` kernel V4 operations.

use std::ffi::OsString;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock, RwLockWriteGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use nibi_desktop_gpui::attachment_upload::{encode_chunk_base64, plan_upload};
use nibi_desktop_gpui::embedded_assets;
use nibi_desktop_gpui::extensions::ExtensionPaths;
use nibi_desktop_gpui::host::Host;
use nibi_desktop_gpui::paths::ShellPaths;
use nibi_desktop_gpui::rpc_bridge::{RpcBridge, RpcBridgeConfig};
use nibi_desktop_gpui::updater::updates_pending_dir;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use url::Url;
use wry::http::header::CONTENT_SECURITY_POLICY;
use wry::http::{Request, StatusCode};

static ENV_RW_LOCK: RwLock<()> = RwLock::new(());
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const DUMMY_API_KEY: &str = "sk-1234567890abcdefghijklmnopqrstuv";

// ── Shared Isolation Guards & Real-Kernel Discovery ──────────────────────────

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let pid = std::process::id();
        let name = format!("nibi-gpui-wiring-e2e-{label}-{pid}-{seq}-{nanos}");
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).expect("create isolated e2e temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct EnvGuard {
    saved: Vec<(&'static str, Option<OsString>)>,
    _lock: RwLockWriteGuard<'static, ()>,
}

impl EnvGuard {
    fn acquire(updates: &[(&'static str, Option<OsString>)]) -> Self {
        let lock = ENV_RW_LOCK.write().unwrap_or_else(PoisonError::into_inner);
        let mut saved = Vec::with_capacity(updates.len());
        for (key, value) in updates {
            saved.push((*key, std::env::var_os(key)));
            // SAFETY: ENV_RW_LOCK write lock serializes all env mutations in this test binary.
            unsafe {
                match value {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
        Self { saved, _lock: lock }
    }

    fn set_extra(&mut self, key: &'static str, value: Option<OsString>) {
        if !self.saved.iter().any(|(existing, _)| *existing == key) {
            self.saved.push((key, std::env::var_os(key)));
        }
        // SAFETY: self._lock holds ENV_RW_LOCK write lock across this mutation.
        unsafe {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, original) in self.saved.iter().rev() {
            // SAFETY: Drop runs before _lock drops, so ENV_RW_LOCK write lock is still held.
            unsafe {
                match original {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

struct IsolatedEnv {
    home: PathBuf,
    storage: PathBuf,
    workspace: PathBuf,
    temp: TempDirGuard,
    env: EnvGuard,
}

impl IsolatedEnv {
    fn new(label: &str) -> Self {
        let temp = TempDirGuard::new(label);
        let home = temp.path().join("home");
        let data_base = temp.path().join("data-base");
        let storage = temp.path().join("storage");
        let settings = temp.path().join("settings");
        let workspace = temp.path().join("workspace");
        for dir in [&home, &data_base, &storage, &settings, &workspace] {
            fs::create_dir_all(dir).expect("create isolated subdir");
        }
        let env = EnvGuard::acquire(&[
            ("HOME", Some(home.as_os_str().to_owned())),
            ("USERPROFILE", Some(home.as_os_str().to_owned())),
            ("NIBI_DATA_BASE_DIR", Some(data_base.as_os_str().to_owned())),
            ("NIBI_STORAGE_DIR", Some(storage.as_os_str().to_owned())),
            ("NIBI_SETTINGS_DIR", Some(settings.as_os_str().to_owned())),
            ("NIBI_HEADLESS_NOTIFICATIONS", Some(OsString::from("1"))),
            ("NIBI_HEADLESS_DIALOGS", Some(OsString::from("1"))),
            ("NIBI_UPDATE_DRY_RUN_INSTALL", Some(OsString::from("1"))),
            ("NIBI_AUTO_UPDATE_DISABLED", None),
            ("NIBI_AUTO_UPDATE_DEV_VERSION", None),
            ("NIBI_UPDATE_FEED_URL", None),
            ("NIBI_LINUX_PACKAGE_TYPE", None),
            ("APPIMAGE", None),
            ("NIBI_BASE_URL", None),
            ("NIBI_ENDPOINT_ORIGIN", None),
            ("NIBI_SSH_CONFIG_PATH", None),
            ("NIBI_KERNEL_BIN", None),
        ]);
        Self {
            home,
            storage,
            workspace,
            temp,
            env,
        }
    }

    fn set_env(&mut self, key: &'static str, value: Option<OsString>) {
        self.env.set_extra(key, value);
    }

    fn start_bridge(&self, app_version: &str) -> Arc<RpcBridge> {
        RpcBridge::start(RpcBridgeConfig {
            initial_workspace: Some(self.workspace.clone()),
            snapshot_mode: false,
            snapshot_scene: None,
            app_version: app_version.to_owned(),
            device_id: "e2e-device-id".to_owned(),
            shell_sender: None,
        })
        .expect("start RpcBridge")
    }

    fn ws_str(&self) -> String {
        self.workspace.to_string_lossy().into_owned()
    }
}

fn kernel_binary_name() -> &'static str {
    if cfg!(windows) {
        "nibi-rs.exe"
    } else {
        "nibi-rs"
    }
}

fn locate_real_kernel_bin() -> Option<PathBuf> {
    if let Some(configured) = std::env::var_os("NIBI_REAL_KERNEL_BIN") {
        let raw = configured.to_string_lossy();
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let fallback = manifest_dir
        .join("..")
        .join("..")
        .join("kernel")
        .join("target")
        .join("release")
        .join(kernel_binary_name());
    fallback.is_file().then_some(fallback)
}

fn require_real_kernel_or_skip() -> Option<PathBuf> {
    let required = std::env::var("NIBI_REQUIRE_REAL_KERNEL")
        .map(|value| value.trim() == "1")
        .unwrap_or(false);
    if let Some(bin) = locate_real_kernel_bin() {
        return Some(bin);
    }
    let bin_name = kernel_binary_name();
    assert!(
        !required,
        "NIBI_REQUIRE_REAL_KERNEL=1 but real nibi-rs binary was not found \
         (checked NIBI_REAL_KERNEL_BIN and ../../kernel/target/release/{bin_name})"
    );
    None
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn percent_encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn run_git(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

// ── Loopback RFC 6455 WebSocket RPC Client ───────────────────────────────────

fn mask_client_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mask = [0x37u8, 0xfa, 0x21, 0x3d];
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | (opcode & 0x0f));
    let len = payload.len();
    if len <= 125 {
        out.push(0x80 | (len as u8));
    } else if len <= u16::MAX as usize {
        out.push(0x80 | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    out.extend_from_slice(&mask);
    for (idx, b) in payload.iter().enumerate() {
        out.push(*b ^ mask[idx & 3]);
    }
    out
}

struct WsRpcClient {
    stream: TcpStream,
    next_id: u64,
    events: Vec<Value>,
}

impl WsRpcClient {
    fn connect(bridge: &RpcBridge) -> Self {
        let mut stream = TcpStream::connect(("127.0.0.1", bridge.port())).expect("connect rpc ws");
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .expect("set read timeout");
        stream
            .set_write_timeout(Some(Duration::from_secs(10)))
            .expect("set write timeout");
        let token = bridge.token();
        let req = format!(
            "GET /rpc?token={token} HTTP/1.1\r\n\
             Host: 127.0.0.1\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).expect("write ws upgrade");
        stream.flush().expect("flush ws upgrade");

        let mut head_buf = Vec::new();
        let mut byte = [0u8; 1];
        while !head_buf.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).expect("read ws upgrade head");
            head_buf.push(byte[0]);
        }
        let head = String::from_utf8(head_buf).expect("utf8 ws upgrade head");
        let upgraded = head.starts_with("HTTP/1.1 101");
        assert!(upgraded, "ws upgrade failed: {head}");
        assert!(
            head.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="),
            "missing RFC 6455 Sec-WebSocket-Accept: {head}"
        );
        Self {
            stream,
            next_id: 1,
            events: Vec::new(),
        }
    }

    fn read_frame(&mut self, timeout: Duration) -> Result<Option<(u8, Vec<u8>)>, String> {
        self.stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| format!("set_read_timeout failed: {e}"))?;
        let mut hdr = [0u8; 2];
        match self.stream.read_exact(&mut hdr) {
            Ok(()) => {}
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Ok(None);
            }
            Err(err) => return Err(format!("read ws header failed: {err}")),
        }
        self.stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .map_err(|e| format!("restore read timeout failed: {e}"))?;
        let opcode = hdr[0] & 0x0f;
        let len_code = hdr[1] & 0x7f;
        let len = if len_code <= 125 {
            usize::from(len_code)
        } else if len_code == 126 {
            let mut ext = [0u8; 2];
            self.stream
                .read_exact(&mut ext)
                .map_err(|e| format!("read ext16 failed: {e}"))?;
            usize::from(u16::from_be_bytes(ext))
        } else {
            let mut ext = [0u8; 8];
            self.stream
                .read_exact(&mut ext)
                .map_err(|e| format!("read ext64 failed: {e}"))?;
            u64::from_be_bytes(ext) as usize
        };
        let mut body = vec![0u8; len];
        if len > 0 {
            self.stream
                .read_exact(&mut body)
                .map_err(|e| format!("read ws body failed: {e}"))?;
        }
        if opcode == 0x9 {
            let pong = mask_client_frame(0xA, &body);
            let _ = self.stream.write_all(&pong);
            let _ = self.stream.flush();
            return Ok(Some((opcode, body)));
        }
        Ok(Some((opcode, body)))
    }

    fn rpc_call_raw(
        &mut self,
        domain: &str,
        service: &str,
        method: &str,
        args: Vec<Value>,
    ) -> Result<Value, Value> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let payload = json!({
            "id": id,
            "domain": domain,
            "service": service,
            "method": method,
            "args": args,
        })
        .to_string();
        let frame = mask_client_frame(0x1, payload.as_bytes());
        self.stream.write_all(&frame).expect("send rpc frame");
        self.stream.flush().expect("flush rpc frame");

        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "RPC timeout waiting for {domain}:{service}.{method} (id={id})"
            );
            let step = remaining.min(Duration::from_millis(500));
            let Some((opcode, body)) = self.read_frame(step).expect("read rpc frame") else {
                continue;
            };
            if opcode != 0x1 {
                continue;
            }
            let parsed: Value = serde_json::from_slice(&body).expect("parse rpc json frame");
            if parsed.get("event") == Some(&json!(true)) {
                self.events.push(parsed);
                continue;
            }
            if parsed.get("id") == Some(&json!(id)) {
                if parsed.get("ok") == Some(&json!(true)) {
                    return Ok(parsed["result"].clone());
                }
                return Err(parsed["error"].clone());
            }
        }
    }

    fn call_service(&mut self, service: &str, method: &str, args: Vec<Value>) -> Value {
        self.rpc_call_raw("service", service, method, args)
            .unwrap_or_else(|err| panic!("service {service}.{method} failed: {err}"))
    }

    fn call_platform(&mut self, method: &str, args: Vec<Value>) -> Value {
        self.rpc_call_raw("platform", "platform", method, args)
            .unwrap_or_else(|err| panic!("platform.{method} failed: {err}"))
    }

    fn subscribe_service(
        &mut self,
        service: &str,
        event_name: &str,
        arg: Option<Value>,
        sub_id: Option<&str>,
    ) {
        let mut args = vec![json!(event_name)];
        if let Some(a) = arg {
            args.push(a);
            if let Some(sid) = sub_id {
                args.push(json!(sid));
            }
        } else if let Some(sid) = sub_id {
            args.push(Value::Null);
            args.push(json!(sid));
        }
        let _ = self.call_service(service, "__listen__", args);
    }

    fn wait_for_event<F>(&mut self, timeout: Duration, predicate: F) -> Value
    where
        F: Fn(&Value) -> bool,
    {
        if let Some(idx) = self.events.iter().position(&predicate) {
            return self.events.remove(idx);
        }
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                panic!(
                    "timed out waiting for WebSocket event; buffered={:?}",
                    self.events
                );
            }
            let step = remaining.min(Duration::from_millis(200));
            let Some((opcode, body)) = self.read_frame(step).expect("read event frame") else {
                continue;
            };
            if opcode != 0x1 {
                continue;
            }
            let parsed: Value = serde_json::from_slice(&body).expect("parse event json");
            if parsed.get("event") == Some(&json!(true)) {
                if predicate(&parsed) {
                    return parsed;
                }
                self.events.push(parsed);
            }
        }
    }

    fn close(mut self) {
        let close_frame = mask_client_frame(0x8, &[]);
        let _ = self.stream.write_all(&close_frame);
        let _ = self.stream.flush();
    }
}

fn http_get_raw(port: u16, target: &str) -> (String, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect http");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set http timeout");
    let req = format!(
        "GET {target} HTTP/1.1\r\n\
         Host: 127.0.0.1\r\n\
         Connection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).expect("write http get");
    stream.flush().expect("flush http get");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read http response");
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http header separator");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let body = raw[split + 4..].to_vec();
    (head, body)
}

// ── (a) Provider Settings, Encrypted Credentials & Model Selection ───────────

#[test]
fn e2e_a_provider_settings_credentials_and_model_selection_persist() {
    let mut env = IsolatedEnv::new("domain-a");
    if let Some(kernel_bin) = locate_real_kernel_bin() {
        let bin_os = kernel_bin.as_os_str().to_owned();
        env.set_env("NIBI_KERNEL_BIN", Some(bin_os));
    }
    let paths = ShellPaths::resolve().expect("resolve isolated ShellPaths");

    let bridge1 = env.start_bridge("4.3.0-e2e");
    let mut ws1 = WsRpcClient::connect(&bridge1);
    ws1.subscribe_service("provider-settings", "onDidChange", None, Some("ps1"));
    ws1.subscribe_service("model-selection", "onDidChange", None, Some("ms1"));

    let created = ws1.call_service(
        "provider-settings",
        "createPersonalProvider",
        vec![json!({
            "providerName": "E2E Custom Provider",
            "locale": "en-US",
        })],
    );
    let provider_id = created["providerId"]
        .as_str()
        .expect("created providerId")
        .to_owned();
    assert!(provider_id.starts_with("personal:"));

    let ps_evt = ws1.wait_for_event(Duration::from_secs(5), |ev| {
        ev["service"] == json!("provider-settings") && ev["name"] == json!("onDidChange")
    });
    assert!(ps_evt["payload"]["providers"].is_array());

    let overlay_view = ws1.call_service(
        "provider-settings",
        "savePersonalProviderOverlay",
        vec![
            json!(provider_id),
            json!({
                "group": "standard-personal",
                "access": {
                    "type": "api-key",
                    "apiKey": DUMMY_API_KEY,
                },
                "api": {
                    "type": "openai-chat-completions",
                    "baseUrl": "https://api.example.invalid/v1",
                },
            }),
            json!({
                "providerName": "E2E Custom Provider",
                "enabled": true,
            }),
        ],
    );
    assert!(overlay_view["providers"].is_array());

    let model_view = ws1.call_service(
        "provider-settings",
        "addPersonalModel",
        vec![
            json!(provider_id),
            json!("e2e-model-pro"),
            json!({
                "enabled": true,
                "properties": { "contextWindow": 128_000 },
                "optionSpecs": {
                    "reasoningLevel": {
                        "values": ["off", "low", "medium", "high"],
                        "map": "{}",
                    },
                    "maxOutputTokens": {
                        "max": 16_384,
                        "map": "{}",
                    },
                },
            }),
            json!(false),
        ],
    );
    let added_provider = model_view["providers"]
        .as_array()
        .expect("providers array")
        .iter()
        .find(|p| p["providerId"] == json!(provider_id))
        .expect("provider in view");
    assert_eq!(added_provider["executable"], json!(true));
    let has_model = added_provider["models"]
        .as_array()
        .expect("models array")
        .iter()
        .any(|m| m["modelId"] == json!("e2e-model-pro") && m["selectable"] == json!(true));
    assert!(has_model);

    let sel_view = ws1.call_service(
        "model-selection",
        "setPreferredSelection",
        vec![json!({
            "providerId": provider_id,
            "modelId": "e2e-model-pro",
            "options": { "reasoningLevel": "low" },
        })],
    );
    let sel_pref = &sel_view["preferredSelection"];
    assert_eq!(sel_pref["modelId"], json!("e2e-model-pro"));

    let ms_evt = ws1.wait_for_event(Duration::from_secs(5), |ev| {
        ev["service"] == json!("model-selection") && ev["name"] == json!("onDidChange")
    });
    assert!(ms_evt["payload"]["providers"].is_array());

    let high_args = vec![json!("high")];
    let high_view = ws1.call_service("model-selection", "setReasoningLevel", high_args);
    assert_eq!(
        high_view["preferredSelection"]["options"]["reasoningLevel"],
        json!("high")
    );

    ws1.close();
    bridge1.shutdown();
    drop(bridge1);

    // Restart a brand-new RpcBridge on the exact same isolated dirs.
    let bridge2 = env.start_bridge("4.3.0-e2e");
    let mut ws2 = WsRpcClient::connect(&bridge2);

    let reloaded_ps = ws2.call_service("provider-settings", "getView", vec![]);
    let persisted_provider = reloaded_ps["providers"]
        .as_array()
        .expect("reloaded providers")
        .iter()
        .find(|p| p["providerId"] == json!(provider_id))
        .expect("persisted provider after restart");
    assert_eq!(
        persisted_provider["effectiveConfig"]["api"]["baseUrl"],
        json!("https://api.example.invalid/v1")
    );
    assert_eq!(
        persisted_provider["effectiveConfig"]["access"]["apiKey"],
        json!(DUMMY_API_KEY)
    );

    let reloaded_ms = ws2.call_service("model-selection", "getView", vec![]);
    let rel_pref = &reloaded_ms["preferredSelection"];
    assert_eq!(rel_pref["providerId"], json!(provider_id));
    assert_eq!(rel_pref["modelId"], json!("e2e-model-pro"));
    assert_eq!(rel_pref["options"]["reasoningLevel"], json!("high"));

    let cred_key = format!("provider:{provider_id}:apiKey");
    let loaded_cred = ws2.call_service("credential", "load", vec![json!(cred_key)]);
    assert_eq!(loaded_cred, json!(DUMMY_API_KEY));

    ws2.close();
    bridge2.shutdown();
    drop(bridge2);

    // Verify raw files on disk never contain plaintext secret and use enc:v2: ciphertext.
    let provider_cfg_path = paths.provider_config_file();
    let settings_path = paths.settings_file();
    let creds_path = paths.credentials_file();
    let provider_cfg_raw = fs::read_to_string(provider_cfg_path).expect("read provider_config");
    let settings_raw = fs::read_to_string(settings_path).expect("read setting.json");
    let creds_raw = fs::read_to_string(creds_path).expect("read credentials.json");
    assert!(!provider_cfg_raw.contains(DUMMY_API_KEY));
    assert!(!settings_raw.contains(DUMMY_API_KEY));
    assert!(!creds_raw.contains(DUMMY_API_KEY));

    let creds_doc: Value = serde_json::from_str(&creds_raw).expect("parse credentials.json");
    let ciphertext = creds_doc[&cred_key].as_str().expect("encrypted cred value");
    assert!(
        ciphertext.starts_with("enc:v2:"),
        "expected enc:v2: ciphertext, got {ciphertext}"
    );
}

// ── (b) MCP Directory Persistence & Workspace Trust ──────────────────────────

#[test]
fn e2e_b_mcp_directory_and_workspace_trust_persist() {
    let env = IsolatedEnv::new("domain-b");
    let ws_str = env.ws_str();

    let bridge1 = env.start_bridge("4.3.0-e2e");
    let mut ws1 = WsRpcClient::connect(&bridge1);

    let save_user = ws1.call_platform(
        "saveMcpToUserDirectory",
        vec![json!({
            "action": "upsert",
            "name": "e2e-user-mcp",
            "enabled": true,
            "config": {
                "type": "stdio",
                "command": "echo",
                "args": ["--mcp-user", "v1"],
            },
        })],
    );
    assert_eq!(save_user["success"], json!(true));

    let save_ws = ws1.call_platform(
        "saveMcpToUserDirectory",
        vec![json!({
            "action": "upsert",
            "name": "e2e-ws-mcp",
            "projectPath": ws_str,
            "enabled": true,
            "config": {
                "type": "stdio",
                "command": "echo",
                "args": ["--mcp-ws", "v1"],
            },
        })],
    );
    assert_eq!(save_ws["success"], json!(true));

    ws1.close();
    bridge1.shutdown();
    drop(bridge1);

    let bridge2 = env.start_bridge("4.3.0-e2e");
    let mut ws2 = WsRpcClient::connect(&bridge2);

    let loaded = ws2.call_platform(
        "loadMcpFromUserDirectory",
        vec![json!({ "workspacePath": ws_str })],
    );
    let servers = loaded["servers"].as_array().expect("mcp servers array");
    let user_srv = servers
        .iter()
        .find(|s| s["name"] == json!("e2e-user-mcp"))
        .expect("user mcp server persisted");
    assert_eq!(user_srv["scope"], json!("user"));
    assert_eq!(user_srv["enabled"], json!(true));
    assert_eq!(user_srv["config"]["command"], json!("echo"));
    assert_eq!(user_srv["config"]["args"], json!(["--mcp-user", "v1"]));
    let user_cfg_path = user_srv["file"]["filePath"]
        .as_str()
        .expect("user mcp filePath");
    assert!(Path::new(user_cfg_path).is_file());

    let ws_srv = servers
        .iter()
        .find(|s| s["name"] == json!("e2e-ws-mcp"))
        .expect("workspace mcp server persisted");
    assert_eq!(ws_srv["scope"], json!("workspace"));
    assert_eq!(ws_srv["config"]["args"], json!(["--mcp-ws", "v1"]));

    let digest = loaded["trust"]["e2e-ws-mcp"]["declarationDigest"]
        .as_str()
        .expect("workspace mcp declarationDigest")
        .to_owned();
    assert!(!digest.is_empty());
    assert_eq!(loaded["trust"]["e2e-ws-mcp"]["trusted"], json!(false));

    let decision = ws2.call_platform(
        "decideWorkspaceMcpTrust",
        vec![json!({
            "workspacePath": ws_str,
            "serverName": "e2e-ws-mcp",
            "declarationDigest": digest,
            "trusted": true,
        })],
    );
    assert_eq!(decision["accepted"], json!(true));

    let after_trust = ws2.call_platform(
        "loadMcpFromUserDirectory",
        vec![json!({ "workspacePath": ws_str })],
    );
    let ws_trusted = &after_trust["trust"]["e2e-ws-mcp"]["trusted"];
    assert_eq!(ws_trusted, &json!(true));

    let ext = ExtensionPaths::resolve(&env.workspace).expect("resolve extension paths");
    let trust_path = ext.trust_store_path();
    let trust_raw = fs::read_to_string(trust_path).expect("read mcp trust store");
    assert!(trust_raw.contains("e2e-ws-mcp"));
    assert!(trust_raw.contains(&digest));

    let disable_res = ws2.call_platform(
        "saveMcpToUserDirectory",
        vec![json!({
            "action": "set-enabled",
            "name": "e2e-user-mcp",
            "enabled": false,
        })],
    );
    assert_eq!(disable_res["success"], json!(true));

    let after_disable = ws2.call_platform(
        "loadMcpFromUserDirectory",
        vec![json!({ "workspacePath": ws_str })],
    );
    let disabled_srv = after_disable["servers"]
        .as_array()
        .expect("servers after disable")
        .iter()
        .find(|s| s["name"] == json!("e2e-user-mcp"))
        .expect("disabled user mcp");
    assert_eq!(disabled_srv["enabled"], json!(false));

    ws2.close();
    bridge2.shutdown();
    drop(bridge2);
}

// ── (c) Attachments, Artifact Materialization, PDF Media & File Range/Index ──

#[test]
fn e2e_c_attachments_artifacts_pdf_media_and_file_index() {
    let env = IsolatedEnv::new("domain-c");
    let ws_str = env.ws_str();
    let bridge = env.start_bridge("4.3.0-e2e");
    let mut ws = WsRpcClient::connect(&bridge);

    let src_bytes = b"Hello NIBI Attachment 12345";
    let src_path = env.workspace.join("sample_attachment.txt");
    fs::write(&src_path, src_bytes).expect("write attachment source");

    ws.subscribe_service(
        "prompt-attachment-transfer",
        "onDynamicProgress",
        Some(json!("op-e2e-stage-1")),
        Some("sub-att-1"),
    );

    let staged = ws.call_service(
        "prompt-attachment-transfer",
        "stage",
        vec![json!({
            "operationId": "op-e2e-stage-1",
            "localPath": src_path.to_string_lossy(),
            "fileName": "sample_attachment.txt",
            "mime": "text/plain",
        })],
    );
    assert_eq!(staged["staged"], json!(true));
    assert_eq!(staged["bytes"], json!(src_bytes.len()));
    let staged_ref = staged["ref"].as_str().expect("staged ref path");
    let staged_disk = fs::read(staged_ref).expect("read staged file");
    assert_eq!(staged_disk, src_bytes);

    let done_evt = ws.wait_for_event(Duration::from_secs(5), |ev| {
        ev["service"] == json!("prompt-attachment-transfer")
            && ev["name"] == json!("onDynamicProgress")
            && ev["payload"]["phase"] == json!("complete")
    });
    let done_op = &done_evt["payload"]["operationId"];
    assert_eq!(done_op, &json!("op-e2e-stage-1"));
    let _ = ws.call_service(
        "prompt-attachment-transfer",
        "adopt",
        vec![json!("op-e2e-stage-1")],
    );

    let temp_text = "Temporary clipboard snippet\nline 2";
    let temp_att = ws.call_platform(
        "createTempTextAttachment",
        vec![json!({
            "text": temp_text,
            "filename": "snippet.txt",
        })],
    );
    let temp_local = temp_att["localPath"].as_str().expect("temp localPath");
    assert_eq!(temp_att["sizeBytes"], json!(temp_text.len()));
    assert_eq!(
        fs::read_to_string(temp_local).expect("read temp attachment"),
        temp_text
    );

    let artifact_bytes = b"\x00\x01NIBI-ARTIFACT\xff";
    let materialized = ws.call_platform(
        "materializeWorkflowArtifactFile",
        vec![json!({
            "runId": "run-e2e-01",
            "artifactId": "report-art",
            "version": 2,
            "fileName": "summary.bin",
            "bytesBase64": BASE64_STANDARD.encode(artifact_bytes),
        })],
    );
    let mat_path = materialized["localPath"].as_str().expect("artifact path");
    let mat_disk = fs::read(mat_path).expect("read artifact");
    assert_eq!(mat_disk, artifact_bytes);

    // PDF MIME and /media endpoint must serve application/pdf with 200 OK.
    let pdf_mime = embedded_assets::mime_for_path("sample.pdf");
    assert_eq!(pdf_mime, "application/pdf");
    let pdf_bytes = b"%PDF-1.4\n1 0 obj\n<<>>\nendobj\n%%EOF\n";
    let pdf_path = env.workspace.join("sample.pdf");
    fs::write(&pdf_path, pdf_bytes).expect("write temp pdf");
    let encoded_pdf = percent_encode_query(&pdf_path.to_string_lossy());
    let token = bridge.token();
    let media_target = format!("/media?path={encoded_pdf}&token={token}");
    let (head, body) = http_get_raw(bridge.port(), &media_target);
    let media_ok = head.starts_with("HTTP/1.1 200 OK");
    assert!(media_ok, "unexpected head: {head}");
    assert!(
        head.to_ascii_lowercase()
            .contains("content-type: application/pdf"),
        "missing pdf content-type: {head}"
    );
    assert_eq!(body, pdf_bytes);

    // file.readFileRange + workspace file index length/range.
    let range_path = env.workspace.join("range_probe.bin");
    fs::write(&range_path, b"0123456789ABCDEF").expect("write range file");
    let range_res = ws.call_service(
        "file",
        "readFileRange",
        vec![json!({
            "path": range_path.to_string_lossy(),
            "offset": 4,
            "length": 6,
        })],
    );
    let b64 = range_res["__nibiBytesBase64"]
        .as_str()
        .expect("__nibiBytesBase64 string");
    let decoded = BASE64_STANDARD.decode(b64).expect("decode range base64");
    assert_eq!(decoded, b"456789");

    let list_len = ws
        .call_service(
            "file",
            "listWorkspaceFilesLength",
            vec![json!({ "rootPath": ws_str })],
        )
        .as_u64()
        .expect("workspace files length");
    assert!(list_len > 0);
    let listed = ws
        .call_service(
            "file",
            "listWorkspaceFilesRange",
            vec![json!({
                "rootPath": ws_str,
                "offset": 0,
                "length": list_len,
            })],
        )
        .as_str()
        .expect("workspace files range string")
        .to_owned();
    let has_probe = listed.contains("range_probe.bin");
    assert!(has_probe, "missing file: {listed}");
    let has_pdf = listed.contains("sample.pdf");
    assert!(has_pdf, "missing pdf: {listed}");

    ws.close();
    bridge.shutdown();
    drop(bridge);
}

// ── (d) Git Identity/Discard, Worktrees, Checkpoints & Real `notify` Watcher ─

#[test]
fn e2e_d_git_identity_discard_worktrees_checkpoints_and_file_watcher() {
    let env = IsolatedEnv::new("domain-d");
    let ws_str = env.ws_str();

    // Initialize a real Git repository in the isolated workspace.
    run_git(&env.workspace, &["init"]);
    run_git(&env.workspace, &["branch", "-M", "main"]);
    run_git(&env.workspace, &["config", "user.name", "E2E Tester"]);
    let email_cfg = ["config", "user.email", "e2e@example.com"];
    run_git(&env.workspace, &email_cfg);
    run_git(&env.workspace, &["config", "commit.gpgsign", "false"]);
    run_git(&env.workspace, &["config", "core.autocrlf", "false"]);

    let hello_path = env.workspace.join("hello.txt");
    fs::write(&hello_path, "original content\n").expect("write hello.txt");
    run_git(&env.workspace, &["add", "hello.txt"]);
    run_git(&env.workspace, &["commit", "-m", "init"]);

    let bridge = env.start_bridge("4.3.0-e2e");
    let mut ws = WsRpcClient::connect(&bridge);

    // 1. Real git identity (strictly NOT NIBI Snapshot).
    let ws_arg = vec![json!({ "workspacePath": ws_str })];
    let identity = ws.call_service("git", "getIdentity", ws_arg);
    assert_eq!(identity["userName"], json!("E2E Tester"));
    assert_eq!(identity["userEmail"], json!("e2e@example.com"));
    assert_ne!(identity["userName"], json!("NIBI Snapshot"));

    // 2. Real untracked file deletion via git.discardPaths.
    let scratch_path = env.workspace.join("scratch.txt");
    fs::write(&scratch_path, "untracked temp\n").expect("write scratch.txt");
    assert!(scratch_path.is_file());
    let _ = ws.call_service(
        "git",
        "discardPaths",
        vec![json!({
            "workspacePath": ws_str,
            "paths": ["scratch.txt"],
        })],
    );
    assert!(!scratch_path.exists(), "scratch.txt still exists");

    // 3. Managed worktrees create -> list -> inspect -> remove.
    let wt_created = ws.call_service(
        "managed-worktrees",
        "create",
        vec![json!({ "sourcePath": ws_str })],
    );
    assert_eq!(wt_created["ok"], json!(true), "wt: {wt_created}");
    let wt_path = wt_created["worktree"]["path"]
        .as_str()
        .expect("worktree path")
        .to_owned();
    assert!(Path::new(&wt_path).is_dir());
    assert!(Path::new(&wt_path).join("hello.txt").is_file());

    let wt_list = ws.call_service(
        "managed-worktrees",
        "listWorktrees",
        vec![json!({ "workspacePath": ws_str })],
    );
    let groups = wt_list["groups"].as_array().expect("worktree groups");
    let wt_found = groups.iter().any(|group| {
        group["worktrees"]
            .as_array()
            .is_some_and(|list| list.iter().any(|item| item["path"] == json!(wt_path)))
    });
    assert!(wt_found, "worktree missing: {wt_list}");

    let wt_inspect = ws.call_service(
        "managed-worktrees",
        "inspect",
        vec![json!({ "worktreeRoot": wt_path })],
    );
    assert_eq!(wt_inspect["available"], json!(true));
    assert_eq!(wt_inspect["managed"], json!(true));

    let wt_removed = ws.call_service(
        "managed-worktrees",
        "removeWorktree",
        vec![json!({ "path": wt_path, "force": true })],
    );
    assert_eq!(wt_removed["ok"], json!(true));
    assert!(!Path::new(&wt_path).exists());

    // 4. Git checkpoint create -> mutate -> rollback/restore.
    let cp = ws.call_service(
        "git-checkpoint",
        "createCheckpoint",
        vec![json!({ "workspacePath": ws_str })],
    );
    let cp_id = cp["checkpointId"]
        .as_str()
        .expect("checkpointId")
        .to_owned();
    assert!(!cp_id.is_empty());

    fs::write(&hello_path, "mutated content!\n").expect("mutate hello.txt");
    assert_eq!(
        fs::read_to_string(&hello_path).expect("read mutated"),
        "mutated content!\n"
    );

    let restored = ws.call_service(
        "git-checkpoint",
        "restore",
        vec![json!({
            "workspacePath": ws_str,
            "checkpointId": cp_id,
            "force": true,
        })],
    );
    assert_eq!(restored["success"], json!(true), "cp: {restored}");
    assert_eq!(
        fs::read_to_string(&hello_path).expect("read restored hello.txt"),
        "original content\n"
    );

    let _ = ws.call_service(
        "git-checkpoint",
        "deleteCheckpoint",
        vec![json!({
            "workspacePath": ws_str,
            "checkpointId": cp_id,
        })],
    );

    // 5. Real `notify::RecommendedWatcher` file-watcher event push.
    let watched = ws.call_service(
        "file-watcher",
        "watch",
        vec![json!({ "path": ws_str })],
    );
    let watch_id = watched["id"].as_str().expect("watch id").to_owned();
    ws.subscribe_service(
        "file-watcher",
        "onDynamicChange",
        Some(json!(watch_id)),
        Some("sub-fw-1"),
    );

    thread::sleep(Duration::from_millis(120));
    let probe_path = env.workspace.join("watched_probe.txt");
    fs::write(&probe_path, "notify watcher probe\n").expect("write watched_probe.txt");

    let fw_evt = ws.wait_for_event(Duration::from_secs(8), |ev| {
        ev["service"] == json!("file-watcher")
            && ev["name"] == json!("onDynamicChange")
            && ev["payload"]["changedPath"]
                .as_str()
                .is_some_and(|p| p.ends_with("watched_probe.txt"))
    });
    assert!(fw_evt["payload"]["dirPath"].is_string());

    let unwatch_arg = vec![json!({ "id": watch_id })];
    let _ = ws.call_service("file-watcher", "unwatch", unwatch_arg);
    let watchers_after = ws.call_service("file-watcher", "list", vec![]);
    assert_eq!(watchers_after, json!([]));

    ws.close();
    bridge.shutdown();
    drop(bridge);
}

// ── (e) SSH Config Aliases & Remote Workspace Persistence ────────────────────

#[test]
fn e2e_e_ssh_aliases_and_remote_workspace_persistence() {
    let mut env = IsolatedEnv::new("domain-e");
    let ssh_cfg_path = env.temp.path().join("ssh_config");
    fs::write(
        &ssh_cfg_path,
        "Host dev-box\n  HostName 192.168.10.20\n  User deploy\n  Port 2222\n",
    )
    .expect("write temp ssh config");
    env.set_env(
        "NIBI_SSH_CONFIG_PATH",
        Some(ssh_cfg_path.as_os_str().to_owned()),
    );
    let paths = ShellPaths::resolve().expect("resolve isolated ShellPaths");

    let bridge1 = env.start_bridge("4.3.0-e2e");
    let mut ws1 = WsRpcClient::connect(&bridge1);

    let aliases = ws1.call_platform("listSSHConfigAliases", vec![]);
    let alias_list = aliases.as_array().expect("ssh aliases array");
    let dev_box = alias_list
        .iter()
        .find(|entry| entry["alias"] == json!("dev-box"))
        .expect("dev-box ssh alias");
    assert_eq!(dev_box["host"], json!("192.168.10.20"));
    assert_eq!(dev_box["username"], json!("deploy"));
    assert_eq!(dev_box["port"], json!(2222));

    let saved_host = ws1.call_service(
        "remote-projects",
        "saveHost",
        vec![json!({
            "id": "host-e2e-devbox",
            "target": {
                "kind": "ssh",
                "host": "192.168.10.20",
                "port": 2222,
                "username": "deploy",
            },
        })],
    );
    assert_eq!(saved_host["id"], json!("host-e2e-devbox"));

    let snap1 = ws1.call_service(
        "source-server-management",
        "saveProfile",
        vec![json!({
            "profileId": "prof-e2e-devbox",
            "displayName": "E2E Dev Box",
            "target": {
                "kind": "ssh",
                "host": "192.168.10.20",
                "port": 2222,
                "username": "deploy",
            },
        })],
    );
    assert!(snap1["generation"].as_u64().unwrap_or(0) > 0);

    let resolved_ws = ws1.call_service(
        "source-server-workspace",
        "resolveWorkspace",
        vec![json!({ "workspacePath": "/srv/e2e-app/" })],
    );
    let canon_key = &resolved_ws["canonicalWorkspaceKey"];
    assert_eq!(canon_key, &json!("/srv/e2e-app"));

    ws1.close();
    bridge1.shutdown();
    drop(bridge1);

    let bridge2 = env.start_bridge("4.3.0-e2e");
    let mut ws2 = WsRpcClient::connect(&bridge2);

    let snap2 = ws2.call_service("source-server-management", "getSnapshot", vec![]);
    assert!(snap2["generation"].as_u64().unwrap_or(0) > 0);
    let has_profile = snap2["profiles"]
        .as_array()
        .expect("profiles array")
        .iter()
        .any(|p| p["profileId"] == json!("prof-e2e-devbox"));
    assert!(has_profile, "profile missing after restart: {snap2}");

    let dir2 = ws2.call_service("remote-projects", "readDirectory", vec![]);
    let has_host = dir2["hosts"]
        .as_array()
        .expect("hosts array")
        .iter()
        .any(|h| h["id"] == json!("host-e2e-devbox"));
    assert!(has_host, "host missing after restart: {dir2}");

    ws2.close();
    bridge2.shutdown();
    drop(bridge2);

    let state_file = paths.config_dir().join("remote-workspaces-state.json");
    let profiles_file = paths.config_dir().join("remote-workspaces.json");
    assert!(state_file.is_file());
    assert!(profiles_file.is_file());
    let state_raw = fs::read_to_string(&state_file).expect("read state json");
    let state_doc: Value = serde_json::from_str(&state_raw).expect("parse state json");
    assert!(state_doc["generation"].as_u64().unwrap_or(0) > 0);
    let profiles_raw = fs::read_to_string(&profiles_file).expect("read profiles json");
    assert!(profiles_raw.contains("prof-e2e-devbox"));
}

// ── (f) Bots Live Webhook Delivery & Automations SQLite Persistence ──────────

fn read_http_request_with_body(stream: &mut TcpStream) -> (String, String) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let n = stream.read(&mut chunk).expect("read webhook head");
        if n == 0 {
            break buf.len();
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let content_len = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let body_start = (header_end + 4).min(buf.len());
    while buf.len().saturating_sub(body_start) < content_len {
        let n = stream.read(&mut chunk).expect("read webhook body");
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8_lossy(&buf[body_start..]).into_owned();
    (head, body)
}

#[test]
fn e2e_f_bots_live_webhook_and_automations_sqlite_persistence() {
    let env = IsolatedEnv::new("domain-f");
    let ws_str = env.ws_str();
    let paths = ShellPaths::resolve().expect("resolve isolated ShellPaths");

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind webhook listener");
    let hook_port = listener.local_addr().expect("hook local addr").port();
    let (tx, rx) = mpsc::channel::<(String, String)>();
    let hook_thread = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let captured = read_http_request_with_body(&mut stream);
            let resp = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            let _ = tx.send(captured);
        }
    });

    let bridge1 = env.start_bridge("4.3.0-e2e");
    let mut ws1 = WsRpcClient::connect(&bridge1);

    let webhook_url = format!("http://127.0.0.1:{hook_port}/hook");
    let saved_bot = ws1.call_service(
        "bots",
        "saveBot",
        vec![json!({
            "bot": {
                "id": "bot-e2e-webhook",
                "name": "E2E Webhook Bot",
                "provider": "webhook",
                "enabled": true,
                "webhookUrl": webhook_url,
            },
            "webhookSecretValue": "e2e-signing-secret-value",
        })],
    );
    assert_eq!(saved_bot["id"], json!("bot-e2e-webhook"));
    assert!(saved_bot["webhookSecretRef"].is_string());

    let bots_path = paths.config_dir().join("bots.json");
    let bots_disk = fs::read_to_string(bots_path).expect("read bots.json");
    assert!(!bots_disk.contains("e2e-signing-secret-value"));

    let listed_bots = ws1.call_service("bots", "listBots", vec![]);
    let bot_found = listed_bots
        .as_array()
        .expect("bots array")
        .iter()
        .any(|b| b["id"] == json!("bot-e2e-webhook") && b["webhookUrl"] == json!(webhook_url));
    assert!(bot_found);

    let test_res = ws1.call_service("bots", "testBot", vec![json!("bot-e2e-webhook")]);
    assert_eq!(test_res["ok"], json!(true), "testBot failed: {test_res}");

    let (req_head, req_body) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("webhook server should receive POST");
    assert!(
        req_head.starts_with("POST /hook "),
        "unexpected webhook request: {req_head}"
    );
    assert!(!req_body.trim().is_empty(), "empty webhook POST body");
    hook_thread.join().expect("join webhook thread");

    // Automations CRUD backed by SQLite on `nibi-agent` channel.
    let created_auto = ws1.call_service(
        "nibi-agent",
        "createAutomation",
        vec![json!({
            "workspacePath": ws_str,
            "title": "E2E Nightly Audit",
            "cronExpr": "0 9 * * *",
            "prompt": "Summarize workspace changes",
            "recurring": true,
        })],
    );
    let auto_id = created_auto["automationId"]
        .as_str()
        .expect("automationId")
        .to_owned();
    assert!(!auto_id.is_empty());

    let ws_autos = ws1.call_service(
        "nibi-agent",
        "listAutomations",
        vec![json!({ "workspacePath": ws_str })],
    );
    assert!(
        ws_autos
            .as_array()
            .expect("listAutomations array")
            .iter()
            .any(|a| a["automationId"] == json!(auto_id))
    );

    let all_autos = ws1.call_service("nibi-agent", "listAllAutomations", vec![]);
    assert!(
        all_autos
            .as_array()
            .expect("listAllAutomations array")
            .iter()
            .any(|a| a["automationId"] == json!(auto_id))
    );

    ws1.close();
    bridge1.shutdown();
    drop(bridge1);

    let auto_db = paths.config_dir().join("automations.sqlite");
    assert!(auto_db.is_file());

    // Restart RpcBridge and verify SQLite + bots.json persistence.
    let bridge2 = env.start_bridge("4.3.0-e2e");
    let mut ws2 = WsRpcClient::connect(&bridge2);

    let reloaded_autos = ws2.call_service("nibi-agent", "listAllAutomations", vec![]);
    let persisted_auto = reloaded_autos
        .as_array()
        .expect("reloaded automations")
        .iter()
        .find(|a| a["automationId"] == json!(auto_id))
        .expect("automation persisted in SQLite across restart");
    assert_eq!(persisted_auto["title"], json!("E2E Nightly Audit"));

    let reloaded_bots = ws2.call_service("bots", "listBots", vec![]);
    assert!(
        reloaded_bots
            .as_array()
            .expect("reloaded bots")
            .iter()
            .any(|b| b["id"] == json!("bot-e2e-webhook"))
    );

    ws2.close();
    bridge2.shutdown();
    drop(bridge2);
}

// ── (g) CUA OS Support, Native Rust Broker Health & Helper Restart ───────────

#[test]
fn e2e_g_cua_os_support_native_broker_and_restart_helper() {
    let env = IsolatedEnv::new("domain-g");
    let bridge = env.start_bridge("4.3.0-e2e");
    let mut ws = WsRpcClient::connect(&bridge);

    let cmd_support = ws.call_platform("executeDesktopCommand", vec![json!("getCuaOsSupport")]);
    assert_eq!(cmd_support["kind"], json!("supported"));
    assert_ne!(cmd_support["kind"], json!("not-applicable"));
    assert_eq!(cmd_support["broker"], json!("nibi-native-rust-broker"));

    ws.subscribe_service("cua-permission", "onDidChange", None, Some("sub-cua-1"));

    let status1 = ws.call_service("cua-permission", "getStatus", vec![]);
    assert_eq!(status1["available"], json!(true), "cua1: {status1}");
    let addr1 = status1["brokerAddr"]
        .as_str()
        .expect("brokerAddr")
        .to_owned();
    assert!(addr1.starts_with("127.0.0.1:"), "addr: {addr1}");

    let restart_res = ws.call_service("cua-permission", "restartHelper", vec![]);
    let restarted = restart_res["ok"] == json!(true);
    assert!(restarted, "restartHelper: {restart_res}");

    let cua_evt = ws.wait_for_event(Duration::from_secs(5), |ev| {
        ev["service"] == json!("cua-permission") && ev["name"] == json!("onDidChange")
    });
    assert_eq!(cua_evt["payload"]["available"], json!(true));

    let status2 = ws.call_service("cua-permission", "getStatus", vec![]);
    assert_eq!(status2["available"], json!(true), "cua2: {status2}");
    let addr2 = status2["brokerAddr"].as_str().expect("brokerAddr 2");
    assert!(addr2.starts_with("127.0.0.1:"));

    ws.close();
    bridge.shutdown();
    drop(bridge);
}

// ── (h) Conversation Share Local HTML & Markdown Export ──────────────────────

#[test]
fn e2e_h_conversation_share_local_html_and_markdown_export() {
    let env = IsolatedEnv::new("domain-h");
    let bridge = env.start_bridge("4.3.0-e2e");
    let mut ws = WsRpcClient::connect(&bridge);

    let caps = ws.call_service("conversation-share", "getCapabilities", vec![]);
    assert_eq!(caps["localHtmlExport"], json!(true));
    assert_eq!(caps["localMarkdownExport"], json!(true));

    let html_out = env.temp.path().join("exported-conversation.html");
    let md_out = env.temp.path().join("exported-conversation.md");
    let q_text = "Please verify the RPC bridge wiring.";
    let a_text = "All pure-Rust RPC handlers are verified end to end.";
    let messages = json!([
        { "role": "user", "text": q_text },
        { "role": "assistant", "text": a_text },
    ]);

    let html_res = ws.call_service(
        "conversation-share",
        "exportLocalHtml",
        vec![json!({
            "title": "E2E Architecture Review",
            "outputPath": html_out.to_string_lossy(),
            "messages": messages,
        })],
    );
    assert_eq!(html_res["success"], json!(true), "html: {html_res}");
    assert_eq!(html_res["format"], json!("html"));
    let html_disk = fs::read_to_string(&html_out).expect("read exported html");
    assert!(!html_disk.is_empty());
    assert!(html_disk.contains("E2E Architecture Review"));
    assert!(html_disk.contains(q_text));
    assert!(html_disk.contains(a_text));

    let md_res = ws.call_service(
        "conversation-share",
        "exportLocalMarkdown",
        vec![json!({
            "title": "E2E Architecture Review",
            "outputPath": md_out.to_string_lossy(),
            "messages": messages,
        })],
    );
    assert_eq!(md_res["success"], json!(true), "md: {md_res}");
    assert_eq!(md_res["format"], json!("md"));
    let md_disk = fs::read_to_string(&md_out).expect("read exported md");
    assert!(!md_disk.is_empty());
    assert!(md_disk.contains("E2E Architecture Review"));
    assert!(md_disk.contains(q_text));
    assert!(md_disk.contains(a_text));

    ws.close();
    bridge.shutdown();
    drop(bridge);
}

// ── (i) Auto-Updater Mock GitHub Releases Feed, Download & SHA-256 Verify ────

#[test]
fn e2e_i_updater_check_download_sha256_and_dry_run_install() {
    let mut env = IsolatedEnv::new("domain-i");
    let paths = ShellPaths::resolve().expect("resolve isolated ShellPaths");

    let installer_bytes = b"NIBI-MOCK-INSTALLER-PAYLOAD-V99.0.0-HERMETIC-E2E".to_vec();
    let expected_sha256 = sha256_hex(&installer_bytes);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock update server");
    let server_port = listener.local_addr().expect("mock server addr").port();
    listener
        .set_nonblocking(true)
        .expect("set mock listener nonblocking");
    let stop_server = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop_server);
    let payload_for_srv = installer_bytes.clone();
    let sha_for_srv = expected_sha256.clone();

    let server_thread = thread::spawn(move || {
        while !stop_flag.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let (head, _) = read_http_request_with_body(&mut stream);
                    let target = head
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let path = target.split('?').next().unwrap_or(target);
                    if path == "/releases/latest" {
                        let base = format!("http://127.0.0.1:{server_port}/assets");
                        let win_url = format!("{base}/nibi-desktop-99.0.0-setup.exe");
                        let lin_url = format!("{base}/nibi-desktop-99.0.0.AppImage");
                        let release_json = json!({
                            "tag_name": "v99.0.0",
                            "name": "NIBI v99.0.0",
                            "body": "# Release v99.0.0\n- Full E2E verified",
                            "published_at": "2026-12-31T00:00:00Z",
                            "assets": [
                                {
                                    "name": "nibi-desktop-99.0.0-setup.exe",
                                    "browser_download_url": win_url,
                                    "size": payload_for_srv.len(),
                                    "digest": format!("sha256:{sha_for_srv}"),
                                },
                                {
                                    "name": "nibi-desktop-99.0.0.AppImage",
                                    "browser_download_url": lin_url,
                                    "size": payload_for_srv.len(),
                                    "digest": format!("sha256:{sha_for_srv}"),
                                },
                            ],
                        })
                        .to_string();
                        let rel_len = release_json.len();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\n\
                             Content-Type: application/json\r\n\
                             Content-Length: {rel_len}\r\n\
                             Connection: close\r\n\r\n\
                             {release_json}"
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    } else if path.starts_with("/assets/") {
                        let body_len = payload_for_srv.len();
                        let header = format!(
                            "HTTP/1.1 200 OK\r\n\
                             Content-Type: application/octet-stream\r\n\
                             Content-Length: {body_len}\r\n\
                             Connection: close\r\n\r\n"
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(&payload_for_srv);
                        let _ = stream.flush();
                    } else {
                        let resp = concat!(
                            "HTTP/1.1 404 Not Found\r\n",
                            "Content-Length: 9\r\n",
                            "Connection: close\r\n\r\n",
                            "Not Found"
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    }
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(15));
                }
                Err(_) => break,
            }
        }
    });

    let feed_url = format!("http://127.0.0.1:{server_port}/releases/latest");
    env.set_env("NIBI_UPDATE_FEED_URL", Some(OsString::from(&feed_url)));

    let bridge = env.start_bridge("1.0.0");
    let mut ws = WsRpcClient::connect(&bridge);

    let check_res = ws.call_platform("executeDesktopCommand", vec![json!("checkForUpdates")]);
    assert_eq!(check_res["kind"], json!("available"), "{check_res}");
    assert_eq!(check_res["version"], json!("99.0.0"));

    let state_evt = ws.wait_for_event(Duration::from_secs(5), |ev| {
        ev["domain"] == json!("platform")
            && ev["name"] == json!("updateStateChanged")
            && ev["payload"]["kind"] == json!("update-available")
    });
    assert_eq!(state_evt["payload"]["version"], json!("99.0.0"));

    let check_evt = ws.wait_for_event(Duration::from_secs(5), |ev| {
        ev["domain"] == json!("platform") && ev["name"] == json!("updateCheckResult")
    });
    assert_eq!(check_evt["payload"]["kind"], json!("available"));
    assert_eq!(check_evt["payload"]["version"], json!("99.0.0"));

    let state = ws.call_platform("getUpdateState", vec![]);
    assert_eq!(state["kind"], json!("update-available"));
    assert_eq!(state["version"], json!("99.0.0"));

    let _ = ws.call_platform("downloadUpdate", vec![]);
    let ready_evt = ws.wait_for_event(Duration::from_secs(10), |ev| {
        ev["domain"] == json!("platform") && ev["name"] == json!("updateReady")
    });
    assert_eq!(ready_evt["payload"], json!("99.0.0"));

    let expected_name = if cfg!(windows) {
        "nibi-desktop-99.0.0-setup.exe"
    } else {
        "nibi-desktop-99.0.0.AppImage"
    };
    let downloaded_path = updates_pending_dir(paths.config_dir(), "99.0.0").join(expected_name);
    assert!(
        downloaded_path.is_file(),
        "missing downloaded update file: {}",
        downloaded_path.display()
    );
    let disk_bytes = fs::read(&downloaded_path).expect("read downloaded update package");
    assert_eq!(sha256_hex(&disk_bytes), expected_sha256);

    let dry_install = ws.call_platform("quitAndInstallUpdate", vec![]);
    assert_eq!(dry_install["dryRun"], json!(true));
    assert_eq!(dry_install["version"], json!("99.0.0"));
    assert!(
        paths
            .config_dir()
            .join("updates")
            .join("last-install-handoff.json")
            .is_file()
    );

    ws.close();
    bridge.shutdown();
    drop(bridge);

    stop_server.store(true, Ordering::Release);
    server_thread.join().expect("join mock update server");
}

// ── (j) Plugin UI Sandbox, Protocols, Extensions, Navigation, Monitor & V4 ──

#[test]
fn e2e_j_plugin_sandbox_protocols_extensions_navigation_monitor_and_kernel_v4() {
    let env = IsolatedEnv::new("domain-j");
    let ws_str = env.ws_str();
    let paths = ShellPaths::resolve().expect("resolve isolated ShellPaths");

    // Seed a local plugin declaring a ui:// surface + panel HTML on disk.
    let plugin_dir = env.home.join("local-plugins").join("e2e-ui-plugin");
    fs::create_dir_all(&plugin_dir).expect("create local plugin dir");
    fs::write(
        plugin_dir.join("plugin.json"),
        serde_json::to_string_pretty(&json!({
            "name": "e2e-ui-plugin",
            "version": "1.0.0",
            "description": "E2E UI Plugin",
            "mcpServers": {
                "panel": { "command": "echo", "args": ["noop"] },
            },
            "ui": {
                "surfaces": [
                    {
                        "id": "demo-panel",
                        "title": "Demo Panel",
                        "server": "panel",
                        "resourceUri": "ui://e2e-ui-plugin/panel.html",
                        "availability": "session",
                    },
                ],
            },
        }))
        .expect("serialize plugin.json"),
    )
    .expect("write plugin.json");
    fs::write(
        plugin_dir.join("panel.html"),
        "<!doctype html><html><body><h1>NIBI E2E Plugin UI</h1></body></html>",
    )
    .expect("write panel.html");

    let cli_cfg_path = env.storage.join("cli").join("config.json");
    let cli_parent = cli_cfg_path.parent().expect("cli config parent");
    fs::create_dir_all(cli_parent).expect("mkdir cli");
    fs::write(
        &cli_cfg_path,
        serde_json::to_string_pretty(&json!({
            "plugins": {
                "dirs": [plugin_dir.to_string_lossy()],
            },
        }))
        .expect("serialize cli config"),
    )
    .expect("write cli config");

    let bridge = env.start_bridge("4.3.0-e2e");
    let mut ws = WsRpcClient::connect(&bridge);

    // 1. plugin-ui-bridge + nibi-plugin-sandbox protocol + plugins enable/disable CRUD.
    let surfaces = ws.call_service(
        "plugin-ui-bridge",
        "listSurfaces",
        vec![json!({ "workspacePath": ws_str })],
    );
    let surface = surfaces
        .as_array()
        .expect("surfaces array")
        .iter()
        .find(|s| s["pluginId"] == json!("e2e-ui-plugin@inline"))
        .expect("seeded plugin surface");
    assert_eq!(surface["id"], json!("demo-panel"));
    let surf_uri = &surface["resourceUri"];
    assert_eq!(surf_uri, &json!("ui://e2e-ui-plugin/panel.html"));

    let sandbox = ws.call_service(
        "plugin-ui-bridge",
        "prepareSandbox",
        vec![json!({
            "workspacePath": ws_str,
            "sessionId": "sess-ui-1",
            "pluginId": "e2e-ui-plugin@inline",
            "serverName": "plugin:e2e-ui-plugin:panel",
            "scopeId": "scope-ui-1",
            "resourceUri": "ui://e2e-ui-plugin/panel.html",
        })],
    );
    let shell_url = sandbox["shellUrl"].as_str().expect("sandbox shellUrl");
    let sbx_req = Request::builder()
        .uri(shell_url)
        .body(Vec::new())
        .expect("build sandbox req");
    let sbx_resp = embedded_assets::handle_plugin_sandbox_protocol_request(&sbx_req);
    assert_eq!(sbx_resp.status(), StatusCode::OK);
    let sbx_has_csp = sbx_resp.headers().contains_key(CONTENT_SECURITY_POLICY);
    assert!(sbx_has_csp);
    let sbx_bytes = sbx_resp.body().to_vec();
    let sbx_html = String::from_utf8(sbx_bytes).expect("utf8 sandbox html");
    assert!(sbx_html.contains("NIBI E2E Plugin UI"));

    // Custom nibi-html preview protocol with bridge.preview_key().
    let preview_dir = env.workspace.join("preview");
    fs::create_dir_all(&preview_dir).expect("create preview dir");
    let preview_file = preview_dir.join("index.html");
    let preview_html = "<html><body>Signed HTML Preview</body></html>";
    fs::write(&preview_file, preview_html).expect("write preview html");
    let preview_file_url = Url::from_file_path(&preview_file)
        .expect("file url")
        .to_string();
    let resolved_preview = ws.call_platform(
        "resolveBrowserLocalPreviewUrl",
        vec![json!(preview_file_url)],
    );
    assert_eq!(resolved_preview["success"], json!(true));
    let signed_url = resolved_preview["url"].as_str().expect("signed url");
    let html_req = Request::builder()
        .uri(signed_url)
        .body(Vec::new())
        .expect("build html preview req");
    let html_resp =
        embedded_assets::handle_html_preview_protocol_request(bridge.preview_key(), &html_req);
    assert_eq!(html_resp.status(), StatusCode::OK);
    let preview_bytes = html_resp.body().to_vec();
    let html_body = String::from_utf8(preview_bytes).expect("utf8 preview body");
    assert!(html_body.contains("Signed HTML Preview"));

    // Plugins list & setPluginEnabled round-trip.
    let plugins_before = ws.call_service("plugin-management", "listPlugins", vec![]);
    let seeded = plugins_before["plugins"]
        .as_array()
        .expect("plugins list")
        .iter()
        .find(|p| p["id"] == json!("e2e-ui-plugin@inline"))
        .expect("seeded plugin in listPlugins");
    assert_eq!(seeded["enabled"], json!(true));

    let disabled = ws.call_service(
        "plugin-management",
        "setPluginEnabled",
        vec![json!({
            "pluginId": "e2e-ui-plugin@inline",
            "enabled": false,
        })],
    );
    assert_eq!(disabled["enabled"], json!(false));

    let plugins_after = ws.call_service("plugin-management", "listPlugins", vec![]);
    let disabled_rec = plugins_after["plugins"]
        .as_array()
        .expect("plugins list after")
        .iter()
        .find(|p| p["id"] == json!("e2e-ui-plugin@inline"))
        .expect("disabled plugin rec");
    assert_eq!(disabled_rec["enabled"], json!(false));

    // 2. Extensions CRUD on disk: skills, commands, memory, output-style.
    let created_skill = ws.call_service(
        "skills",
        "createSkill",
        vec![json!({
            "scope": "user",
            "config": {
                "name": "e2e-skill",
                "description": "E2E skill description",
                "body": "# Skill Body\nVerify on disk.",
            },
        })],
    );
    let skill_path = created_skill["skill"]["path"]
        .as_str()
        .expect("skill path")
        .to_owned();
    assert!(Path::new(&skill_path).is_file());
    let skills_list = ws.call_service("skills", "list", vec![]);
    assert!(
        skills_list["skills"]
            .as_array()
            .expect("skills array")
            .iter()
            .any(|s| s["name"] == json!("e2e-skill"))
    );
    let del_skill = vec![json!({ "path": skill_path })];
    let _ = ws.call_service("skills", "deleteSkill", del_skill);
    assert!(!Path::new(&skill_path).exists());

    let created_cmd = ws.call_service(
        "commands",
        "createCommandFile",
        vec![json!({
            "scope": "user",
            "config": {
                "name": "e2e-cmd",
                "description": "E2E command",
                "prompt": "Run diagnostics",
            },
        })],
    );
    let cmd_path = created_cmd["command"]["filePath"]
        .as_str()
        .expect("command filePath")
        .to_owned();
    assert!(Path::new(&cmd_path).is_file());
    let cmds_list = ws.call_service("commands", "list", vec![]);
    assert!(
        cmds_list["commands"]
            .as_array()
            .expect("commands array")
            .iter()
            .any(|c| c["name"] == json!("/e2e-cmd"))
    );
    let _ = ws.call_service(
        "commands",
        "deleteCommandFile",
        vec![json!({ "filePath": cmd_path })],
    );
    assert!(!Path::new(&cmd_path).exists());

    let _ = ws.call_service(
        "memory",
        "saveMemory",
        vec![json!({
            "config": {
                "content": "# User Memory\nPrefers deterministic tests.",
                "enabled": true,
            },
        })],
    );
    let loaded_mem = ws.call_service("memory", "loadMemory", vec![]);
    assert_eq!(
        loaded_mem["memory"]["content"],
        json!("# User Memory\nPrefers deterministic tests.")
    );
    let mem_file = env.home.join(".claude").join("memory").join("MEMORY.md");
    assert!(mem_file.is_file());
    let _ = ws.call_service("memory", "clearMemory", vec![]);
    assert!(!mem_file.exists());

    let _ = ws.call_service(
        "output-style",
        "addStyle",
        vec![json!({
            "config": {
                "name": "E2E Concise",
                "description": "Short responses",
                "content": "Respond concisely.",
            },
        })],
    );
    let styles_res = ws.call_service("output-style", "listStyles", vec![]);
    let style_rec = styles_res["styles"]
        .as_array()
        .expect("styles array")
        .iter()
        .find(|s| s["name"] == json!("E2E Concise"))
        .expect("added output style");
    let style_id = style_rec["id"].as_str().expect("style id").to_owned();
    let style_path = style_rec["filePath"]
        .as_str()
        .expect("style filePath")
        .to_owned();
    assert!(Path::new(&style_path).is_file());
    let _ = ws.call_service(
        "output-style",
        "setActiveStyle",
        vec![json!({ "styleId": style_id })],
    );
    let active_style = ws.call_service("output-style", "getActiveStyle", vec![]);
    assert_eq!(active_style["styleId"], json!(style_id));
    let del_style = vec![json!({ "id": style_id })];
    let _ = ws.call_service("output-style", "deleteStyle", del_style);
    assert!(!Path::new(&style_path).exists());

    // 3. app-control-navigation openSession -> event -> settleOpenSession.
    ws.subscribe_service(
        "app-control-navigation",
        "onDidOpenSession",
        None,
        Some("sub-nav-1"),
    );
    let nav_open = ws.call_service(
        "app-control-navigation",
        "openSession",
        vec![json!({
            "sessionId": "sess-nav-1",
            "workspacePath": ws_str,
            "requestId": "req-nav-1",
        })],
    );
    assert_eq!(nav_open["status"], json!("opened"));
    let nav_evt = ws.wait_for_event(Duration::from_secs(5), |ev| {
        ev["service"] == json!("app-control-navigation") && ev["name"] == json!("onDidOpenSession")
    });
    assert_eq!(nav_evt["payload"]["requestId"], json!("req-nav-1"));
    let _ = ws.call_service(
        "app-control-navigation",
        "settleOpenSession",
        vec![json!({
            "requestId": "req-nav-1",
            "uiTarget": "desktop-main",
        })],
    );
    let nav_state = ws.call_service("app-control-navigation", "getHistory", vec![]);
    assert!(
        nav_state["history"]
            .as_array()
            .expect("nav history")
            .iter()
            .any(|h| h["requestId"] == json!("req-nav-1") && h["status"] == json!("opened"))
    );

    // 4. onboarding-record persistence.
    let should_before = ws.call_service(
        "onboarding-record",
        "shouldOnboard",
        vec![json!("dev-e2e-mid")],
    );
    assert_eq!(should_before, json!(true));
    let _ = ws.call_service(
        "onboarding-record",
        "recordCompletion",
        vec![
            json!("dev-e2e-mid"),
            json!({
                "occupation": "engineer",
                "interfaceMode": "standard",
                "memoryEnabled": true,
                "proactiveSuggestionsEnabled": false,
            }),
        ],
    );
    let should_after = ws.call_service(
        "onboarding-record",
        "shouldOnboard",
        vec![json!("dev-e2e-mid")],
    );
    assert_eq!(should_after, json!(false));

    // 5. resource-monitor real OS sampling.
    let usage = ws.call_platform("getResourceUsageSnapshot", vec![]);
    let procs = usage["processes"].as_array().expect("processes array");
    assert!(!procs.is_empty(), "resource processes must be non-empty");
    assert!(
        usage["app"]["memoryBytes"].as_u64().unwrap_or(0) > 0,
        "expected app.memoryBytes > 0, got {usage}"
    );

    // 6. settings-sync writeUserAgentsFile + readUserAgentsFile.
    let agents_content = "# NIBI User Agents\nAlways verify disk state.\n";
    let written_agents = ws.call_service(
        "settings-sync",
        "writeUserAgentsFile",
        vec![json!({ "content": agents_content })],
    );
    let agents_path = written_agents["path"].as_str().expect("agents path");
    assert!(Path::new(agents_path).is_file());
    let agents_file = paths.nibi_data_root().join("AGENTS.md");
    assert!(agents_file.is_file());
    let read_agents = ws.call_service("settings-sync", "readUserAgentsFile", vec![]);
    assert_eq!(read_agents["exists"], json!(true));
    assert_eq!(read_agents["content"], json!(agents_content));

    // 7. workflows saveWorkflow -> listSavedWorkflows from disk.
    let saved_wf = ws.call_service(
        "workflows",
        "saveWorkflow",
        vec![json!({
            "workspacePath": ws_str,
            "scope": "project",
            "name": "e2e-wf",
            "meta": { "description": "E2E workflow verification" },
            "script": "print('e2e')\n",
            "overwrite": true,
        })],
    );
    assert_eq!(saved_wf["ok"], json!(true));
    assert!(
        env.workspace
            .join(".nibi")
            .join("workflows")
            .join("e2e-wf")
            .join("workflow.json")
            .is_file()
    );
    let wf_list = ws.call_service(
        "workflows",
        "listSavedWorkflows",
        vec![json!({
            "workspacePath": ws_str,
            "scope": "project",
        })],
    );
    assert!(
        wf_list["workflows"]
            .as_array()
            .expect("workflows list")
            .iter()
            .any(|w| w["name"] == json!("e2e-wf"))
    );

    // 8. project.saveProject + measureProjectData.
    let proj_mem_dir = env.workspace.join(".nibi").join("memory");
    fs::create_dir_all(&proj_mem_dir).expect("create project memory dir");
    let note_path = proj_mem_dir.join("note.md");
    fs::write(note_path, "project memory bytes\n").expect("write note.md");
    let saved_proj = ws.call_service(
        "project",
        "saveProject",
        vec![json!({
            "name": "E2E Project",
            "roots": [ws_str],
            "primaryRoot": ws_str,
            "pinned": true,
        })],
    );
    let proj_id = saved_proj["projectId"]
        .as_str()
        .expect("projectId")
        .to_owned();
    assert_eq!(saved_proj["name"], json!("E2E Project"));
    let measured = ws.call_service("project", "measureProjectData", vec![json!(proj_id)]);
    let dirs = measured["directories"]
        .as_array()
        .expect("measured directories");
    assert!(!dirs.is_empty());
    assert!(dirs[0]["memoryBytes"].as_u64().unwrap_or(0) > 0);

    // 9. task-groups.save + admit.
    let saved_group = ws.call_service(
        "task-groups",
        "save",
        vec![json!({
            "title": "E2E Group",
            "color": "#4f46e5",
        })],
    );
    let group_id = saved_group["id"].as_str().expect("group id").to_owned();
    let _ = ws.call_service(
        "task-groups",
        "admit",
        vec![json!({
            "workspacePath": ws_str,
            "tasks": [
                {
                    "taskId": "task-grp-1",
                    "workspacePath": ws_str,
                    "archived": false,
                    "deleted": false,
                },
            ],
            "placement": {
                "task": {
                    "taskId": "task-grp-1",
                    "workspacePath": ws_str,
                },
                "groupId": group_id,
                "creationId": "e2e-create-1",
            },
        })],
    );
    let groups_read = ws.call_service("task-groups", "read", vec![]);
    assert!(
        groups_read["members"]
            .as_array()
            .expect("group members")
            .iter()
            .any(|m| m["groupId"] == json!(group_id) && m["taskId"] == json!("task-grp-1"))
    );

    // 10. broadcast.acquireClaim + releaseClaim + commitClaim.
    let lease1 = ws.call_service("broadcast", "acquireClaim", vec![json!("e2e:claim:key")]);
    assert_eq!(lease1["status"], json!("acquired"));
    let tok1 = lease1["lease"]["token"]
        .as_str()
        .expect("lease token 1")
        .to_owned();
    let busy = ws.call_service("broadcast", "acquireClaim", vec![json!("e2e:claim:key")]);
    assert_eq!(busy["status"], json!("busy"));
    let _ = ws.call_service(
        "broadcast",
        "releaseClaim",
        vec![json!("e2e:claim:key"), json!(tok1)],
    );
    let lease2 = ws.call_service("broadcast", "acquireClaim", vec![json!("e2e:claim:key")]);
    assert_eq!(lease2["status"], json!("acquired"));
    let tok2 = lease2["lease"]["token"]
        .as_str()
        .expect("lease token 2")
        .to_owned();
    let _ = ws.call_service(
        "broadcast",
        "commitClaim",
        vec![json!("e2e:claim:key"), json!(tok2)],
    );
    let committed = ws.call_service("broadcast", "acquireClaim", vec![json!("e2e:claim:key")]);
    assert_eq!(committed["status"], json!("committed"));

    ws.close();
    bridge.shutdown();
    drop(bridge);
}

#[test]
fn e2e_j_real_kernel_session_tasks_and_v4_attachments() {
    let mut env = IsolatedEnv::new("domain-j-kernel");
    let Some(kernel_bin) = require_real_kernel_or_skip() else {
        return;
    };
    let bin_os = kernel_bin.as_os_str().to_owned();
    env.set_env("NIBI_KERNEL_BIN", Some(bin_os));
    let paths = ShellPaths::resolve().expect("resolve isolated ShellPaths");
    let ws_str = env.ws_str();

    // Create an immediate persisted session on the real `nibi-rs` kernel first.
    let session_id = {
        let mut host = Host::with_paths(Some(paths), env.workspace.clone());
        let client = host
            .spawn_kernel(1)
            .expect("spawn real nibi-rs kernel for session/create");
        let created = client
            .request(
                "session/create",
                json!({
                    "workspace": { "workspacePath": ws_str },
                    "persistence": "immediate",
                }),
            )
            .expect("session/create immediate");
        let id = created["session"]["sessionId"]
            .as_str()
            .expect("sessionId from real kernel")
            .to_owned();
        host.shutdown_kernel_gracefully(Duration::from_secs(5));
        id
    };
    assert!(!session_id.is_empty());

    let bridge = env.start_bridge("4.3.0-e2e");
    let mut ws = WsRpcClient::connect(&bridge);

    // Confirm real kernel session appears via RPC and syncs into tasks-index.sqlite.
    let tasks_before = ws.call_service(
        "nibi-task",
        "listTaskList",
        vec![json!({ "workspacePath": ws_str })],
    );
    assert!(
        tasks_before["items"]
            .as_array()
            .expect("task items")
            .iter()
            .any(|t| t["taskId"] == json!(session_id)),
        "persisted session missing from nibi-task.listTaskList: {tasks_before}"
    );

    // renameTask + pin + listPinnedTaskIds.
    let renamed = ws.call_service(
        "nibi-task",
        "renameTask",
        vec![json!({
            "workspacePath": ws_str,
            "taskId": session_id,
            "title": "E2E Kernel Renamed Task",
        })],
    );
    assert_eq!(renamed["title"], json!("E2E Kernel Renamed Task"));

    let _ = ws.call_service(
        "nibi-task",
        "setTaskPinned",
        vec![json!({
            "workspacePath": ws_str,
            "taskId": session_id,
            "pinned": true,
        })],
    );
    let pinned_ids = ws.call_service(
        "nibi-task",
        "listPinnedTaskIds",
        vec![json!({ "workspacePath": ws_str })],
    );
    assert!(
        pinned_ids
            .as_array()
            .expect("pinned ids")
            .iter()
            .any(|id| id == &json!(session_id))
    );

    // nibi-agent V4 chunked attachment upload: Begin -> Chunk -> Commit against real kernel.
    let att_bytes = b"Real kernel V4 attachment payload bytes 0123456789";
    let upload_id = "upload-e2e-v4-01";
    let plan = plan_upload(att_bytes, upload_id.to_owned()).expect("plan V4 upload");
    let chunk_b64 = encode_chunk_base64(att_bytes, 0).expect("encode chunk 0");

    let begin_res = ws.call_service(
        "nibi-agent",
        "attachmentBeginV4",
        vec![json!({
            "uploadId": upload_id,
            "sessionId": session_id,
            "fileName": "kernel-probe.txt",
            "mime": "text/plain",
            "totalBytes": plan.total_bytes,
            "totalChunks": plan.total_chunks,
            "checksum": plan.checksum,
        })],
    );
    assert_eq!(begin_res["uploadId"], json!(upload_id));

    let chunk_res = ws.call_service(
        "nibi-agent",
        "attachmentChunkV4",
        vec![json!({
            "uploadId": upload_id,
            "sessionId": session_id,
            "chunkIndex": 0,
            "dataBase64": chunk_b64,
        })],
    );
    assert_eq!(chunk_res["nextChunkIndex"], json!(1));

    let commit_res = ws.call_service(
        "nibi-agent",
        "attachmentCommitV4",
        vec![json!({
            "uploadId": upload_id,
            "sessionId": session_id,
        })],
    );
    let committed_ref = commit_res["ref"]
        .as_str()
        .expect("committed attachment ref");
    assert!(!committed_ref.is_empty());

    // deleteTask removes task from pinned list & task index.
    let _ = ws.call_service(
        "nibi-task",
        "deleteTask",
        vec![json!({
            "workspacePath": ws_str,
            "taskId": session_id,
        })],
    );
    let pinned_after = ws.call_service(
        "nibi-task",
        "listPinnedTaskIds",
        vec![json!({ "workspacePath": ws_str })],
    );
    assert!(
        !pinned_after
            .as_array()
            .expect("pinned after delete")
            .iter()
            .any(|id| id == &json!(session_id))
    );

    ws.close();
    bridge.shutdown();
    drop(bridge);
}
