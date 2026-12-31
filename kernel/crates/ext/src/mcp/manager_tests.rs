//! 连接管理：握手、工具快照、调用、instructions、list_changed、失败与重连（ext.md §3.3–§3.6）。

use std::sync::Arc;

use nibi_kernel_api::message::ToolResultContent;
use nibi_kernel_api::permission::PermissionMode;
use nibi_kernel_api::testing::MemoryEnvironment;
use nibi_kernel_api::tool::ToolOutput;
use nibi_kernel_base::TaskScope;
use serde_json::json;
use tokio::sync::mpsc;

use super::*;
use crate::mcp::McpScope;
use crate::test_support::{FakeMcp, facts, server, tool_context, workspace};

fn config(name: &str, remote: bool) -> McpServer {
    McpServer {
        name: name.to_owned(),
        scope: McpScope::Project,
        transport: if remote {
            McpTransportConfig::Http {
                url: "https://mcp.example.com/mcp".to_owned(),
                headers: Default::default(),
            }
        } else {
            McpTransportConfig::Stdio {
                command: "node".to_owned(),
                args: Vec::new(),
                env: Default::default(),
                cwd: None,
            }
        },
        options: Default::default(),
        machine: None,
        oauth: None,
        protocol: Default::default(),
    }
}

fn files_server() -> Arc<crate::test_support::Handler> {
    server(
        json!({"tools": {}, "resources": {}}),
        Some("Use the files tools for files."),
        |method, params| match method {
            "tools/list" => Some(Ok(json!({"tools": [
                {"name": "read", "description": "Read a file", "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}}}, "annotations": {"readOnlyHint": true}},
                {"name": "fail", "inputSchema": {"type": "object"}, "_meta": {"zcode/alwaysLoad": true}}
            ]}))),
            "tools/call" if params["name"] == "read" => Some(Ok(
                json!({"content": [{"type": "text", "text": format!("read {}", params["arguments"]["path"].as_str().unwrap_or_default())}]}),
            )),
            "tools/call" => Some(Ok(
                json!({"isError": true, "content": [{"type": "text", "text": "it failed"}]}),
            )),
            "resources/list" => Some(Ok(
                json!({"resources": [{"uri": "file:///a", "name": "a"}]}),
            )),
            "resources/read" => Some(Ok(
                json!({"contents": [{"uri": "file:///a", "mimeType": "text/plain", "text": "A"}]}),
            )),
            _ => None,
        },
    )
}

fn manager(fake: Arc<FakeMcp>, scope: &TaskScope) -> McpManager {
    McpManager::new(
        fake,
        scope.spawner(),
        McpSettings::default(),
        crate::clock_tests::TokioClock::new(),
    )
}

fn text(output: &ToolOutput) -> String {
    output
        .content
        .iter()
        .map(|item| match item {
            ToolResultContent::Text { text } => text.clone(),
            ToolResultContent::Image { .. } => "<image>".to_owned(),
            other => format!("{other:?}"),
        })
        .collect()
}

#[tokio::test]
async fn connects_lists_and_calls_tools() {
    let fake = Arc::new(
        FakeMcp::default()
            .with("files", files_server())
            .refusing("broken"),
    );
    let scope = TaskScope::root("test", |_| {});
    let manager = manager(fake.clone(), &scope);
    manager.start(
        workspace(),
        vec![config("files", false), config("broken", false)],
    );
    manager.wait_ready().await;
    assert_eq!(
        manager.status(),
        [
            (
                "broken".to_owned(),
                McpStatus::Failed {
                    reason: "spawn failed".to_owned(),
                    kind: nibi_kernel_api::mcp_status::McpFailureKind::ProcessStartFailed,
                }
            ),
            ("files".to_owned(), McpStatus::Connected),
        ]
    );
    // `/mcp` 的快照（tui-display.md §3.4）：失败原因与已连接服务器的工具数。
    let infos = manager.server_infos();
    assert_eq!(
        infos[0].state,
        nibi_kernel_api::manage::McpServerState::Failed
    );
    assert_eq!(infos[0].reason.as_deref(), Some("spawn failed"));
    assert_eq!(
        infos[1].state,
        nibi_kernel_api::manage::McpServerState::Connected
    );
    // 服务器自己的两个工具；三个资源工具是公共的，不算在某个服务器上。
    assert_eq!(infos[1].tools, 2);
    let names: Vec<String> = manager
        .tools()
        .iter()
        .map(|tool| tool.name().to_owned())
        .collect();
    assert_eq!(
        names,
        [
            "ListMcpResourcesTool",
            "ReadMcpResourceDirTool",
            "ReadMcpResourceTool",
            "mcp__files__fail",
            "mcp__files__read"
        ]
    );
    let read = manager.find("mcp__files__read").unwrap();
    assert!(read.is_read_only(&json!({})));
    assert_eq!(read.mcp_info().unwrap().tool, "read");
    assert!(
        manager
            .find("mcp__files__fail")
            .unwrap()
            .mcp_info()
            .unwrap()
            .always_load
    );
    // 握手：`auto` 先探 `server/discover`（这个服务器回 -32601），再 initialize + initialized。
    let methods: Vec<String> = fake
        .received()
        .iter()
        .filter_map(|(_, message)| message["method"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(
        methods[..4],
        [
            "server/discover",
            "initialize",
            "notifications/initialized",
            "tools/list"
        ]
    );
    let context = tool_context(
        Arc::new(MemoryEnvironment::new(facts())),
        PermissionMode::Default,
    );
    let (progress, _ignored) = mpsc::channel(4);
    let output = read
        .call(json!({"path": "a.txt"}), context.clone(), progress.clone())
        .await
        .unwrap();
    assert_eq!(text(&output), "read a.txt");
    let call = fake
        .received()
        .into_iter()
        .find(|(_, message)| message["method"] == "tools/call")
        .unwrap();
    // `_meta`：本工程的 tool_use ID + request-context（平铺键与
    // `dev.nibi.ext/request-context` 嵌套副本各一份）。缺 session_id 时 Browser Use 会拒绝调用。
    let request_context = json!({
        "session_id": "sess_1",
        "turn_id": "run_1",
        "runtime_scope": "main",
        "workspace_path": crate::test_support::CWD,
        "workspace_key": crate::test_support::CWD,
    });
    let mut expected_meta = serde_json::Map::new();
    expected_meta.insert("nibi/toolUseId".to_owned(), json!("toolu_1"));
    for (key, value) in request_context.as_object().unwrap() {
        expected_meta.insert(key.clone(), value.clone());
    }
    expected_meta.insert("dev.nibi.ext/request-context".to_owned(), request_context);
    assert_eq!(
        call.1["params"]["_meta"],
        serde_json::Value::Object(expected_meta)
    );
    // 服务器报告的错误：原文、标记为错误。
    let failed = manager
        .find("mcp__files__fail")
        .unwrap()
        .call(json!({}), context.clone(), progress.clone())
        .await
        .unwrap();
    assert!(failed.is_error);
    assert_eq!(text(&failed), "it failed");
    // 资源对象的键按 SDK schema 的顺序（M1：name 在 uri 前）。
    let listed = manager
        .find("ListMcpResourcesTool")
        .unwrap()
        .call(json!({}), context.clone(), progress.clone())
        .await
        .unwrap();
    assert_eq!(
        text(&listed),
        r#"[{"name":"a","uri":"file:///a","server":"files"}]"#
    );
    let resource = manager
        .find("ReadMcpResourceTool")
        .unwrap()
        .call(
            json!({"server": "files", "uri": "file:///a"}),
            context,
            progress,
        )
        .await
        .unwrap();
    assert_eq!(
        text(&resource),
        r#"{"contents":[{"uri":"file:///a","mimeType":"text/plain","text":"A"}]}"#
    );
    assert_eq!(
        manager.instructions(),
        [ListingEntry {
            name: "files".to_owned(),
            line: "## files\nUse the files tools for files.".to_owned(),
        }]
    );
}

#[tokio::test]
async fn list_changed_refreshes_and_stdio_closing_fails() {
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = count.clone();
    let fake = Arc::new(FakeMcp::default().with(
        "dyn",
        server(
            json!({"tools": {"listChanged": true}}),
            None,
            move |method, _| match method {
                "tools/list" => {
                    let n = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let tools: Vec<_> = (0..=n)
                        .map(
                            |i| json!({"name": format!("t{i}"), "inputSchema": {"type": "object"}}),
                        )
                        .collect();
                    Some(Ok(json!({"tools": tools})))
                }
                _ => None,
            },
        ),
    ));
    let scope = TaskScope::root("test", |_| {});
    let manager = manager(fake.clone(), &scope);
    manager.start(workspace(), vec![config("dyn", false)]);
    manager.wait_ready().await;
    assert_eq!(manager.tools().len(), 1);
    let mut changes = manager.0.changed.subscribe();
    fake.push(
        "dyn",
        json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}),
    );
    while manager.tools().len() != 2 {
        changes.changed().await.unwrap();
    }
    fake.drop_server("dyn", false);
    while manager.status()[0].1 == McpStatus::Connected
        || manager.status()[0].1 == McpStatus::Pending
    {
        changes.changed().await.unwrap();
    }
    assert!(matches!(&manager.status()[0].1, McpStatus::Failed { reason, .. } if reason == "gone"));
    assert!(manager.tools().is_empty());
}

#[tokio::test]
async fn remote_servers_reconnect_after_closing() {
    let fake = Arc::new(FakeMcp::default().with("web", files_server()));
    let scope = TaskScope::root("test", |_| {});
    let manager = manager(fake.clone(), &scope);
    manager.start(workspace(), vec![config("web", true)]);
    manager.wait_ready().await;
    let first = manager.0.client("web").unwrap();
    fake.drop_server("web", true);
    let mut changes = manager.0.changed.subscribe();
    loop {
        if let Some(client) = manager.0.client("web")
            && !Arc::ptr_eq(&client, &first)
        {
            break;
        }
        changes.changed().await.unwrap();
    }
    assert_eq!(manager.status()[0].1, McpStatus::Connected);
    let initializes = fake
        .received()
        .iter()
        .filter(|(_, message)| message["method"] == "initialize")
        .count();
    assert_eq!(initializes, 2);
}

/// 延迟加载（ext.md §3.4、§3.7，tools-more.md §3.1）：MCP 工具除 `alwaysLoad`（工具的 `_meta` 标记，ext.md
/// D35，两个键见 `tool_tests.rs`）外都延迟，资源工具按 `shouldDefer` 延迟并带 `searchHint` 与旧名。
#[tokio::test]
async fn mcp_tools_are_deferred_unless_always_load() {
    use nibi_kernel_api::tool_search::is_deferred;
    let fake = Arc::new(FakeMcp::default().with("files", files_server()));
    let scope = TaskScope::root("test", |_| {});
    let manager = manager(fake, &scope);
    manager.start(workspace(), vec![config("files", false)]);
    manager.wait_ready().await;
    let deferred = |name: &str| is_deferred(manager.find(name).unwrap().as_ref());
    assert!(manager.find("mcp__files__read").unwrap().is_mcp());
    assert!(deferred("mcp__files__read"));
    assert!(manager.find("mcp__files__fail").unwrap().always_load());
    assert!(!deferred("mcp__files__fail"));
    for (name, alias, hint) in [
        (
            "ListMcpResourcesTool",
            "ListMcpResources",
            "list resources from connected MCP servers",
        ),
        (
            "ReadMcpResourceTool",
            "ReadMcpResource",
            "read a specific MCP resource by URI",
        ),
        (
            "ReadMcpResourceDirTool",
            "ReadMcpResourceDir",
            "list the children of an MCP directory resource",
        ),
    ] {
        let tool = manager.find(name).unwrap();
        assert!(!tool.is_mcp(), "{name}");
        assert!(deferred(name), "{name}");
        assert_eq!(tool.search_hint(), Some(hint));
        assert_eq!(tool.aliases(), [alias]);
    }
}

/// Node 配置的按服务器选项（ext.md §3.1）：`timeoutMs` 替换这个服务器的连接与工具调用期限，`alwaysLoad`
/// 让这个服务器的工具都不延迟；别的服务器仍用缺省值。
#[tokio::test]
async fn node_options_apply_per_server() {
    let silent = server(json!({}), None, |_, _| None);
    let silent: Arc<crate::test_support::Handler> = Arc::new(
        move |method: &str, params: &serde_json::Value| match method {
            // 不回 initialize：连接超时。
            "initialize" => None,
            other => silent(other, params),
        },
    );
    let hanging = server(json!({"tools": {}}), None, |method, _| match method {
        "tools/list" => Some(Ok(
            json!({"tools": [{"name": "wait", "inputSchema": {"type": "object"}}]}),
        )),
        // 不回 tools/call：调用超时。
        _ => None,
    });
    let fake = Arc::new(
        FakeMcp::default()
            .with("silent", silent)
            .with("hanging", hanging)
            .with("files", files_server()),
    );
    let scope = TaskScope::root("test", |_| {});
    let manager = manager(fake, &scope);
    let with = |name: &str, timeout_ms: Option<u64>, always_load: bool| McpServer {
        options: McpServerOptions {
            timeout_ms,
            always_load,
        },
        machine: None,
        oauth: None,
        protocol: Default::default(),
        ..config(name, false)
    };
    manager.start(
        workspace(),
        vec![
            with("silent", Some(50), false),
            with("hanging", Some(1_000), false),
            with("files", None, true),
        ],
    );
    manager.wait_ready().await;
    let status = manager.status();
    assert!(
        status.contains(&(
            "silent".to_owned(),
            McpStatus::Failed {
                reason: "MCP server \"silent\" connection timed out after 50ms".to_owned(),
                kind: nibi_kernel_api::mcp_status::McpFailureKind::ConnectionTimeout,
            }
        )),
        "{status:?}"
    );
    // `alwaysLoad`：没有 `_meta` 的工具也不延迟。
    let read = manager.find("mcp__files__read").unwrap();
    assert!(read.mcp_info().unwrap().always_load);
    let context = tool_context(
        Arc::new(MemoryEnvironment::new(facts())),
        PermissionMode::Default,
    );
    let (progress, _ignored) = mpsc::channel(4);
    let error = manager
        .find("mcp__hanging__wait")
        .unwrap()
        .call(json!({}), context, progress)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "MCP server \"hanging\" tool \"wait\" timed out after 1s"
    );
}

/// 握手上报的客户端版本来自入口（docs/specs/rust-cli/version.md §4），ext 不读自己的包版本。
#[tokio::test]
async fn the_handshake_reports_the_client_version_from_the_entry() {
    let fake = Arc::new(FakeMcp::default().with("files", files_server()));
    let scope = TaskScope::root("test", |_| {});
    let settings = McpSettings {
        client_version: "0.1.42".to_owned(),
        ..McpSettings::default()
    };
    let manager = McpManager::new(
        fake.clone(),
        scope.spawner(),
        settings,
        crate::clock_tests::TokioClock::new(),
    );
    manager.start(workspace(), vec![config("files", false)]);
    manager.wait_ready().await;
    let received = fake.received();
    let (_, initialize) = received
        .iter()
        .find(|(_, message)| message["method"] == "initialize")
        .unwrap();
    assert_eq!(
        initialize["params"]["clientInfo"],
        json!({"name": "nibi", "version": "0.1.42"})
    );
}

/// 缺陷 R2-14：失败原因原来整段按 warn 记日志，HTTP 错误里最多带 64 KiB 的响应体。日志只记前 300 个字符
/// （与 `tool.failed` 相同，logging.md §4）；界面上的原因不截断。
#[test]
fn the_logged_failure_reason_is_cut_to_300_characters() {
    let long = format!("HTTP 500: {}", "é".repeat(10_000));
    let logged = logged_reason(&long);
    assert_eq!(logged.chars().count(), 300);
    assert!(long.starts_with(&logged));
    assert_eq!(logged_reason("closed"), "closed");
}

// ———— 工具调用重试一次（上游 isRetryableCallError 语义）————

/// 只回 `read` 工具、tools/call 按调用次序作答的服务器：前 `hang` 次调用不回话（保持进行中），
/// 之后成功；`error` 给定时每次调用都回那条 JSON-RPC 错误。
fn retrying_server(
    hang: usize,
    error: Option<(i64, &'static str)>,
) -> Arc<crate::test_support::Handler> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = Arc::new(AtomicUsize::new(0));
    server(
        json!({"tools": {}}),
        None,
        move |method, _params| match method {
            "tools/list" => Some(Ok(json!({"tools": [
                {"name": "read", "inputSchema": {"type": "object"}}
            ]}))),
            "tools/call" => {
                if let Some((code, message)) = error {
                    return Some(Err((code, message.to_owned())));
                }
                if calls.fetch_add(1, Ordering::SeqCst) < hang {
                    // 进行中：不回答，等连接被断开。
                    None
                } else {
                    Some(Ok(
                        json!({"content": [{"type": "text", "text": "retried"}]}),
                    ))
                }
            }
            _ => None,
        },
    )
}

fn remote_manager(fake: Arc<FakeMcp>, scope: &TaskScope) -> McpManager {
    let manager = manager(fake, scope);
    manager.start(workspace(), vec![config("web", true)]);
    manager
}

fn tool_call(
    manager: &McpManager,
) -> (
    Arc<dyn nibi_kernel_api::tool::Tool>,
    nibi_kernel_api::tool::ToolUseContext,
) {
    let read = manager.find("mcp__web__read").unwrap();
    let context = tool_context(
        Arc::new(MemoryEnvironment::new(facts())),
        PermissionMode::Default,
    );
    (read, context)
}

fn tool_calls(fake: &FakeMcp) -> usize {
    fake.received()
        .iter()
        .filter(|(server, message)| server == "web" && message["method"] == "tools/call")
        .count()
}

fn handshakes(fake: &FakeMcp) -> usize {
    fake.received()
        .iter()
        .filter(|(_, message)| message["method"] == "initialize")
        .count()
}

/// HTTP 会话过期（传输送 `session_expired` 的关闭事件）：等连接任务重连后重试一次。
#[tokio::test]
async fn a_call_retrying_once_after_the_http_session_expires() {
    let fake = Arc::new(FakeMcp::default().with("web", retrying_server(1, None)));
    let scope = TaskScope::root("test", |_| {});
    let manager = remote_manager(fake.clone(), &scope);
    manager.wait_ready().await;
    let (read, context) = tool_call(&manager);
    let (progress, _ignored) = mpsc::channel(4);
    let call = tokio::spawn(async move { read.call(json!({}), context, progress).await });
    // 等第一次 tools/call 到服务器（此时请求进行中、不回答），再让会话过期。
    for _ in 0..500 {
        if tool_calls(&fake) == 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(tool_calls(&fake), 1);
    fake.drop_server("web", true);
    let output = call.await.unwrap().unwrap();
    assert_eq!(text(&output), "retried");
    assert_eq!(
        tool_calls(&fake),
        2,
        "the call must be retried exactly once"
    );
    assert_eq!(handshakes(&fake), 2, "the reconnect must handshake once");
}

/// 服务器/代理把连接关闭转成 JSON-RPC -32000 + `Connection closed`：重连后重试一次。
#[tokio::test]
async fn a_call_retrying_once_when_the_server_reports_connection_closed() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let seen = Arc::new(AtomicUsize::new(0));
    let counted = seen.clone();
    let fake = Arc::new(FakeMcp::default().with(
        "web",
        server(
            json!({"tools": {}}),
            None,
            move |method, _params| match method {
                "tools/list" => Some(Ok(json!({"tools": [
                    {"name": "read", "inputSchema": {"type": "object"}}
                ]}))),
                "tools/call" => {
                    if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                        Some(Err((-32000, "Connection closed".to_owned())))
                    } else {
                        Some(Ok(
                            json!({"content": [{"type": "text", "text": "retried"}]}),
                        ))
                    }
                }
                _ => None,
            },
        ),
    ));
    let scope = TaskScope::root("test", |_| {});
    let manager = remote_manager(fake.clone(), &scope);
    manager.wait_ready().await;
    let (read, context) = tool_call(&manager);
    let (progress, _ignored) = mpsc::channel(4);
    let output = read.call(json!({}), context, progress).await.unwrap();
    assert_eq!(text(&output), "retried");
    assert_eq!(
        tool_calls(&fake),
        2,
        "the call must be retried exactly once"
    );
    assert_eq!(handshakes(&fake), 2, "the reconnect must handshake once");
}

/// 服务端其余 JSON-RPC 错误（包括 -32000 但消息不是连接关闭）不重试：服务器明说的错误重发没有意义。
#[tokio::test]
async fn a_server_json_rpc_error_is_not_retried() {
    let fake = Arc::new(
        FakeMcp::default().with("web", retrying_server(0, Some((-32000, "quota exceeded")))),
    );
    let scope = TaskScope::root("test", |_| {});
    let manager = remote_manager(fake.clone(), &scope);
    manager.wait_ready().await;
    let (read, context) = tool_call(&manager);
    let (progress, _ignored) = mpsc::channel(4);
    let error = read.call(json!({}), context, progress).await.unwrap_err();
    assert!(
        error.to_string().contains("quota exceeded"),
        "the server error must surface: {error}"
    );
    assert_eq!(tool_calls(&fake), 1, "a server error must not be retried");
    assert_eq!(handshakes(&fake), 1, "no reconnect on a server error");
}

/// 并发调用者共享同一次重连，各自重试一次（上游「并发调用者都看到会话过期」同一条）。
#[tokio::test]
async fn concurrent_callers_share_the_reconnect_and_each_retry_once() {
    let fake = Arc::new(FakeMcp::default().with("web", retrying_server(2, None)));
    let scope = TaskScope::root("test", |_| {});
    let manager = remote_manager(fake.clone(), &scope);
    manager.wait_ready().await;
    let (read, context) = tool_call(&manager);
    let (progress, _ignored) = mpsc::channel(4);
    let first = tokio::spawn({
        let read = read.clone();
        let context = context.clone();
        let progress = progress.clone();
        async move { read.call(json!({}), context, progress).await }
    });
    let second = tokio::spawn({
        let read = read.clone();
        let context = context.clone();
        let progress = progress.clone();
        async move { read.call(json!({}), context, progress).await }
    });
    // 两个调用都到了服务器（都在进行中、不回答），再让会话过期。
    for _ in 0..500 {
        if tool_calls(&fake) == 2 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(tool_calls(&fake), 2);
    fake.drop_server("web", true);
    let outputs = [
        first.await.unwrap().unwrap(),
        second.await.unwrap().unwrap(),
    ];
    for output in &outputs {
        assert_eq!(text(output), "retried");
    }
    assert_eq!(tool_calls(&fake), 4, "each caller retries exactly once");
    assert_eq!(
        handshakes(&fake),
        2,
        "concurrent callers share one reconnect"
    );
}
