//! `nibi-rs serve` 全链路单元测试与真实回环 TCP/WebSocket 集成测试。

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use nibi_kernel_api::clock::Clock;
use nibi_kernel_base::secret::{EnvSnapshot, RedactedString};
use nibi_kernel_net::tcp::{TcpListener, connect};
use nibi_kernel_node_store::{FixedOffset, RandomUuids, SystemClock, UuidSource};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use crate::serve::args::{
    ServeAction, ServicePlatform, generate_csprng_token, is_loopback_ip, parse,
    tokens_equal_constant_time,
};
use crate::serve::http_ws::{
    MAX_BODY_BYTES, MAX_HEADER_BYTES, MAX_WS_FRAME_BYTES, WsOpcode, crc32_ieee, encode_ws_frame,
    encode_ws2_fragments, is_ws_origin_allowed, parse_http_request, read_ws_frame,
    sanitize_request_target, serve_listener, verify_ws2_crc32,
};
use crate::serve::protocol::{
    PROFILE_WEB_REMOTE_REPLAYABLE, ReplayLog, RpcDispatcher, RpcError, ServerConfig, ServerState,
    UnavailableRpcDispatcher,
};
use crate::serve::supervisor::{
    CRASH_BACKOFF_MS, CRASH_WINDOW_MS, CrashBudget, LifecycleState, PersistedStatus,
    persist_status, read_status, render_service_template,
};
use crate::serve::web_assets;

struct SeqUuids(std::sync::Mutex<u32>);

impl UuidSource for SeqUuids {
    fn uuid(&self) -> String {
        let mut g = self.0.lock().unwrap();
        *g += 1;
        format!("00000000-0000-4000-8000-{:012x}", *g)
    }
}

struct StubDispatcher;

#[async_trait]
impl RpcDispatcher for StubDispatcher {
    async fn dispatch(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            "echo" => Ok(json!({ "echo": params })),
            other => Err(RpcError::not_attached(other)),
        }
    }
}

fn test_clock() -> Arc<dyn Clock> {
    Arc::new(SystemClock::new(Arc::new(FixedOffset::utc())))
}

#[test]
fn non_loopback_requires_generated_high_entropy_token_unless_no_token() {
    let env = EnvSnapshot::default();
    let cwd = PathBuf::from("/tmp/nibi-ws");
    let uuids = RandomUuids;

    // 默认回环不自动强制 token。
    let local = parse(&[], &env, &cwd, &uuids).unwrap();
    assert_eq!(local.action, ServeAction::Start);
    assert!(is_loopback_ip(local.host));
    assert!(local.auth_token.is_none());
    assert!(!local.token_generated);

    // 绑定 0.0.0.0 自动生成高熵 64 hex token。
    let public = parse(
        &[
            "--host".into(),
            "0.0.0.0".into(),
            "--port".into(),
            "0".into(),
        ],
        &env,
        &cwd,
        &uuids,
    )
    .unwrap();
    assert!(!is_loopback_ip(public.host));
    assert!(public.token_generated);
    let token_a = public.auth_token.as_ref().unwrap().expose().to_owned();
    assert_eq!(token_a.len(), 64);
    assert!(token_a.bytes().all(|b| b.is_ascii_hexdigit()));

    // 再次生成必须不同。
    let token_b = generate_csprng_token(&uuids);
    assert_ne!(token_a, token_b.expose());

    // 显式 --no-token 允许关闭 token。
    let opted_out = parse(
        &["--host".into(), "::".into(), "--no-token".into()],
        &env,
        &cwd,
        &uuids,
    )
    .unwrap();
    assert!(opted_out.no_token);
    assert!(opted_out.auth_token.is_none());

    // --token 与 --no-token 互斥。
    assert!(
        parse(
            &["--token".into(), "abc".into(), "--no-token".into()],
            &env,
            &cwd,
            &uuids,
        )
        .is_err()
    );

    // 规范化 IPv4-mapped IPv6 回环识别。
    assert!(is_loopback_ip(IpAddr::V6(Ipv6Addr::new(
        0, 0, 0, 0, 0, 0xffff, 0x7f00, 0x0001
    ))));
    assert!(!is_loopback_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10))));
}

#[test]
fn constant_time_token_comparison_handles_exact_mismatch_and_length() {
    assert!(tokens_equal_constant_time("secret-1234", "secret-1234"));
    assert!(!tokens_equal_constant_time("secret-1234", "secret-1235"));
    assert!(!tokens_equal_constant_time("secret", "secret-1234"));
    assert!(!tokens_equal_constant_time("", "secret"));
    assert!(tokens_equal_constant_time("", ""));
}

#[test]
fn crash_budget_sliding_window_backoff_and_exhaustion() {
    let mut budget = CrashBudget::new();
    let t0 = 1_000_000;
    for (idx, expected_delay) in CRASH_BACKOFF_MS.iter().enumerate() {
        let decision = budget.record_crash(t0 + (idx as u64) * 1_000);
        assert!(decision.should_restart, "crash {} should restart", idx + 1);
        assert!(!decision.exhausted);
        assert_eq!(decision.delay_ms, *expected_delay);
    }
    let sixth = budget.record_crash(t0 + 10_000);
    assert!(!sixth.should_restart);
    assert!(sixth.exhausted);
    assert!(budget.snapshot(t0 + 10_000).exhausted);

    // 窗口过期后重置预算。
    let snap = budget.snapshot(t0 + CRASH_WINDOW_MS + 10_001);
    assert_eq!(snap.crash_count, 0);
    assert!(!snap.exhausted);
    assert_eq!(snap.next_restart_delay_ms, CRASH_BACKOFF_MS[0]);
}

#[tokio::test]
async fn supervisor_persists_private_metadata_without_token() {
    let tmp = tempfile::tempdir().unwrap();
    let clock = test_clock();
    let status = PersistedStatus {
        state: LifecycleState::Ready,
        pid: Some(std::process::id()),
        port: Some(4040),
        host: Some("127.0.0.1".to_owned()),
        version: "0.1.0".to_owned(),
        generation: 2,
        started_at: Some(1234),
        last_exit_reason: None,
        service_registered: false,
        running_task_count: 1,
        crash_budget: CrashBudget::new().snapshot(1234),
        updated_at: 1234,
    };
    persist_status(tmp.path(), &status).await.unwrap();
    let state_file = tmp.path().join("state.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        #[expect(
            clippy::disallowed_methods,
            reason = "测试校验 state.json 的 Unix 0600 权限位"
        )]
        let mode = std::fs::metadata(&state_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let loaded = read_status(tmp.path(), "0.1.0", clock.as_ref())
        .await
        .unwrap();
    assert_eq!(loaded.state, LifecycleState::Ready);
    assert_eq!(loaded.port, Some(4040));

    // 服务单元模板不含 token 明文，且 systemd 正确引用 EnvironmentFile 并转义 %。
    let env = EnvSnapshot::default();
    let args = parse(
        &[
            "--workspace".into(),
            "/tmp/ws with space%1".into(),
            "--state-dir".into(),
            "/tmp/state%dir".into(),
            "--token".into(),
            "super-secret-value".into(),
        ],
        &env,
        tmp.path(),
        &SeqUuids(std::sync::Mutex::new(0)),
    )
    .unwrap();
    let systemd = render_service_template(ServicePlatform::Systemd, &args).unwrap();
    assert!(!systemd.contains("super-secret-value"));
    assert!(systemd.contains("EnvironmentFile=-\"/tmp/state%%dir/service.env\""));
    assert!(systemd.contains("--workspace \"/tmp/ws with space%%1\""));

    let launchd = render_service_template(ServicePlatform::Launchd, &args).unwrap();
    assert!(!launchd.contains("super-secret-value"));

    // schtasks 必须拒绝含 cmd.exe 元字符（% / & / | / ^ / < / > / ! / "）的路径。
    assert!(render_service_template(ServicePlatform::Schtasks, &args).is_err());
    for bad in ["a&b", "a|b", "a^b", "a<b", "a>b", "a!b", "a%b", "a\"b"] {
        let bad_args = parse(
            &["--workspace".into(), bad.into()],
            &env,
            tmp.path(),
            &SeqUuids(std::sync::Mutex::new(0)),
        )
        .unwrap();
        assert!(
            render_service_template(ServicePlatform::Schtasks, &bad_args).is_err(),
            "schtasks should reject {bad}"
        );
    }
    let clean_args = parse(
        &[
            "--workspace".into(),
            tmp.path().display().to_string(),
            "--state-dir".into(),
            tmp.path().join("state").display().to_string(),
            "--token".into(),
            "super-secret-value".into(),
        ],
        &env,
        tmp.path(),
        &SeqUuids(std::sync::Mutex::new(0)),
    )
    .unwrap();
    let schtasks = render_service_template(ServicePlatform::Schtasks, &clean_args).unwrap();
    assert!(!schtasks.contains("super-secret-value"));

    // Restart 在旧实例未能在超时内退出时必须返回 exit 1（StopFailed），不覆盖旧状态启动新实例。
    let restart_args = parse(
        &[
            "restart".into(),
            "--state-dir".into(),
            tmp.path().display().to_string(),
            "--port".into(),
            "0".into(),
        ],
        &env,
        tmp.path(),
        &SeqUuids(std::sync::Mutex::new(0)),
    )
    .unwrap();
    let exit_code = crate::serve::run_command_with_stop_timeout(
        restart_args,
        clock.clone(),
        Arc::new(UnavailableRpcDispatcher),
        CancellationToken::new(),
        Duration::from_millis(60),
    )
    .await
    .unwrap();
    assert_eq!(exit_code, 1);
    let after = read_status(tmp.path(), "0.1.0", clock.as_ref())
        .await
        .unwrap();
    assert_eq!(after.state, LifecycleState::StopFailed);
}

#[test]
fn path_sanitization_blocks_traversal_encoding_and_drive_prefixes() {
    assert!(sanitize_request_target("/api/server-info?foo=bar").is_ok());
    assert!(sanitize_request_target("/assets/app.js").is_ok());
    assert!(sanitize_request_target("/../etc/passwd").is_err());
    assert!(sanitize_request_target("/%2e%2e/etc/passwd").is_err());
    assert!(sanitize_request_target("/%252e%252e/secret").is_err());
    assert!(sanitize_request_target("/assets/a%00b").is_err());
    assert!(sanitize_request_target("/assets/a\\b").is_err());
    assert!(sanitize_request_target("/Z:/windows/win.ini").is_err());
    assert!(sanitize_request_target("/Z%3A/windows/win.ini").is_err());
}

#[tokio::test]
async fn http_parser_rejects_oversized_headers_and_body() {
    let huge_header = format!(
        "GET /healthz HTTP/1.1\r\nX-Pad: {}\r\n\r\n",
        "a".repeat(MAX_HEADER_BYTES + 16)
    );
    let mut cursor = std::io::Cursor::new(huge_header.into_bytes());
    let err = parse_http_request(&mut cursor).await.unwrap_err();
    assert_eq!(err.status, 431);

    let huge_body = format!(
        "POST /api/v1/rpc HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        MAX_BODY_BYTES + 1
    );
    let mut cursor = std::io::Cursor::new(huge_body.into_bytes());
    let err = parse_http_request(&mut cursor).await.unwrap_err();
    assert_eq!(err.status, 413);
}

#[test]
fn rfc6455_handshake_sha1_vector_mask_codec_and_crc32() {
    use base64::Engine;

    // RFC 3174 SHA-1 vector: "abc"
    let digest = nibi_kernel_net::sha1_digest(b"abc");
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(hex, "a9993e364706816aba3e25717850c26c9cd0d89d");

    // RFC 6455 §1.3 official Sec-WebSocket-Accept vector.
    assert_eq!(
        nibi_kernel_net::websocket_accept("dGhlIHNhbXBsZSBub25jZQ=="),
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    );

    // IEEE CRC32 standard check vector: "123456789" -> 0xCBF43926
    assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    assert!(verify_ws2_crc32(b"123456789", 0xCBF4_3926));
    assert!(!verify_ws2_crc32(b"123456780", 0xCBF4_3926));

    // 多字节中文 UTF-8 跨分片无损 Base64 重组与 CRC32 校验。
    let zh_payload = "宣纸书案·远控终端测试".repeat(20);
    let fragments = encode_ws2_fragments(7, zh_payload.as_bytes(), 300);
    assert!(fragments.len() > 1);
    let mut rebuilt = Vec::new();
    for (idx, frag) in fragments.iter().enumerate() {
        assert_eq!(frag["encoding"], "base64");
        assert_eq!(frag["fragmentIndex"], idx);
        let serialized = serde_json::to_vec(frag).unwrap();
        assert!(serialized.len() <= MAX_WS_FRAME_BYTES);
        let chunk = base64::engine::general_purpose::STANDARD
            .decode(frag["payload"].as_str().unwrap())
            .unwrap();
        rebuilt.extend_from_slice(&chunk);
    }
    assert_eq!(rebuilt, zh_payload.as_bytes());
    let expected_crc = u32::try_from(fragments[0]["crc32"].as_u64().unwrap()).unwrap();
    assert!(verify_ws2_crc32(&rebuilt, expected_crc));

    // 近 1 MiB 大载荷：确保每片外层 JSON 仍严格 <= MAX_WS_FRAME_BYTES。
    let big_payload = vec![b'x'; MAX_WS_FRAME_BYTES + 128];
    let big_frags = encode_ws2_fragments(8, &big_payload, MAX_WS_FRAME_BYTES);
    assert!(big_frags.len() >= 2);
    for frag in &big_frags {
        assert!(serde_json::to_vec(frag).unwrap().len() <= MAX_WS_FRAME_BYTES);
    }

    // Origin CSWSH 校验（含 scheme 白名单）。
    assert!(is_ws_origin_allowed(None, Some("127.0.0.1:3030")));
    assert!(is_ws_origin_allowed(
        Some("http://localhost:5173"),
        Some("127.0.0.1:3030")
    ));
    assert!(!is_ws_origin_allowed(Some("null"), Some("127.0.0.1:3030")));
    assert!(!is_ws_origin_allowed(
        Some("https://evil.example"),
        Some("127.0.0.1:3030")
    ));
    assert!(!is_ws_origin_allowed(
        Some("file:///tmp/index.html"),
        Some("127.0.0.1:3030")
    ));
}

#[tokio::test]
async fn ws_frame_mask_roundtrip_and_unmasked_rejection() {
    let encoded = encode_ws_frame(true, WsOpcode::Text, b"hello nibi", Some([1, 2, 3, 4]));
    let mut cursor = std::io::Cursor::new(encoded);
    let frame = read_ws_frame(&mut cursor, true, MAX_WS_FRAME_BYTES)
        .await
        .unwrap()
        .unwrap();
    assert!(frame.fin);
    assert_eq!(frame.opcode, WsOpcode::Text);
    assert_eq!(frame.payload, b"hello nibi");

    let unmasked = encode_ws_frame(true, WsOpcode::Text, b"bad", None);
    let mut cursor = std::io::Cursor::new(unmasked);
    assert!(
        read_ws_frame(&mut cursor, true, MAX_WS_FRAME_BYTES)
            .await
            .is_err()
    );
}

#[test]
fn embedded_web_assets_contain_themes_and_avoid_inner_html() {
    let html = web_assets::lookup("/").unwrap();
    assert!(html.content_type.starts_with("text/html"));
    assert!(html.body.contains("web-remote-replayable"));
    assert!(!html.body.contains("<script>"));

    let css = web_assets::lookup("/assets/app.css").unwrap();
    for theme in [
        ".theme-nibi-light",
        ".theme-nibi-mist",
        ".theme-nibi-dark",
        ".theme-nibi-obsidian",
    ] {
        assert!(css.body.contains(theme), "missing theme {theme}");
    }
    assert!(css.body.contains("prefers-reduced-motion"));
    assert!(css.body.contains("data-document-hidden"));

    let js = web_assets::lookup("/assets/app.js").unwrap();
    assert!(!js.body.contains("innerHTML"));
    assert!(!js.body.contains("outerHTML"));
    assert!(!js.body.contains("insertAdjacentHTML"));
    assert!(js.body.contains("textContent"));
    assert!(js.body.contains("msg.replayedCount === 0"));
    assert!(js.body.contains("ALLOWED_THEMES"));
}

async fn send_http(addr: SocketAddr, request: &str) -> String {
    let mut stream = connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.unwrap();
    String::from_utf8_lossy(&resp).into_owned()
}

#[tokio::test]
async fn loopback_http_auth_manifest_web_and_ws2_replay() {
    let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let replay = Arc::new(ReplayLog::new(4));
    let config = ServerConfig {
        version: "0.1.0".to_owned(),
        min_compatible_version: "0.1.0".to_owned(),
        workspace_path: PathBuf::from("/tmp/nibi-test-ws"),
        host: addr.ip().to_string(),
        port: addr.port(),
        auth_token: Some(RedactedString::new("tok_test_123456")),
        serve_web: true,
        daemon: false,
        log_epoch: "ep_test_1".to_owned(),
    };
    let state = Arc::new(ServerState::new(
        config,
        Arc::new(StubDispatcher),
        replay,
        test_clock(),
    ));
    state
        .replay
        .publish("assistant.chunk", json!({ "text": "one" }));
    state
        .replay
        .publish("assistant.chunk", json!({ "text": "two" }));
    state
        .replay
        .publish("assistant.chunk", json!({ "text": "three" }));

    let shutdown = CancellationToken::new();
    let server_shutdown = shutdown.clone();
    let server_state = state.clone();
    let task = tokio::spawn(async move {
        serve_listener(listener, server_state, server_shutdown)
            .await
            .unwrap();
    });

    // /healthz 无需 token
    let health = send_http(addr, "GET /healthz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
    assert!(health.starts_with("HTTP/1.1 200 OK"));
    assert!(health.contains("\"mode\":\"rust-native\""));
    assert!(health.contains("X-Content-Type-Options: nosniff"));
    assert!(health.contains("X-Frame-Options: DENY"));

    // /api/server-info 未带 token -> 401
    let unauth = send_http(
        addr,
        "GET /api/server-info HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    )
    .await;
    assert!(unauth.starts_with("HTTP/1.1 401 Unauthorized"));

    // /api/server-info 带 Bearer token -> 200，且明确区分双链路语义
    let authed = send_http(
        addr,
        "GET /api/server-info HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer tok_test_123456\r\n\r\n",
    )
    .await;
    assert!(authed.starts_with("HTTP/1.1 200 OK"));
    assert!(authed.contains("\"desktopContinuous\":false"));
    assert!(authed.contains("\"webRemoteReplayable\":true"));
    assert!(!authed.contains("tok_test_123456"));

    // /api/v1/source-server/manifest 兼容字段
    let manifest = send_http(
        addr,
        "GET /api/v1/source-server/manifest HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer tok_test_123456\r\n\r\n",
    )
    .await;
    assert!(manifest.starts_with("HTTP/1.1 200 OK"));
    assert!(manifest.contains("\"schemaVersion\":1"));
    assert!(manifest.contains("\"engine\":\"nibi-rs\""));
    assert!(manifest.contains("\"nodeRequired\":false"));

    // POST /api/v1/rpc 走注入分发器（Bearer 放行）
    let body = r#"{"jsonrpc":"2.0","id":9,"method":"echo","params":{"ok":true}}"#;
    let rpc = send_http(
        addr,
        &format!(
            "POST /api/v1/rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer tok_test_123456\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
    .await;
    assert!(rpc.starts_with("HTTP/1.1 200 OK"));
    assert!(rpc.contains("\"echo\":{\"ok\":true}"));

    // Cookie 鉴权的 POST /api/v1/rpc 严格 CSRF 校验：缺 Origin -> 403、跨端口 -> 403、非 JSON -> 415、同源 JSON -> 200
    let host_port = format!("127.0.0.1:{}", addr.port());
    let no_origin = send_http(
        addr,
        &format!(
            "POST /api/v1/rpc HTTP/1.1\r\nHost: {host_port}\r\nCookie: nibi_lite_token=tok_test_123456\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
    .await;
    assert!(no_origin.starts_with("HTTP/1.1 403 Forbidden"));

    let cross_port = send_http(
        addr,
        &format!(
            "POST /api/v1/rpc HTTP/1.1\r\nHost: {host_port}\r\nOrigin: http://127.0.0.1:1\r\nCookie: nibi_lite_token=tok_test_123456\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
    .await;
    assert!(cross_port.starts_with("HTTP/1.1 403 Forbidden"));

    let plain_ct = send_http(
        addr,
        &format!(
            "POST /api/v1/rpc HTTP/1.1\r\nHost: {host_port}\r\nOrigin: http://{host_port}\r\nCookie: nibi_lite_token=tok_test_123456\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
    .await;
    assert!(plain_ct.starts_with("HTTP/1.1 415 Unsupported Media Type"));

    let same_origin_cookie = send_http(
        addr,
        &format!(
            "POST /api/v1/rpc HTTP/1.1\r\nHost: {host_port}\r\nOrigin: http://{host_port}\r\nCookie: nibi_lite_token=tok_test_123456\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
    .await;
    assert!(same_origin_cookie.starts_with("HTTP/1.1 200 OK"));

    // GET / 返回内嵌 Folio Desk HTML
    let index = send_http(addr, "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
    assert!(index.starts_with("HTTP/1.1 200 OK"));
    assert!(index.contains("text/html; charset=utf-8"));
    assert!(index.contains("NIBI Folio Desk"));

    // WebSocket /api/v1/remote/ws2 断线水位续传（从 lastSeq=1 补齐 #2、#3）
    let mut ws = connect(addr).await.unwrap();
    let req = "GET /api/v1/remote/ws2?logEpoch=ep_test_1&lastSeq=1 HTTP/1.1\r\n\
Host: 127.0.0.1\r\n\
Authorization: Bearer tok_test_123456\r\n\
Upgrade: websocket\r\n\
Connection: Upgrade\r\n\
Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
Sec-WebSocket-Version: 13\r\n\r\n";
    ws.write_all(req.as_bytes()).await.unwrap();
    ws.flush().await.unwrap();

    // 读取 101 响应头
    let mut head = Vec::new();
    let mut one = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        ws.read_exact(&mut one).await.unwrap();
        head.push(one[0]);
    }
    let head_str = String::from_utf8(head).unwrap();
    assert!(head_str.starts_with("HTTP/1.1 101 Switching Protocols"));
    assert!(head_str.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));

    let welcome = read_ws_frame(&mut ws, false, MAX_WS_FRAME_BYTES)
        .await
        .unwrap()
        .unwrap();
    let welcome_json: Value = serde_json::from_slice(&welcome.payload).unwrap();
    assert_eq!(welcome_json["profile"], PROFILE_WEB_REMOTE_REPLAYABLE);
    assert_eq!(welcome_json["reset"], false);
    assert_eq!(welcome_json["replayedCount"], 2);

    let ev2 = read_ws_frame(&mut ws, false, MAX_WS_FRAME_BYTES)
        .await
        .unwrap()
        .unwrap();
    let ev2_json: Value = serde_json::from_slice(&ev2.payload).unwrap();
    assert_eq!(ev2_json["seq"], 2);
    assert_eq!(ev2_json["payload"]["text"], "two");

    let ev3 = read_ws_frame(&mut ws, false, MAX_WS_FRAME_BYTES)
        .await
        .unwrap()
        .unwrap();
    let ev3_json: Value = serde_json::from_slice(&ev3.payload).unwrap();
    assert_eq!(ev3_json["seq"], 3);
    assert_eq!(ev3_json["payload"]["text"], "three");

    // 验证代际不匹配时触发 reset=true 全量重放。
    let resume = encode_ws_frame(
        true,
        WsOpcode::Text,
        br#"{"type":"resume","logEpoch":"ep_stale","lastSeq":99}"#,
        Some([9, 8, 7, 6]),
    );
    ws.write_all(&resume).await.unwrap();
    ws.flush().await.unwrap();
    let ack = read_ws_frame(&mut ws, false, MAX_WS_FRAME_BYTES)
        .await
        .unwrap()
        .unwrap();
    let ack_json: Value = serde_json::from_slice(&ack.payload).unwrap();
    assert_eq!(ack_json["type"], "resume-ack");
    assert_eq!(ack_json["reset"], true);
    assert_eq!(ack_json["replayedCount"], 3);
    for expected_seq in [1, 2, 3] {
        let replayed = read_ws_frame(&mut ws, false, MAX_WS_FRAME_BYTES)
            .await
            .unwrap()
            .unwrap();
        let replayed_json: Value = serde_json::from_slice(&replayed.payload).unwrap();
        assert_eq!(replayed_json["seq"], expected_seq);
    }

    // 验证长连接期间服务端切换 logEpoch 时，先发 replay-reset 再发新代际事件。
    state.replay.set_epoch("ep_test_2".to_owned());
    state
        .replay
        .publish("assistant.chunk", json!({ "text": "fresh" }));
    let reset_frame = read_ws_frame(&mut ws, false, MAX_WS_FRAME_BYTES)
        .await
        .unwrap()
        .unwrap();
    let reset_json: Value = serde_json::from_slice(&reset_frame.payload).unwrap();
    assert_eq!(reset_json["type"], "replay-reset");
    assert_eq!(reset_json["reset"], true);
    assert_eq!(reset_json["logEpoch"], "ep_test_2");
    assert_eq!(reset_json["replayedCount"], 1);

    let fresh_frame = read_ws_frame(&mut ws, false, MAX_WS_FRAME_BYTES)
        .await
        .unwrap()
        .unwrap();
    let fresh_json: Value = serde_json::from_slice(&fresh_frame.payload).unwrap();
    assert_eq!(fresh_json["logEpoch"], "ep_test_2");
    assert_eq!(fresh_json["seq"], 1);
    assert_eq!(fresh_json["payload"]["text"], "fresh");

    // 验证未挂载内核时返回诚实的 501 / -32601 错误而非伪造数据。
    let unavail = UnavailableRpcDispatcher;
    let err = unavail
        .dispatch("session.list", json!({}))
        .await
        .unwrap_err();
    assert_eq!(err.http_status, 501);
    assert_eq!(err.code, -32601);

    // 优雅关停并验证服务端尽力下发 WS Close 1001 帧。
    shutdown.cancel();
    if let Ok(Ok(Some(close_frame))) = tokio::time::timeout(
        Duration::from_secs(2),
        read_ws_frame(&mut ws, false, MAX_WS_FRAME_BYTES),
    )
    .await
    {
        assert_eq!(close_frame.opcode, WsOpcode::Close);
        assert_eq!(&close_frame.payload[..2], &1001_u16.to_be_bytes());
    }
    tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap();
}

#[test]
fn daemon_worker_and_token_file_args_never_expose_secret_on_argv() {
    let env = EnvSnapshot::default();
    let cwd = PathBuf::from("/tmp/nibi-ws");
    let uuids = RandomUuids;

    // --daemon-worker + --token-file 可正常解析且不自动重造 token。
    let parsed = parse(
        &[
            "start".into(),
            "--host".into(),
            "0.0.0.0".into(),
            "--port".into(),
            "0".into(),
            "--daemon-worker".into(),
            "--token-file".into(),
            "/tmp/nibi-state/auth.token".into(),
            "--web".into(),
        ],
        &env,
        &cwd,
        &uuids,
    )
    .unwrap();
    assert!(parsed.daemon_worker);
    assert!(!parsed.token_generated);
    assert!(parsed.auth_token.is_none());
    assert_eq!(
        parsed.token_file,
        Some(PathBuf::from("/tmp/nibi-state/auth.token"))
    );

    // --token-file 与 --token / --no-token 互斥。
    assert!(
        parse(
            &[
                "--token".into(),
                "secret".into(),
                "--token-file".into(),
                "/tmp/t".into()
            ],
            &env,
            &cwd,
            &uuids,
        )
        .is_err()
    );
    assert!(
        parse(
            &["--no-token".into(), "--token-file".into(), "/tmp/t".into()],
            &env,
            &cwd,
            &uuids,
        )
        .is_err()
    );

    // build_worker_args 必须剥离 --daemon，绝不含 --token 或明文秘钥，只传 --token-file。
    let sup_args = parse(
        &[
            "start".into(),
            "--daemon".into(),
            "--token".into(),
            "top-secret-never-argv".into(),
            "--web".into(),
        ],
        &env,
        &cwd,
        &uuids,
    )
    .unwrap();
    let worker_args = crate::serve::supervisor::build_worker_args(
        &sup_args,
        Some(std::path::Path::new("/tmp/nibi-state/auth.token")),
    );
    assert!(worker_args.contains(&"--daemon-worker".to_owned()));
    assert!(!worker_args.contains(&"--daemon".to_owned()));
    assert!(!worker_args.contains(&"--token".to_owned()));
    assert!(worker_args.contains(&"--token-file".to_owned()));
    assert!(
        !worker_args
            .iter()
            .any(|item| item.contains("top-secret-never-argv"))
    );
}

#[test]
fn embedded_web_assets_wire_v4_rpc_and_keep_strict_csp() {
    let html = web_assets::lookup("/").unwrap();
    assert!(html.body.contains("btn-new-session"));
    assert!(html.body.contains("session-list"));
    assert!(!html.body.contains("<style"));
    assert!(!html.body.contains("<script>"));

    let js = web_assets::lookup("/assets/app.js").unwrap();
    assert!(!js.body.contains("innerHTML"));
    assert!(!js.body.contains("outerHTML"));
    assert!(!js.body.contains("insertAdjacentHTML"));
    for required in [
        "runtime/capabilities",
        "session/list",
        "session/create",
        "session/messages",
        "session/send",
        "v4/conversation/subscribe",
        "v4/command",
        "crc32Ieee",
        "msg.replayedCount === 0",
        "ALLOWED_THEMES",
    ] {
        assert!(js.body.contains(required), "missing JS token {required}");
    }
}

#[test]
fn kernel_bridge_redact_json_value_scrubs_secrets_preserving_structure() {
    let raw = json!({
        "ok": true,
        "count": 3,
        "nested": {
            "header": "Authorization: Bearer super_secret_token_value_123456",
            "safe": "hello world"
        },
        "items": ["sk-abcdefghijklmnopqrstuvwxyz123456"]
    });
    let redacted = crate::serve::kernel_bridge::redact_json_value(raw);
    assert_eq!(redacted["ok"], true);
    assert_eq!(redacted["count"], 3);
    assert_eq!(redacted["nested"]["safe"], "hello world");
    let serialized = redacted.to_string();
    assert!(!serialized.contains("super_secret_token_value_123456"));
    assert!(!serialized.contains("sk-abcdefghijklmnopqrstuvwxyz123456"));
}

#[tokio::test]
async fn live_kernel_rpc_dispatcher_round_trip_and_replay_events() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace = tmp.path().join("ws");
    let storage = tmp.path().join("storage");
    let home = tmp.path().join("home");
    nibi_kernel_fs::create_dir_all(&workspace).await.unwrap();
    nibi_kernel_fs::create_dir_all(&storage).await.unwrap();
    nibi_kernel_fs::create_dir_all(&home).await.unwrap();

    let env = EnvSnapshot::from(vec![
        ("HOME".to_owned(), home.to_string_lossy().into_owned()),
        (
            "USERPROFILE".to_owned(),
            home.to_string_lossy().into_owned(),
        ),
        (
            "NIBI_STORAGE_DIR".to_owned(),
            storage.to_string_lossy().into_owned(),
        ),
        (
            "NIBI_SESSION_DB_PATH".to_owned(),
            storage
                .join("sessions.sqlite")
                .to_string_lossy()
                .into_owned(),
        ),
    ]);

    let replay = Arc::new(ReplayLog::with_epoch("ep_live_1".to_owned(), 64));
    let bridge = crate::serve::kernel_bridge::LiveKernelRpcDispatcher::start(
        &workspace,
        &env,
        replay.clone(),
    )
    .await
    .unwrap();

    // 1. 真实内核 runtime/capabilities 往返。
    let caps = bridge
        .dispatch("runtime/capabilities", json!({}))
        .await
        .unwrap();
    assert_eq!(caps["independentPlanState"], true);
    assert_eq!(caps["historyFirst"], true);

    // 2. 真实内核 session/list（自动绑定服务 workspace）。
    let listed = bridge.dispatch("session/list", json!({})).await.unwrap();
    assert!(listed["sessions"].is_array());

    // 3. 越界 workspacePath 与未白名单方法必须 fail-closed 拒绝。
    let outside = bridge
        .dispatch(
            "session/list",
            json!({ "workspace": { "workspacePath": "/etc", "workspaceKey": "/etc" } }),
        )
        .await
        .unwrap_err();
    assert_eq!(outside.http_status, 403);

    let unallowed = bridge
        .dispatch("evil/unknownMethod", json!({}))
        .await
        .unwrap_err();
    assert_eq!(unallowed.code, -32601);

    // 4. 创建会话并订阅 conversation/<id>，验证内核通知经 ReplayLog::publish 实时落入缓冲。
    let mut rx = replay.subscribe();
    let ws_str = workspace.to_string_lossy().into_owned();
    let created = bridge
        .dispatch(
            "session/create",
            json!({
                "workspace": { "workspacePath": ws_str, "workspaceKey": ws_str },
                "persistence": "immediate"
            }),
        )
        .await
        .unwrap();
    let session_id = created["session"]["sessionId"]
        .as_str()
        .or_else(|| created["projection"]["sessionId"].as_str())
        .expect("session/create should return session.sessionId")
        .to_owned();

    let sub = bridge
        .dispatch(
            "v4/conversation/subscribe",
            json!({
                "topic": format!("conversation/{session_id}"),
                "connectionId": "conn_test",
                "clientMode": "web-remote-replayable"
            }),
        )
        .await
        .unwrap();
    assert!(sub["ack"]["subscriptionId"].is_string());

    let ev = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("should receive live kernel notification in ReplayLog")
        .unwrap();
    assert!(ev.seq >= 1);
    assert!(!ev.kind.is_empty());

    let (_, latest_seq) = replay.epoch_and_latest();
    assert!(latest_seq >= 1);

    bridge.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn daemon_supervisor_recovers_exhausts_budget_and_honors_stop_request() {
    use crate::serve::supervisor::{SupervisorPolicy, supervise_command};

    fn fast_backoff(delay_ms: u64) -> Duration {
        Duration::from_millis((delay_ms / 100).max(10))
    }

    let tmp = tempfile::tempdir().unwrap();
    let state_dir = tmp.path().join("state");
    let count_file = tmp.path().join("count.txt");
    let env = EnvSnapshot::default();
    let parsed = parse(
        &[
            "start".into(),
            "--daemon".into(),
            "--workspace".into(),
            tmp.path().to_string_lossy().into_owned(),
            "--state-dir".into(),
            state_dir.to_string_lossy().into_owned(),
        ],
        &env,
        tmp.path(),
        &RandomUuids,
    )
    .unwrap();
    let clock = test_clock();
    let fast_policy = SupervisorPolicy {
        grace_timeout: Duration::from_secs(2),
        kill_timeout: Duration::from_secs(2),
        backoff_scale: fast_backoff,
    };

    // 场景 A：子进程持续非零退出并打印含 token 的 stderr，验证 CrashBudget 耗尽后落为 Failed 且 reason 已脱敏。
    let crash_script = format!(
        "echo Bearer sk-crashsecret1234567890abcdef >&2; n=$(cat \"{}\" 2>/dev/null || echo 0); n=$((n+1)); echo \"$n\" > \"{}\"; exit 7",
        count_file.display(),
        count_file.display()
    );
    let code = supervise_command(
        std::path::Path::new("/bin/sh"),
        &["-c".to_owned(), crash_script],
        &parsed,
        "0.1.0",
        clock.clone(),
        CancellationToken::new(),
        fast_policy,
    )
    .await
    .unwrap();
    assert_eq!(code, 1);
    let final_status = read_status(&state_dir, "0.1.0", clock.as_ref())
        .await
        .unwrap();
    assert_eq!(final_status.state, LifecycleState::Failed);
    assert_eq!(final_status.generation, 6);
    assert!(final_status.crash_budget.exhausted);
    let reason = final_status.last_exit_reason.unwrap_or_default();
    assert!(reason.contains("status 7"));
    assert!(!reason.contains("sk-crashsecret1234567890abcdef"));
    let count_bytes = nibi_kernel_fs::read_optional(&count_file)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&count_bytes).trim(), "6");

    // 场景 B：子进程前 1 次崩溃后恢复，收到 stop.request 后优雅退出且不触发重启。
    let state_dir_b = tmp.path().join("state-b");
    let count_file_b = tmp.path().join("count-b.txt");
    let parsed_b = parse(
        &[
            "start".into(),
            "--daemon".into(),
            "--workspace".into(),
            tmp.path().to_string_lossy().into_owned(),
            "--state-dir".into(),
            state_dir_b.to_string_lossy().into_owned(),
        ],
        &env,
        tmp.path(),
        &RandomUuids,
    )
    .unwrap();
    let stop_file = crate::serve::supervisor::stop_request_path(&state_dir_b);
    let recover_script = format!(
        "n=$(cat \"{}\" 2>/dev/null || echo 0); n=$((n+1)); echo \"$n\" > \"{}\"; if [ \"$n\" -eq 1 ]; then exit 2; fi; while [ ! -f \"{}\" ]; do sleep 0.05; done; exit 0",
        count_file_b.display(),
        count_file_b.display(),
        stop_file.display()
    );
    let sup_state_dir = state_dir_b.clone();
    let sup_clock = clock.clone();
    let sup_task = tokio::spawn(async move {
        supervise_command(
            std::path::Path::new("/bin/sh"),
            &["-c".to_owned(), recover_script],
            &parsed_b,
            "0.1.0",
            sup_clock,
            CancellationToken::new(),
            fast_policy,
        )
        .await
        .unwrap()
    });

    // 等待第 2 代 worker 启动（验证 Recovering -> generation == 2 发生）。
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(bytes) = nibi_kernel_fs::read_optional(&count_file_b).await.unwrap()
            && String::from_utf8_lossy(&bytes).trim() == "2"
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "worker did not respawn"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 写入 stop.request，验证监督进程干净停止且不进入第 3 代。
    nibi_kernel_fs::atomic_write(
        &stop_file,
        b"stop:test\n",
        nibi_kernel_fs::WriteOptions {
            mode: nibi_kernel_fs::FileMode::Private,
            temp_name: nibi_kernel_fs::TempName::Hidden,
            parent: nibi_kernel_fs::ParentDir::Create,
            rename_retry: nibi_kernel_fs::NODE_RENAME_RETRY,
        },
    )
    .await
    .unwrap();
    let stop_code = tokio::time::timeout(Duration::from_secs(5), sup_task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stop_code, 0);
    let stopped_status = read_status(&sup_state_dir, "0.1.0", clock.as_ref())
        .await
        .unwrap();
    assert_eq!(stopped_status.state, LifecycleState::Stopped);
    assert_eq!(stopped_status.generation, 2);
    assert!(!nibi_kernel_fs::exists(&stop_file).await);
}

/// 与 `web_assets.rs` 中 `extractRawPayloadJson` 同语义的顶层 `"payload"` 原始 JSON 切片器。
fn extract_raw_payload_json(raw: &str) -> Option<&str> {
    let bytes = raw.as_bytes();
    let len = bytes.len();

    let skip_ws = |mut idx: usize| -> usize {
        while idx < len && matches!(bytes[idx], b' ' | b'\t' | b'\r' | b'\n') {
            idx += 1;
        }
        idx
    };

    let scan_string_end = |start: usize| -> Option<usize> {
        let mut j = start + 1;
        while j < len {
            match bytes[j] {
                b'\\' => j = j.checked_add(2)?,
                b'"' => return Some(j + 1),
                _ => j += 1,
            }
        }
        None
    };

    let scan_value_end = |start: usize| -> Option<usize> {
        let first = *bytes.get(start)?;
        if first == b'"' {
            return scan_string_end(start);
        }
        if first == b'{' || first == b'[' {
            let mut stack = vec![if first == b'{' { b'}' } else { b']' }];
            let mut j = start + 1;
            while j < len && !stack.is_empty() {
                match bytes[j] {
                    b'"' => {
                        j = scan_string_end(j)?;
                        continue;
                    }
                    b'{' => stack.push(b'}'),
                    b'[' => stack.push(b']'),
                    b'}' | b']' if stack.pop() != Some(bytes[j]) => {
                        return None;
                    }
                    _ => {}
                }
                j += 1;
            }
            return stack.is_empty().then_some(j);
        }
        let mut k = start;
        while k < len && !matches!(bytes[k], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
            k += 1;
        }
        (k > start).then_some(k)
    };

    let mut pos = skip_ws(0);
    if bytes.get(pos) != Some(&b'{') {
        return None;
    }
    pos = skip_ws(pos + 1);
    if bytes.get(pos) == Some(&b'}') {
        return None;
    }
    let mut matched = None;
    while pos < len {
        if bytes[pos] != b'"' {
            return None;
        }
        let key_end = scan_string_end(pos)?;
        let key: String = serde_json::from_str(&raw[pos..key_end]).ok()?;
        pos = skip_ws(key_end);
        if bytes.get(pos) != Some(&b':') {
            return None;
        }
        let val_start = skip_ws(pos + 1);
        let val_end = scan_value_end(val_start)?;
        if key == "payload" {
            matched = Some(&raw[val_start..val_end]);
        }
        pos = skip_ws(val_end);
        match bytes.get(pos).copied()? {
            b',' => pos = skip_ws(pos + 1),
            b'}' => return matched,
            _ => return None,
        }
    }
    None
}

#[test]
fn web_assets_crc32_utf8_verification_and_payload_slice_parity() {
    let html = web_assets::lookup("/").unwrap();
    assert!(!html.body.contains("<script>"));
    assert!(!html.body.contains("<style"));

    let js = web_assets::lookup("/assets/app.js").unwrap();
    for forbidden in ["innerHTML", "outerHTML", "insertAdjacentHTML"] {
        assert!(!js.body.contains(forbidden), "unexpected sink {forbidden}");
    }
    for required in [
        "crc32IeeeUtf8",
        "TextEncoder",
        "extractRawPayloadJson",
        "\"crc-mismatch\"",
        "socket.close()",
    ] {
        assert!(js.body.contains(required), "missing JS token {required}");
    }

    // 校验 CRC32 检查发生在更新 seenSeq / lastSeq 与 DOM 之前。
    let event_branch = js
        .body
        .split("else if (msg.type === \"event\")")
        .nth(1)
        .expect("missing event branch");
    let extract_idx = event_branch.find("extractRawPayloadJson").unwrap();
    let mismatch_idx = event_branch.find("\"crc-mismatch\"").unwrap();
    let close_idx = event_branch.find("socket.close()").unwrap();
    let seen_idx = event_branch.find("state.seenSeq[key] = true").unwrap();
    let cursor_idx = event_branch
        .find("updateCursor(msg.logEpoch, evSeq")
        .unwrap();
    assert!(extract_idx < seen_idx && mismatch_idx < seen_idx && close_idx < seen_idx);
    assert!(extract_idx < cursor_idx && mismatch_idx < cursor_idx && close_idx < cursor_idx);

    // 验证 ReplayEvent::to_ws_json 序列化后顶层 payload 原始 UTF-8 切片 CRC32 与服务端严格一致。
    let payloads = vec![
        json!({
            "text": "宣纸书案·远控测试 🪶 \"quoted\" \\\\ path",
            "nested": { "payload": "decoy\\\",}", "arr": [1, { "k": "你好" }] },
            "ok": true,
            "empty": null,
        }),
        json!("纯中文与引号 \"测试\"\\结尾"),
        json!([1, "二", { "三": false }, null]),
        json!(null),
        json!(true),
        json!(false),
        json!(42),
        json!(-3.5),
    ];

    for (idx, payload) in payloads.into_iter().enumerate() {
        let ev = crate::serve::protocol::ReplayEvent {
            seq: (idx + 1) as u64,
            kind: "assistant.\"payload\":trap".to_owned(),
            payload,
        };
        let ws_json = ev.to_ws_json("ep_crc_1");
        let serialized = serde_json::to_string(&ws_json).unwrap();
        let expected_crc = u32::try_from(ws_json["crc32"].as_u64().unwrap()).unwrap();
        let raw_payload = extract_raw_payload_json(&serialized)
            .expect("top-level payload slice should be extracted");
        assert!(
            verify_ws2_crc32(raw_payload.as_bytes(), expected_crc),
            "CRC32 mismatch for event seq={}",
            ev.seq
        );
        // 篡改一个字符后必须拒绝。
        let tampered = if let Some(rest) = raw_payload.strip_prefix('"') {
            format!("\"X{rest}")
        } else {
            format!("{raw_payload} ")
        };
        assert!(!verify_ws2_crc32(tampered.as_bytes(), expected_crc));
    }

    // 边界：仅嵌套存在 "payload" 必须返回 None；带空白与 Unicode 转义键名必须命中。
    let nested_only = r#"{"type":"event","meta":{"payload":{"x":1}},"crc32":0}"#;
    assert_eq!(extract_raw_payload_json(nested_only), None);
    let escaped_key = r#"{ "kind" : "\"payload\":decoy" , "pay\u006coad" : { "文" : "字" } }"#;
    assert_eq!(
        extract_raw_payload_json(escaped_key),
        Some(r#"{ "文" : "字" }"#)
    );
    let dup_key = r#"{"payload":1,"payload":{"a":"宣纸"}}"#;
    assert_eq!(extract_raw_payload_json(dup_key), Some(r#"{"a":"宣纸"}"#));
}

#[test]
fn try_run_manifest_succeeds_without_ambient_tokio_runtime() {
    // 回归校验：必须使用同步 `#[test]`（无外层 Tokio 运行时），验证 `try_run_code`
    // 在 `runtime.block_on` 内部调用 `Stop::listen()` 而不会在真实 CLI 入口 panic。
    let env = EnvSnapshot::default();
    let cwd = std::path::Path::new("/tmp/nibi-serve-try-run");
    let raw_args = ["serve".to_owned(), "manifest".to_owned()];
    assert_eq!(super::try_run_code(&raw_args, &env, cwd, None), Some(0));
}
