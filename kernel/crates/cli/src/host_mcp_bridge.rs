//! Built-in Pure-Rust Host MCP stdio bridge (`nibi-rs __internal-host-mcp`).
//!
//! Speaks newline-delimited JSON-RPC 2.0 over stdin/stdout (matching
//! `kernel/crates/env-local/src/mcp/stdio.rs`) and exposes:
//! - Computer Use (`cua_*`) tools backed by GPUI's loopback `NativeCuaBrokerServer`
//!   over `nibi_kernel_net::tcp::connect` with `pluginAuthority`;
//! - Browser Use (`browser_*`) tools backed by the kernel's `BrowserBroker`
//!   over `nibi_kernel_net::local::connect` with its per-process token.
//!
//! Strictly obeys `kernel/clippy.toml` and `kernel/Cargo.toml`: zero `unsafe`,
//! zero `unwrap`/`expect` in non-test code, zero direct `std::env`/`std::fs`/`std::net`/`tokio::net`.

use std::net::SocketAddr;
use std::process::ExitCode;
use std::time::Duration;

use nibi_kernel_base::secret::EnvSnapshot;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";
const MAX_MCP_LINE_BYTES: usize = 2 * 1024 * 1024;
const MAX_BROKER_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const BROKER_IO_TIMEOUT: Duration = Duration::from_secs(30);

const CUA_TOOL_MAP: [(&str, &str); 10] = [
    ("cua_get_permission_status", "getPermissionStatus"),
    ("cua_request_access", "requestAccess"),
    ("cua_list_displays", "listDisplays"),
    ("cua_cursor_position", "cursorPosition"),
    ("cua_screenshot", "screenshot"),
    ("cua_mouse_move", "mouseMove"),
    ("cua_mouse_click", "mouseClick"),
    ("cua_mouse_scroll", "mouseScroll"),
    ("cua_key_press", "keyPress"),
    ("cua_type_text", "typeText"),
];

#[derive(Debug, Clone)]
struct CuaEndpoint {
    socket: String,
    authority: String,
}

#[derive(Debug, Clone)]
struct BrowserEndpoint {
    socket: String,
    token: String,
}

#[derive(Debug, Clone, Default)]
struct BridgeConfig {
    cua: Option<CuaEndpoint>,
    browser: Option<BrowserEndpoint>,
}

impl BridgeConfig {
    fn from_env(env: &EnvSnapshot) -> Self {
        let non_empty = |key: &str| {
            env.get(key)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let cua = if non_empty("NIBI_CUA_NATIVE_RUST_BROKER").as_deref() == Some("1") {
            match (
                non_empty("NIBI_CUA_PERMISSION_BROKER_SOCKET"),
                non_empty("NIBI_CUA_PLUGIN_AUTHORITY"),
            ) {
                (Some(socket), Some(authority)) => Some(CuaEndpoint { socket, authority }),
                _ => None,
            }
        } else {
            None
        };
        let browser = match (
            non_empty("NIBI_NODE_REPL_BROWSER_BROKER_SOCKET"),
            non_empty("NIBI_NODE_REPL_BROWSER_BROKER_TOKEN"),
        ) {
            (Some(socket), Some(token)) => Some(BrowserEndpoint { socket, token }),
            _ => None,
        };
        Self { cua, browser }
    }
}

/// Entrypoint for `nibi-rs __internal-host-mcp`.
pub(crate) fn run(env: &EnvSnapshot) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            crate::output::eprint_line(&format!(
                "nibi __internal-host-mcp: cannot start async runtime: {error}"
            ));
            return ExitCode::FAILURE;
        }
    };
    let config = BridgeConfig::from_env(env);
    let input = BufReader::new(tokio::io::stdin());
    let output = tokio::io::stdout();
    match runtime.block_on(serve(&config, input, output)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            crate::output::eprint_line(&format!("nibi __internal-host-mcp: {error}"));
            ExitCode::FAILURE
        }
    }
}

async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, String> {
    let mut buf = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|error| format!("I/O read failed: {error}"))?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        let newline_pos = available.iter().position(|&byte| byte == b'\n');
        let consume_len = newline_pos.map_or(available.len(), |pos| pos + 1);
        if buf.len().saturating_add(consume_len) > max_bytes {
            reader.consume(consume_len);
            return Err(format!("message exceeds {max_bytes} bytes"));
        }
        buf.extend_from_slice(&available[..consume_len]);
        reader.consume(consume_len);
        if newline_pos.is_some() {
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
    }
}

async fn write_json_line<W: AsyncWrite + Unpin>(
    output: &mut W,
    value: &Value,
) -> std::io::Result<()> {
    let encoded = serde_json::to_string(value).unwrap_or_else(|_| {
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"serialization failed"}}"#
            .to_owned()
    });
    output.write_all(encoded.as_bytes()).await?;
    output.write_all(b"\n").await?;
    output.flush().await
}

async fn serve<R, W>(config: &BridgeConfig, mut input: R, mut output: W) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    loop {
        let line = match read_bounded_line(&mut input, MAX_MCP_LINE_BYTES).await {
            Ok(Some(line)) => line,
            Ok(None) => return Ok(()),
            Err(message) => {
                let error = jsonrpc_error(Value::Null, -32700, &message);
                write_json_line(&mut output, &error).await?;
                continue;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: Value = match serde_json::from_str(trimmed) {
            Ok(value) => value,
            Err(error) => {
                let reply = jsonrpc_error(Value::Null, -32700, &format!("parse error: {error}"));
                write_json_line(&mut output, &reply).await?;
                continue;
            }
        };
        if let Some(reply) = handle_message(config, &parsed).await {
            write_json_line(&mut output, &reply).await?;
        }
    }
}

fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        },
    })
}

fn mcp_text_result(text: String, is_error: bool) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": text,
            }
        ],
        "isError": is_error,
    })
}

async fn handle_message(config: &BridgeConfig, message: &Value) -> Option<Value> {
    let Some(object) = message.as_object() else {
        return Some(jsonrpc_error(
            Value::Null,
            -32600,
            "JSON-RPC message must be an object",
        ));
    };
    // JSON-RPC notifications have no `id` and must not elicit a response.
    let id = object.get("id").cloned()?;
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return Some(jsonrpc_error(id, -32600, "JSON-RPC request missing method"));
    };
    let params = object.get("params");

    match method {
        "initialize" => {
            let protocol_version = params
                .and_then(|value| value.get("protocolVersion"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            Some(jsonrpc_result(
                id,
                json!({
                    "protocolVersion": protocol_version,
                    "capabilities": {
                        "tools": {},
                    },
                    "serverInfo": {
                        "name": "nibi-rust-host-mcp",
                        "version": crate::VERSION,
                    },
                }),
            ))
        }
        "ping" => Some(jsonrpc_result(id, json!({}))),
        "tools/list" => Some(jsonrpc_result(id, json!({ "tools": list_tools(config) }))),
        "tools/call" => {
            let result = handle_tool_call(config, params).await;
            Some(jsonrpc_result(id, result))
        }
        other => Some(jsonrpc_error(
            id,
            -32601,
            &format!("method not found: {other}"),
        )),
    }
}

fn tool_def(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
    })
}

fn list_tools(config: &BridgeConfig) -> Vec<Value> {
    let mut tools = Vec::new();
    if config.cua.is_some() {
        tools.extend([
            tool_def(
                "cua_get_permission_status",
                "Query Computer Use accessibility and screen recording permission status.",
                json!({"type": "object", "properties": {}, "additionalProperties": false}),
            ),
            tool_def(
                "cua_request_access",
                "Request missing Computer Use permissions from the desktop host.",
                json!({
                    "type": "object",
                    "properties": {
                        "permissions": {
                            "type": "array",
                            "items": {"type": "string", "enum": ["accessibility", "screen_recording"]}
                        }
                    }
                }),
            ),
            tool_def(
                "cua_list_displays",
                "List available desktop displays and their work areas.",
                json!({"type": "object", "properties": {}, "additionalProperties": false}),
            ),
            tool_def(
                "cua_cursor_position",
                "Read the current desktop cursor coordinates.",
                json!({"type": "object", "properties": {}, "additionalProperties": false}),
            ),
            tool_def(
                "cua_screenshot",
                "Capture a PNG screenshot of the desktop or a specified region.",
                json!({
                    "type": "object",
                    "properties": {
                        "x": {"type": "integer"},
                        "y": {"type": "integer"},
                        "width": {"type": "integer", "minimum": 1},
                        "height": {"type": "integer", "minimum": 1},
                        "synthetic": {"type": "boolean"}
                    }
                }),
            ),
            tool_def(
                "cua_mouse_move",
                "Move the desktop cursor to screen coordinates (x, y).",
                json!({
                    "type": "object",
                    "required": ["x", "y"],
                    "properties": {
                        "x": {"type": "integer"},
                        "y": {"type": "integer"}
                    }
                }),
            ),
            tool_def(
                "cua_mouse_click",
                "Click a mouse button at optional screen coordinates (x, y).",
                json!({
                    "type": "object",
                    "properties": {
                        "x": {"type": "integer"},
                        "y": {"type": "integer"},
                        "button": {"type": "string", "enum": ["left", "right", "middle"]},
                        "clicks": {"type": "integer", "minimum": 1, "maximum": 3}
                    }
                }),
            ),
            tool_def(
                "cua_mouse_scroll",
                "Scroll horizontally or vertically at optional screen coordinates.",
                json!({
                    "type": "object",
                    "properties": {
                        "deltaX": {"type": "integer"},
                        "deltaY": {"type": "integer"},
                        "x": {"type": "integer"},
                        "y": {"type": "integer"}
                    }
                }),
            ),
            tool_def(
                "cua_key_press",
                "Press a key with optional modifier keys.",
                json!({
                    "type": "object",
                    "required": ["key"],
                    "properties": {
                        "key": {"type": "string"},
                        "modifiers": {
                            "type": "array",
                            "items": {"type": "string"}
                        }
                    }
                }),
            ),
            tool_def(
                "cua_type_text",
                "Type UTF-8 text into the focused desktop control.",
                json!({
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": {"type": "string"}
                    }
                }),
            ),
        ]);
    }
    if config.browser.is_some() {
        tools.extend([
            tool_def(
                "browser_list_tabs",
                "List open embedded browser instances attached to the current session.",
                json!({
                    "type": "object",
                    "properties": {
                        "sessionId": {"type": "string"},
                        "turnId": {"type": "string"}
                    }
                }),
            ),
            tool_def(
                "browser_execute",
                "Execute a command against an embedded browser instance in the current session.",
                json!({
                    "type": "object",
                    "required": ["browserId", "browserGeneration", "command"],
                    "properties": {
                        "sessionId": {"type": "string"},
                        "turnId": {"type": "string"},
                        "browserId": {"type": "string"},
                        "browserGeneration": {"type": "integer", "minimum": 0},
                        "command": {"type": "object"}
                    }
                }),
            ),
        ]);
    }
    tools
}

fn cua_method_for_tool(name: &str) -> Option<&'static str> {
    CUA_TOOL_MAP
        .iter()
        .find_map(|(tool_name, broker_method)| (*tool_name == name).then_some(*broker_method))
}

async fn exchange_ndjson_line<S>(
    mut stream: S,
    request_line: &str,
    max_response_bytes: usize,
) -> Result<String, String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    stream
        .write_all(request_line.as_bytes())
        .await
        .map_err(|error| format!("write broker request failed: {error}"))?;
    stream
        .write_all(b"\n")
        .await
        .map_err(|error| format!("write broker newline failed: {error}"))?;
    stream
        .flush()
        .await
        .map_err(|error| format!("flush broker request failed: {error}"))?;
    let mut reader = BufReader::new(stream);
    let Some(response) = read_bounded_line(&mut reader, max_response_bytes).await? else {
        return Err("broker closed connection without sending a response".to_owned());
    };
    let trimmed = response.trim();
    if trimmed.is_empty() {
        return Err("broker returned an empty response".to_owned());
    }
    Ok(trimmed.to_owned())
}

fn fresh_request_id() -> String {
    format!("mcp-{:016x}", nibi_kernel_base::random::u64())
}

async fn handle_tool_call(config: &BridgeConfig, params: Option<&Value>) -> Value {
    let Some(params_obj) = params.and_then(Value::as_object) else {
        return mcp_text_result("tools/call params must be a JSON object".to_owned(), true);
    };
    let Some(name) = params_obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return mcp_text_result("tools/call missing tool name".to_owned(), true);
    };
    let empty_arguments = json!({});
    let arguments = match params_obj.get("arguments") {
        None | Some(Value::Null) => &empty_arguments,
        Some(value) if value.is_object() => value,
        Some(_) => {
            return mcp_text_result(
                "tools/call arguments must be a JSON object".to_owned(),
                true,
            );
        }
    };
    let meta = params_obj.get("_meta");

    if let Some(broker_method) = cua_method_for_tool(name) {
        return call_cua_broker(config.cua.as_ref(), broker_method, arguments).await;
    }
    if matches!(name, "browser_list_tabs" | "browser_execute") {
        return call_browser_broker(config.browser.as_ref(), name, arguments, meta).await;
    }
    mcp_text_result(format!("unknown host MCP tool: {name}"), true)
}

fn parse_cua_socket_addr(raw: &str) -> Result<SocketAddr, String> {
    let trimmed = raw.trim();
    let candidate = trimmed.strip_prefix("tcp://").unwrap_or(trimmed);
    candidate
        .parse::<SocketAddr>()
        .map_err(|error| format!("invalid CUA broker socket address `{trimmed}`: {error}"))
}

async fn call_cua_broker(
    endpoint: Option<&CuaEndpoint>,
    broker_method: &str,
    arguments: &Value,
) -> Value {
    let Some(endpoint) = endpoint else {
        return mcp_text_result(
            "pure-Rust CUA native broker is not configured".to_owned(),
            true,
        );
    };
    let addr = match parse_cua_socket_addr(&endpoint.socket) {
        Ok(addr) => addr,
        Err(message) => return mcp_text_result(message, true),
    };
    let request = json!({
        "id": fresh_request_id(),
        "method": broker_method,
        "pluginAuthority": endpoint.authority,
        "params": arguments,
    });
    let request_line = match serde_json::to_string(&request) {
        Ok(line) => line,
        Err(error) => {
            return mcp_text_result(format!("serialize CUA request failed: {error}"), true);
        }
    };
    let response_text = match tokio::time::timeout(BROKER_IO_TIMEOUT, async {
        let stream = nibi_kernel_net::tcp::connect(addr)
            .await
            .map_err(|error| format!("connect CUA broker {addr} failed: {error}"))?;
        exchange_ndjson_line(stream, &request_line, MAX_BROKER_RESPONSE_BYTES).await
    })
    .await
    {
        Ok(Ok(text)) => text,
        Ok(Err(message)) => return mcp_text_result(message, true),
        Err(_) => return mcp_text_result("CUA broker request timed out".to_owned(), true),
    };
    let parsed: Value = match serde_json::from_str(&response_text) {
        Ok(value) => value,
        Err(error) => {
            return mcp_text_result(format!("invalid CUA broker JSON response: {error}"), true);
        }
    };
    let ok = parsed.get("ok").and_then(Value::as_bool).unwrap_or(false);
    if broker_method == "screenshot"
        && ok
        && let Some(result) = parsed.get("result")
        && let Some(data_base64) = result
            .get("dataBase64")
            .and_then(Value::as_str)
            .filter(|data| !data.is_empty())
    {
        let width = result.get("width").and_then(Value::as_u64).unwrap_or(0);
        let height = result.get("height").and_then(Value::as_u64).unwrap_or(0);
        let backend = result
            .get("backend")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let synthetic = result
            .get("synthetic")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mime_type = result
            .get("mimeType")
            .and_then(Value::as_str)
            .unwrap_or("image/png");
        let summary = format!(
            "Captured {width}x{height} PNG screenshot (backend={backend}, synthetic={synthetic})"
        );
        return json!({
            "content": [
                {
                    "type": "image",
                    "data": data_base64,
                    "mimeType": mime_type,
                },
                {
                    "type": "text",
                    "text": summary,
                }
            ],
            "isError": false,
        });
    }
    let payload = if ok {
        parsed.get("result").unwrap_or(&Value::Null)
    } else {
        parsed.get("error").unwrap_or(&parsed)
    };
    let text = serde_json::to_string(payload).unwrap_or_else(|_| payload.to_string());
    mcp_text_result(text, !ok)
}

fn extract_context_string<'a>(
    meta: Option<&'a Value>,
    arguments: &'a Value,
    field: &str,
) -> Option<&'a str> {
    meta.and_then(|value| {
        value
            .get("dev.nibi.ext/request-context")
            .or_else(|| value.get("com.nibistudio.nibi/request-context"))
    })
    .and_then(|ctx| ctx.get(field))
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .or_else(|| {
        arguments
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    })
}

async fn call_browser_broker(
    endpoint: Option<&BrowserEndpoint>,
    tool_name: &str,
    arguments: &Value,
    meta: Option<&Value>,
) -> Value {
    let Some(endpoint) = endpoint else {
        return mcp_text_result("browser broker is not configured".to_owned(), true);
    };
    let Some(session_id) = extract_context_string(meta, arguments, "sessionId") else {
        return mcp_text_result(
            "browser tool requires sessionId in request context or arguments".to_owned(),
            true,
        );
    };
    let turn_id = extract_context_string(meta, arguments, "turnId");
    let op = if tool_name == "browser_list_tabs" {
        "list"
    } else {
        "execute"
    };
    let mut request = json!({
        "id": fresh_request_id(),
        "token": endpoint.token,
        "op": op,
        "sessionId": session_id,
    });
    if let Some(turn_id) = turn_id {
        request["turnId"] = json!(turn_id);
    }
    if op == "execute" {
        let Some(browser_id) = arguments
            .get("browserId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return mcp_text_result("browser_execute requires browserId".to_owned(), true);
        };
        let Some(browser_generation) = arguments.get("browserGeneration").and_then(Value::as_u64)
        else {
            return mcp_text_result(
                "browser_execute requires integer browserGeneration".to_owned(),
                true,
            );
        };
        let Some(command) = arguments.get("command").and_then(Value::as_object) else {
            return mcp_text_result("browser_execute requires object command".to_owned(), true);
        };
        request["browserId"] = json!(browser_id);
        request["browserGeneration"] = json!(browser_generation);
        request["command"] = Value::Object(command.clone());
    }
    let request_line = match serde_json::to_string(&request) {
        Ok(line) => line,
        Err(error) => {
            return mcp_text_result(format!("serialize browser request failed: {error}"), true);
        }
    };
    let response_text = match tokio::time::timeout(BROKER_IO_TIMEOUT, async {
        let stream = nibi_kernel_net::local::connect(&endpoint.socket)
            .await
            .map_err(|error| format!("connect browser broker failed: {error}"))?;
        exchange_ndjson_line(stream, &request_line, MAX_BROKER_RESPONSE_BYTES).await
    })
    .await
    {
        Ok(Ok(text)) => text,
        Ok(Err(message)) => return mcp_text_result(message, true),
        Err(_) => return mcp_text_result("browser broker request timed out".to_owned(), true),
    };
    let parsed: Value = match serde_json::from_str(&response_text) {
        Ok(value) => value,
        Err(error) => {
            return mcp_text_result(
                format!("invalid browser broker JSON response: {error}"),
                true,
            );
        }
    };
    let ok = parsed.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let payload = if ok {
        parsed
            .get("result")
            .or_else(|| parsed.get("browsers"))
            .unwrap_or(&parsed)
    } else {
        parsed.get("error").unwrap_or(&parsed)
    };
    let text = serde_json::to_string(payload).unwrap_or_else(|_| payload.to_string());
    mcp_text_result(text, !ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nibi_kernel_net::tcp::TcpListener;

    async fn spawn_mock_cua_broker(expected_authority: &'static str) -> SocketAddr {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .expect("bind loopback mock CUA broker");
        let addr = listener.local_addr().expect("mock broker local addr");
        tokio::spawn(async move {
            loop {
                let Ok((stream, _peer)) = listener.accept().await else {
                    break;
                };
                let (read_half, mut write_half) = tokio::io::split(stream);
                let mut reader = BufReader::new(read_half);
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                    continue;
                }
                let req: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                let id = req.get("id").cloned().unwrap_or(Value::Null);
                let auth = req.get("pluginAuthority").and_then(Value::as_str);
                let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                let reply = if auth != Some(expected_authority) {
                    json!({
                        "id": id,
                        "ok": false,
                        "error": {"code": "unauthorized", "message": "bad authority"}
                    })
                } else {
                    match method {
                        "getPermissionStatus" => json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "grantOwner": "nibi-desktop-gpui-native",
                                "accessibility": "granted",
                                "screenRecording": "granted"
                            }
                        }),
                        "screenshot" => json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "mimeType": "image/png",
                                "format": "png",
                                "width": 16,
                                "height": 12,
                                "synthetic": true,
                                "backend": "synthetic-png",
                                "dataBase64": "iVBORw0KGgo=",
                                "byteLength": 8
                            }
                        }),
                        "mouseMove" => json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "action": "mouseMove",
                                "dryRun": true,
                                "executed": false,
                                "x": req["params"]["x"],
                                "y": req["params"]["y"]
                            }
                        }),
                        other => json!({
                            "id": id,
                            "ok": false,
                            "error": {"code": "unrecognized_method", "message": other}
                        }),
                    }
                };
                let mut payload = serde_json::to_string(&reply).unwrap_or_default();
                payload.push('\n');
                let _ = write_half.write_all(payload.as_bytes()).await;
                let _ = write_half.flush().await;
            }
        });
        addr
    }

    #[tokio::test]
    async fn host_mcp_bridge_handles_initialize_list_and_cua_tool_calls() {
        let authority = "deadbeef0123456789abcdef01234567";
        let addr = spawn_mock_cua_broker(authority).await;
        let env = EnvSnapshot::from(vec![
            ("NIBI_CUA_NATIVE_RUST_BROKER".to_owned(), "1".to_owned()),
            (
                "NIBI_CUA_PERMISSION_BROKER_SOCKET".to_owned(),
                addr.to_string(),
            ),
            ("NIBI_CUA_PLUGIN_AUTHORITY".to_owned(), authority.to_owned()),
            (
                "NIBI_NODE_REPL_BROWSER_BROKER_SOCKET".to_owned(),
                "/tmp/mock-browser.sock".to_owned(),
            ),
            (
                "NIBI_NODE_REPL_BROWSER_BROKER_TOKEN".to_owned(),
                "browser-secret".to_owned(),
            ),
        ]);
        let config = BridgeConfig::from_env(&env);

        let (mut client_in, server_in) = tokio::io::duplex(64 * 1024);
        let (server_out, client_out) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            serve(&config, BufReader::new(server_in), server_out)
                .await
                .expect("serve ok");
        });

        let requests = [
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {"protocolVersion": "2025-03-26", "capabilities": {}}
            }),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {}}),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {"name": "cua_get_permission_status", "arguments": {}}
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {"name": "cua_screenshot", "arguments": {}}
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {"name": "cua_mouse_move", "arguments": {"x": 120, "y": 80}}
            }),
        ];
        for req in requests {
            let mut raw = serde_json::to_string(&req).expect("serialize");
            raw.push('\n');
            client_in.write_all(raw.as_bytes()).await.expect("write");
        }
        client_in.flush().await.expect("flush");
        drop(client_in);

        let mut reader = BufReader::new(client_out);
        let mut responses = Vec::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).await.expect("read") == 0 {
                break;
            }
            if !line.trim().is_empty() {
                responses.push(serde_json::from_str::<Value>(line.trim()).expect("json"));
            }
        }
        server_task.await.expect("server exited cleanly");

        // 6 responses (notification produces none).
        assert_eq!(responses.len(), 6);
        assert_eq!(responses[0]["id"], json!(1));
        assert_eq!(
            responses[0]["result"]["protocolVersion"],
            json!("2025-03-26")
        );
        assert!(responses[0]["result"]["capabilities"]["tools"].is_object());
        assert_eq!(
            responses[0]["result"]["serverInfo"]["name"],
            json!("nibi-rust-host-mcp")
        );

        assert_eq!(responses[1]["id"], json!(2));
        assert_eq!(responses[1]["result"], json!({}));

        let tools: Vec<&str> = responses[2]["result"]["tools"]
            .as_array()
            .expect("tools array")
            .iter()
            .filter_map(|item| item["name"].as_str())
            .collect();
        assert_eq!(tools.len(), 12);
        assert!(tools.contains(&"cua_get_permission_status"));
        assert!(tools.contains(&"cua_screenshot"));
        assert!(tools.contains(&"cua_mouse_move"));
        assert!(tools.contains(&"browser_list_tabs"));
        assert!(tools.contains(&"browser_execute"));

        assert_eq!(responses[3]["id"], json!(4));
        assert_eq!(responses[3]["result"]["isError"], json!(false));
        assert!(
            responses[3]["result"]["content"][0]["text"]
                .as_str()
                .expect("perm text")
                .contains("granted")
        );

        assert_eq!(responses[4]["id"], json!(5));
        assert_eq!(responses[4]["result"]["isError"], json!(false));
        assert_eq!(responses[4]["result"]["content"][0]["type"], json!("image"));
        assert_eq!(
            responses[4]["result"]["content"][0]["mimeType"],
            json!("image/png")
        );
        assert_eq!(
            responses[4]["result"]["content"][0]["data"],
            json!("iVBORw0KGgo=")
        );
        assert_eq!(responses[4]["result"]["content"][1]["type"], json!("text"));

        assert_eq!(responses[5]["id"], json!(6));
        assert_eq!(responses[5]["result"]["isError"], json!(false));
        let move_text = responses[5]["result"]["content"][0]["text"]
            .as_str()
            .expect("move text");
        assert!(move_text.contains("dryRun"));
        assert!(move_text.contains("120"));
    }

    #[tokio::test]
    async fn host_mcp_bridge_hides_unconfigured_tools_and_propagates_auth_errors() {
        let addr = spawn_mock_cua_broker("expected-secret").await;
        let bad_env = EnvSnapshot::from(vec![
            ("NIBI_CUA_NATIVE_RUST_BROKER".to_owned(), "1".to_owned()),
            (
                "NIBI_CUA_PERMISSION_BROKER_SOCKET".to_owned(),
                format!("tcp://{addr}"),
            ),
            (
                "NIBI_CUA_PLUGIN_AUTHORITY".to_owned(),
                "wrong-secret".to_owned(),
            ),
        ]);
        let bad_config = BridgeConfig::from_env(&bad_env);
        let tools = list_tools(&bad_config);
        assert_eq!(tools.len(), 10);

        let reply = handle_message(
            &bad_config,
            &json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": {"name": "cua_screenshot", "arguments": {}}
            }),
        )
        .await
        .expect("reply");
        assert_eq!(reply["result"]["isError"], json!(true));
        assert!(
            reply["result"]["content"][0]["text"]
                .as_str()
                .expect("err text")
                .contains("unauthorized")
        );

        let empty_config = BridgeConfig::from_env(&EnvSnapshot::default());
        assert!(list_tools(&empty_config).is_empty());
    }
}
