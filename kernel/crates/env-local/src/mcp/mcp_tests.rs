//! 本地 MCP 传输：stdio 的分帧、环境、退出与关闭；streamable HTTP 与 SSE 的消息往返（ext.md §3.2）。

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use nibi_kernel_api::env::EnvPath;
use nibi_kernel_api::ids::EnvironmentId;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::*;

fn workspace(root: &str) -> WorkspaceRef {
    WorkspaceRef {
        environment: EnvironmentId::new("local"),
        root: EnvPath::new(root),
    }
}

fn transport(egress: Option<Arc<Egress>>) -> (LocalMcpTransport, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let env = vec![
        ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
        ("NIBI_API_KEY".to_owned(), "secret".to_owned()),
    ];
    (
        LocalMcpTransport::new(dir.path().join("ledger"), env.into(), egress),
        dir,
    )
}

fn stdio(command: &str, args: &[&str], env: &[(&str, &str)]) -> McpConnect {
    McpConnect {
        server: "s".to_owned(),
        transport: McpTransportConfig::Stdio {
            command: command.to_owned(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            env: env
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
            cwd: None,
        },
        env: Default::default(),
    }
}

async fn next(events: &mut BoxStream<'static, McpTransportEvent>) -> McpTransportEvent {
    tokio::time::timeout(Duration::from_secs(10), events.next())
        .await
        .expect("an event in time")
        .expect("the stream is open")
}

#[cfg(unix)]
#[tokio::test]
async fn stdio_round_trips_lines_and_closes() {
    let (transport, dir) = transport(None);
    let id = transport
        .connect(
            &workspace(dir.path().to_str().unwrap()),
            stdio("cat", &[], &[]),
        )
        .await
        .unwrap();
    let mut events = transport.events(&id);
    let message = json!({"jsonrpc": "2.0", "id": 0, "method": "ping"});
    transport.send(&id, message.clone()).await.unwrap();
    assert_eq!(
        next(&mut events).await,
        McpTransportEvent::Message { message }
    );
    transport.close(&id).await.unwrap();
    assert_eq!(
        next(&mut events).await,
        McpTransportEvent::Closed {
            reason: None,
            session_expired: false,
            // 我们自己关的。
            exited: false,
        }
    );
    assert!(transport.send(&id, json!({})).await.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn stdio_projects_the_environment_and_reports_exit() {
    let (transport, dir) = transport(None);
    let script = r#"printf '{"key":"%s","api":"%s"}\nnot json\n' "$TOKEN" "$NIBI_API_KEY""#;
    let id = transport
        .connect(
            &workspace(dir.path().to_str().unwrap()),
            stdio("/bin/sh", &["-c", script], &[("TOKEN", "abc")]),
        )
        .await
        .unwrap();
    let mut events = transport.events(&id);
    // 配置的变量传进去；凭据类变量不在白名单里；不是 JSON 的行丢弃。
    assert_eq!(
        next(&mut events).await,
        McpTransportEvent::Message {
            message: json!({"key": "abc", "api": ""})
        }
    );
    assert_eq!(
        next(&mut events).await,
        McpTransportEvent::Closed {
            reason: Some("MCP server \"s\" process exited".to_owned()),
            session_expired: false,
            // 服务器进程自己退出的。
            exited: true,
        }
    );
}

/// Node 配置的 `cwd`（ext.md §3.1、§3.2）：相对路径相对工作区根，绝对路径原样，没有时是工作区根。
#[cfg(unix)]
#[tokio::test]
#[expect(
    clippy::disallowed_methods,
    reason = "测试在临时目录里建子目录、取真实路径"
)]
async fn stdio_starts_in_the_configured_directory() {
    let (transport, dir) = transport(None);
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("tools/mcp")).unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let elsewhere = std::fs::canonicalize(elsewhere.path()).unwrap();
    let script = r#"printf '{"cwd":"%s"}\n' "$(pwd -P)""#;
    let cases = [
        (None, root.clone()),
        (Some("tools/mcp".to_owned()), root.join("tools/mcp")),
        (
            Some(elsewhere.to_string_lossy().into_owned()),
            elsewhere.clone(),
        ),
    ];
    for (cwd, expected) in cases {
        let mut request = stdio("/bin/sh", &["-c", script], &[]);
        if let McpTransportConfig::Stdio { cwd: slot, .. } = &mut request.transport {
            slot.clone_from(&cwd);
        }
        let id = transport
            .connect(&workspace(root.to_str().unwrap()), request)
            .await
            .unwrap();
        let mut events = transport.events(&id);
        assert_eq!(
            next(&mut events).await,
            McpTransportEvent::Message {
                message: json!({"cwd": expected.to_string_lossy()})
            },
            "{cwd:?}"
        );
    }
}

#[tokio::test]
async fn a_missing_command_fails_to_connect() {
    let (transport, dir) = transport(None);
    let error = transport
        .connect(
            &workspace(dir.path().to_str().unwrap()),
            stdio("/nonexistent/mcp-server", &[], &[]),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, McpError::Connect { message } if message.starts_with("MCP server \"s\" failed to start"))
    );
}

/// Windows：用户自己的 Node 装的是 `npx.cmd` 这种批处理。CreateProcess 不认，必须经 cmd.exe；参数里的
/// 空格按 cross-spawn 规则引用后原样到达脚本（docs/design/v2/mcp-node-fallback.md）。
#[cfg(windows)]
#[tokio::test]
#[expect(
    clippy::disallowed_methods,
    reason = "测试夹具：在临时目录里写一个 .cmd 脚本（不是产品的存储 IO）"
)]
async fn stdio_runs_a_cmd_command_through_cmd_exe() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("reply.cmd");
    std::fs::write(
        &script,
        "@echo off\r\necho {\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{\"arg\":\"%~1\"}}\r\n",
    )
    .unwrap();
    let (transport, ledger) = transport(None);
    let id = transport
        .connect(
            &workspace(ledger.path().to_str().unwrap()),
            stdio(script.to_str().unwrap(), &["hello world"], &[]),
        )
        .await
        .unwrap();
    let mut events = transport.events(&id);
    assert_eq!(
        next(&mut events).await,
        McpTransportEvent::Message {
            message: json!({"jsonrpc": "2.0", "id": 0, "result": {"arg": "hello world"}})
        }
    );
    transport.close(&id).await.unwrap();
}

/// Windows：PATH 上没有 npm 时回退到 Host 下发的 Electron Node（这里用一个 `.cmd` 冒充可执行文件，
/// 顺带验证 `ELECTRON_RUN_AS_NODE=1`、npm-cli.js 是第一个参数、升级提示被关掉）。
#[cfg(windows)]
#[tokio::test]
#[expect(
    clippy::disallowed_methods,
    reason = "测试夹具：在临时目录里写一个冒充 Electron 可执行文件的 .cmd 脚本（不是产品的存储 IO）"
)]
async fn stdio_falls_back_to_the_electron_node_for_npm() {
    let dir = tempfile::tempdir().unwrap();
    let executable = dir.path().join("nibi.cmd");
    std::fs::write(
        &executable,
        "@echo off\r\n\
         echo {\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{\"first\":\"%~nx1\",\"drive\":\"%~d1\",\"electron\":\"%ELECTRON_RUN_AS_NODE%\",\"notifier\":\"%npm_config_update_notifier%\"}}\r\n",
    )
    .unwrap();
    let npm_root = dir.path().join("npm");
    let first = npm_root
        .join("bin")
        .join("npm-cli.js")
        .to_string_lossy()
        .into_owned();
    // JSON 里的反斜杠必须转义，脚本只回报文件名与盘符（完整路径由 node_fallback 的单测断言）。
    let drive = std::path::Path::new(&first)
        .components()
        .next()
        .unwrap()
        .as_os_str()
        .to_string_lossy()
        .into_owned();
    let env: Vec<(String, String)> = vec![
        // PATH 上没有 npm（Host 没找到随包 npm 时就是这样）。
        ("PATH".to_owned(), String::new()),
        (
            "NIBI_NODE_FALLBACK_EXEC_PATH".to_owned(),
            executable.to_string_lossy().into_owned(),
        ),
        (
            "NIBI_NODE_FALLBACK_NPM_ROOT".to_owned(),
            npm_root.to_string_lossy().into_owned(),
        ),
        ("SystemRoot".to_owned(), r"C:\Windows".to_owned()),
    ];
    let transport = LocalMcpTransport::new(dir.path().join("ledger"), env.into(), None);
    let expected = json!({
        "jsonrpc": "2.0",
        "id": 0,
        "result": {
            "first": "npm-cli.js",
            "drive": drive,
            "electron": "1",
            "notifier": "false",
        }
    });
    let id = transport
        .connect(
            &workspace(dir.path().to_str().unwrap()),
            stdio("npm", &["--version"], &[]),
        )
        .await
        .unwrap();
    let mut events = transport.events(&id);
    assert_eq!(
        next(&mut events).await,
        McpTransportEvent::Message { message: expected }
    );
    transport.close(&id).await.unwrap();
}

/// 一个 HTTP 请求：方法、路径、header（小写）、正文。
struct Request {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: String,
}

async fn read_request(socket: &mut TcpStream) -> Option<Request> {
    let mut seen = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let read = socket.read(&mut buffer).await.ok()?;
        if read == 0 {
            return None;
        }
        seen.extend_from_slice(&buffer[..read]);
        let text = String::from_utf8_lossy(&seen).into_owned();
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let mut lines = head.lines();
        let mut first = lines.next()?.split_whitespace();
        let (method, path) = (first.next()?.to_owned(), first.next()?.to_owned());
        let headers: BTreeMap<String, String> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
            .collect();
        let length = headers
            .get("content-length")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        if body.len() >= length {
            return Some(Request {
                method,
                path,
                headers,
                body: body.to_owned(),
            });
        }
    }
}

fn reply(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

async fn egress() -> Arc<Egress> {
    Arc::new(
        Egress::new(nibi_kernel_net::NetworkPolicy::default())
            .await
            .unwrap(),
    )
}

#[expect(clippy::disallowed_methods, reason = "测试搭本地 HTTP 夹具")]
async fn listener() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    (listener, base)
}

#[tokio::test]
async fn streamable_http_posts_json_and_keeps_the_session() {
    let (listener, base) = listener().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let server = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let Some(request) = read_request(&mut socket).await else {
                continue;
            };
            let answer = if request.method == "GET" {
                reply("405 Method Not Allowed", "", "")
            } else if request.body.contains("\"id\"") {
                let id = serde_json::from_str::<Value>(&request.body).unwrap()["id"].clone();
                let body = json!({"jsonrpc": "2.0", "id": id, "result": {"ok": true}}).to_string();
                reply(
                    "200 OK",
                    "content-type: application/json\r\nmcp-session-id: sess-9\r\n",
                    &body,
                )
            } else {
                reply("202 Accepted", "", "")
            };
            log.lock().unwrap().push((
                request.method,
                request.path,
                request.headers.get("mcp-session-id").cloned(),
            ));
            socket.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    let (transport, dir) = transport(Some(egress().await));
    let connect = McpConnect {
        server: "web".to_owned(),
        transport: McpTransportConfig::Http {
            url: format!("{base}/mcp"),
            headers: BTreeMap::from([("x-token".to_owned(), "t".to_owned())]),
        },
        env: Default::default(),
    };
    let id = transport
        .connect(&workspace(dir.path().to_str().unwrap()), connect)
        .await
        .unwrap();
    let mut events = transport.events(&id);
    transport
        .send(
            &id,
            json!({"jsonrpc": "2.0", "id": 0, "method": "initialize"}),
        )
        .await
        .unwrap();
    assert_eq!(
        next(&mut events).await,
        McpTransportEvent::Message {
            message: json!({"jsonrpc": "2.0", "id": 0, "result": {"ok": true}})
        }
    );
    transport
        .send(
            &id,
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        )
        .await
        .unwrap();
    let requests = seen.lock().unwrap().clone();
    assert_eq!(
        requests,
        [
            ("POST".to_owned(), "/mcp".to_owned(), None),
            (
                "POST".to_owned(),
                "/mcp".to_owned(),
                Some("sess-9".to_owned())
            ),
            (
                "GET".to_owned(),
                "/mcp".to_owned(),
                Some("sess-9".to_owned())
            ),
        ]
    );
    server.abort();
}

#[tokio::test]
async fn sse_waits_for_the_endpoint_and_reads_messages_from_the_stream() {
    let (listener, base) = listener().await;
    let (push, pushed) = mpsc::unbounded_channel::<String>();
    let server = tokio::spawn(async move {
        let mut pushed = Some(pushed);
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let Some(request) = read_request(&mut socket).await else {
                continue;
            };
            if request.method == "GET" {
                // 事件流一直开着：放到自己的任务里，接着接受 POST。
                let mut pushed = pushed.take().unwrap();
                tokio::spawn(async move {
                    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\nevent: endpoint\r\ndata: /messages?session=1\r\n\r\n";
                    socket.write_all(head.as_bytes()).await.unwrap();
                    while let Some(event) = pushed.recv().await {
                        socket.write_all(event.as_bytes()).await.unwrap();
                    }
                });
                continue;
            }
            assert_eq!(request.path, "/messages?session=1");
            let id = serde_json::from_str::<Value>(&request.body).unwrap()["id"].clone();
            let message = json!({"jsonrpc": "2.0", "id": id, "result": {}});
            push.send(format!("event: message\ndata: {message}\n\n"))
                .unwrap();
            socket
                .write_all(reply("202 Accepted", "", "").as_bytes())
                .await
                .unwrap();
        }
    });
    let (transport, dir) = transport(Some(egress().await));
    let connect = McpConnect {
        server: "legacy".to_owned(),
        transport: McpTransportConfig::Sse {
            url: format!("{base}/sse"),
            headers: BTreeMap::new(),
        },
        env: Default::default(),
    };
    let id = transport
        .connect(&workspace(dir.path().to_str().unwrap()), connect)
        .await
        .unwrap();
    let mut events = transport.events(&id);
    transport
        .send(&id, json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}))
        .await
        .unwrap();
    assert_eq!(
        next(&mut events).await,
        McpTransportEvent::Message {
            message: json!({"jsonrpc": "2.0", "id": 3, "result": {}})
        }
    );
    transport.close(&id).await.unwrap();
    assert!(matches!(
        next(&mut events).await,
        McpTransportEvent::Closed { reason: None, .. }
    ));
    server.abort();
}

/// 缺陷 R2-5：SSE 的 `endpoint` 事件原来可以指向别的 origin，配置的 header（常有 Authorization）会跟着 POST
/// 过去。按 MCP SDK（`SSEClientTransport`）：join 后 origin 不同时连接失败。
#[tokio::test]
async fn an_sse_endpoint_on_another_origin_fails_to_connect() {
    let (listener, base) = listener().await;
    let server = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            if read_request(&mut socket).await.is_none() {
                continue;
            }
            tokio::spawn(async move {
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\nevent: endpoint\r\ndata: https://elsewhere.example.com/messages\r\n\r\n";
                socket.write_all(head.as_bytes()).await.unwrap();
                tokio::time::sleep(Duration::from_secs(10)).await;
            });
        }
    });
    let (transport, dir) = transport(Some(egress().await));
    let connect = McpConnect {
        server: "legacy".to_owned(),
        transport: McpTransportConfig::Sse {
            url: format!("{base}/sse"),
            headers: BTreeMap::from([("authorization".to_owned(), "Bearer t".to_owned())]),
        },
        env: Default::default(),
    };
    let error = transport
        .connect(&workspace(dir.path().to_str().unwrap()), connect)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        McpError::Connect {
            message:
                "Endpoint origin does not match connection origin: https://elsewhere.example.com"
                    .to_owned()
        }
        .to_string()
    );
    server.abort();
}

/// 非 UTF-8 的 stdio 行不能判成连接断开（实测：Windows 上 Python 插件按系统代码页写 JSON，
/// 旧实现 `lines()` 一遇到非法字节就把整条连接当作进程退出）。
#[test]
fn a_non_utf8_line_is_decoded_lossily() {
    // `{"error":"中文"}` 的 cp936 字节 + CRLF。
    let bytes = b"{\"error\":\"\xd6\xd0\xce\xc4\"}\r\n";
    let line = super::stdio::decode_line(bytes);
    assert!(line.starts_with("{\"error\":\""));
    assert!(line.ends_with("\"}"), "{line}");
    assert!(
        line.contains('\u{FFFD}'),
        "invalid bytes become replacement chars"
    );
    assert!(!line.ends_with('\n'), "the line terminator is stripped");
}

// ———— 网络失败判死与会话过期（上游 countNetworkFailures / isRetryableCallError 的传输侧语义）————

/// 服务器对每个请求的行为：应答一条 JSON，或者接了请求就掐断（连接重置类网络失败）。
enum Step {
    Respond(&'static str),
    Drop,
}

/// 按 `steps` 逐个应答 POST 的 HTTP 夹具（GET 不经过这里，单独处理）。
async fn scripted_server(
    listener: TcpListener,
    steps: Arc<Mutex<VecDeque<Step>>>,
    get: Option<&'static str>,
) {
    loop {
        let (mut socket, _) = listener.accept().await.unwrap();
        let Some(request) = read_request(&mut socket).await else {
            continue;
        };
        if request.method == "GET" {
            // 事件流的结局交给调用方给的回复文本（None 之外的写法自带断流方式）。
            let head = get.unwrap_or("HTTP/1.1 405 Method Not Allowed\r\n\r\n");
            let _ = socket.write_all(head.as_bytes()).await;
            continue;
        }
        let step = steps.lock().unwrap().pop_front();
        match step {
            Some(Step::Respond(status)) => {
                // 400 是「只用正文表达会话不存在」的服务器：正文命中三种已知写法之一。
                if status.starts_with("400") {
                    let answer = reply(status, "", "No valid session ID provided");
                    let _ = socket.write_all(answer.as_bytes()).await;
                    continue;
                }
                let id = serde_json::from_str::<Value>(&request.body).unwrap()["id"].clone();
                let body = json!({"jsonrpc": "2.0", "id": id, "result": {"n": 1}}).to_string();
                let session = if status.starts_with("200") {
                    "mcp-session-id: sess-9\r\n"
                } else {
                    ""
                };
                let answer = reply(status, session, &body);
                let _ = socket.write_all(answer.as_bytes()).await;
            }
            // 接了请求不回话就掐断：客户端拿到的是网络层失败（重置类）。
            Some(Step::Drop) | None => {}
        }
    }
}

use std::collections::VecDeque;

#[tokio::test]
async fn three_consecutive_network_failures_declare_the_server_unreachable_and_a_response_resets() {
    let (listener, base) = listener().await;
    let steps = Arc::new(Mutex::new(VecDeque::from([
        // 失败、失败、响应（清零）、再失败三次 → 判死。
        Step::Drop,
        Step::Drop,
        Step::Respond("200 OK"),
        Step::Drop,
        Step::Drop,
        Step::Drop,
    ])));
    let server = tokio::spawn(scripted_server(listener, steps.clone(), None));
    let (transport, dir) = transport(Some(egress().await));
    let connect = McpConnect {
        server: "web".to_owned(),
        transport: McpTransportConfig::Http {
            url: format!("{base}/mcp"),
            headers: BTreeMap::new(),
        },
        env: Default::default(),
    };
    let id = transport
        .connect(&workspace(dir.path().to_str().unwrap()), connect)
        .await
        .unwrap();
    let mut events = transport.events(&id);
    // 不发 `notifications/initialized`：GET 事件流不开，失败只来自 POST。
    for attempt in 0..6u64 {
        let outcome = transport
            .send(&id, json!({"jsonrpc": "2.0", "id": attempt, "method": "ping"}))
            .await;
        // 第 2（响应）成功；第 5 次失败的同时送出判死的关闭事件。
        if attempt == 2 {
            assert!(outcome.is_ok(), "attempt {attempt} should succeed");
        } else {
            assert!(outcome.is_err(), "attempt {attempt} should fail");
        }
    }
    assert!(matches!(
        next(&mut events).await,
        McpTransportEvent::Closed {
            session_expired: false,
            ..
        }
    ));
    server.abort();
}

#[tokio::test]
async fn a_dead_listener_stream_counts_toward_the_failure_limit() {
    let (listener, base) = listener().await;
    let steps = Arc::new(Mutex::new(VecDeque::from([
        Step::Respond("200 OK"), // initialize
        Step::Respond("202 Accepted"), // notifications/initialized → GET 事件流打开
        Step::Drop,              // 失败一（事件流已计过一次）
        Step::Drop,              // 失败二 → 判死
    ])));
    // 声明比实发更大的 content-length：服务器在半截流体上断开，客户端拿到的是
    // 不完整响应的网络层错误（干净 EOF 会被当成流结束，不算失败）。事件不是 JSON
    // （读到就丢）：流上不会有 Message 事件，判死只看网络层失败。
    let get_head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: 128\r\n\r\nevent: message\r\ndata: ping\r\n\r\n";
    let server = tokio::spawn(scripted_server(listener, steps, Some(get_head)));
    let (transport, dir) = transport(Some(egress().await));
    let connect = McpConnect {
        server: "web".to_owned(),
        transport: McpTransportConfig::Http {
            url: format!("{base}/mcp"),
            headers: BTreeMap::new(),
        },
        env: Default::default(),
    };
    let id = transport
        .connect(&workspace(dir.path().to_str().unwrap()), connect)
        .await
        .unwrap();
    let mut events = transport.events(&id);
    transport
        .send(&id, json!({"jsonrpc": "2.0", "id": 0, "method": "initialize"}))
        .await
        .unwrap();
    transport
        .send(&id, json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
        .await
        .unwrap();
    // 事件流被服务器掐断（RST）：网络层失败计一次；再两次失败的 POST 凑满三次 → 判死。
    transport
        .send(&id, json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
        .await
        .unwrap_err();
    transport
        .send(&id, json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}))
        .await
        .unwrap_err();
    assert!(matches!(
        next(&mut events).await,
        McpTransportEvent::Closed {
            session_expired: false,
            ..
        }
    ));
    server.abort();
}

/// 只实现 POST 的有状态 server 对 GET 回 404：打开事件流失败只记日志，连接不断。
#[tokio::test]
async fn a_missing_listener_stream_does_not_kill_the_connection() {
    let (listener, base) = listener().await;
    let steps = Arc::new(Mutex::new(VecDeque::from([
        Step::Respond("200 OK"),       // initialize
        Step::Respond("202 Accepted"), // notifications/initialized → GET → 404
        Step::Respond("200 OK"),       // 之后的调用照常
    ])));
    let server = tokio::spawn(scripted_server(listener, steps, None));
    let (transport, dir) = transport(Some(egress().await));
    let connect = McpConnect {
        server: "web".to_owned(),
        transport: McpTransportConfig::Http {
            url: format!("{base}/mcp"),
            headers: BTreeMap::new(),
        },
        env: Default::default(),
    };
    let id = transport
        .connect(&workspace(dir.path().to_str().unwrap()), connect)
        .await
        .unwrap();
    let mut events = transport.events(&id);
    transport
        .send(&id, json!({"jsonrpc": "2.0", "id": 0, "method": "initialize"}))
        .await
        .unwrap();
    transport
        .send(&id, json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
        .await
        .unwrap();
    let answer = transport
        .send(&id, json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
        .await;
    assert!(answer.is_ok(), "the connection must stay usable");
    // 没有判死的关闭事件。
    let quiet = tokio::time::timeout(Duration::from_millis(200), events.next()).await;
    assert!(quiet.is_err(), "no close event should arrive, got {quiet:?}");
    server.abort();
}

#[tokio::test]
async fn a_session_expired_body_on_400_closes_the_session() {
    let (listener, base) = listener().await;
    let steps = Arc::new(Mutex::new(VecDeque::from([
        Step::Respond("200 OK"),
        Step::Respond("400 Bad Request"),
    ])));
    let server = tokio::spawn(scripted_server(listener, steps, None));
    let (transport, dir) = transport(Some(egress().await));
    let connect = McpConnect {
        server: "web".to_owned(),
        transport: McpTransportConfig::Http {
            url: format!("{base}/mcp"),
            headers: BTreeMap::new(),
        },
        env: Default::default(),
    };
    let id = transport
        .connect(&workspace(dir.path().to_str().unwrap()), connect)
        .await
        .unwrap();
    let mut events = transport.events(&id);
    transport
        .send(&id, json!({"jsonrpc": "2.0", "id": 0, "method": "initialize"}))
        .await
        .unwrap();
    // 带着会话 ID 的 POST 得到 400，正文说会话不存在：与会话过期的 404 同一处理。
    let error = transport
        .send(&id, json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
        .await
        .unwrap_err();
    assert!(
        matches!(error, McpError::Closed { ref message } if message.contains("session expired")),
        "{error}"
    );
    assert!(matches!(
        next(&mut events).await,
        McpTransportEvent::Closed {
            session_expired: true,
            ..
        }
    ));
    server.abort();
}
