//! `session/readReplyLanguage` 反向请求：请求形状、null 映射、校验与超时。
//!
//! 假 Host 直接在 duplex 上回包（与 runtime_preferences_tests 同一姿态）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use nibi_kernel_api::clock::Clock;
use nibi_kernel_api::ids::SessionId;
use nibi_kernel_base::TaskScope;
use nibi_kernel_protocol_core::connection::{self, Options, Reply};
use nibi_kernel_protocol_core::rpc::RpcError;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};

use super::*;
use crate::context::Context;

struct Clock0(AtomicU64);

impl Clock for Clock0 {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    fn time_zone(&self) -> String {
        "UTC".to_owned()
    }
}

/// `serve` 需要的一个 Service：所有请求都由下面的假 Host 直接回包，走不到它。
struct Nothing;

#[async_trait]
impl nibi_kernel_protocol_core::connection::Service for Nothing {
    async fn request(&self, method: &str, _params: Value) -> Result<Reply, RpcError> {
        Err(RpcError::method_not_found(method))
    }
}

struct Captured {
    method: String,
    params: Value,
}

struct Harness {
    scope: TaskScope,
}

/// 起一条真实连接；`reply` 是 Host 对语言请求的应答（`None` 表示 Host 挂住不回，走超时路径）。
/// 返回 (读取结果, 捕获到的请求)。
async fn read_with(reply: Option<Value>) -> (Result<Option<String>, String>, Captured) {
    let scope = TaskScope::root("reply-language-test", |_| {});
    let (host_out, agent_in) = duplex(1 << 16);
    let (agent_out, host_in) = duplex(1 << 16);
    let (peer, writer) = connection::start(agent_out, &scope.spawner(), Options::default());
    scope.spawner().spawn(
        "serve",
        connection::serve(
            BufReader::new(agent_in),
            peer.clone(),
            Arc::new(Nothing),
            scope.spawner(),
            Options::default(),
        ),
    );
    let captured = Arc::new(tokio::sync::Mutex::new(Captured {
        method: String::new(),
        params: Value::Null,
    }));
    let mut host_out = host_out;
    let captured_for_host = captured.clone();
    scope.spawner().spawn("fake-host", async move {
        let mut lines = BufReader::new(host_in).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let asked: Value = match serde_json::from_str(&line) {
                Ok(value) => value,
                Err(_) => continue,
            };
            let Some(id) = asked.get("id").cloned() else {
                continue;
            };
            {
                let mut guard = captured_for_host.lock().await;
                guard.method = asked
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                guard.params = asked.get("params").cloned().unwrap_or(Value::Null);
            }
            let Some(result) = &reply else {
                continue; // 挂住不回：走超时。
            };
            let mut text = json!({ "id": id, "result": result }).to_string();
            text.push('\n');
            if host_out.write_all(text.as_bytes()).await.is_err() {
                return;
            }
        }
    });
    let clock: Arc<dyn Clock> = Arc::new(Clock0(AtomicU64::new(1_000)));
    let port = HostReplyLanguage::new(Arc::new(Context::new(peer, clock)));
    let result = port.read(&SessionId::new("sess_lang")).await;
    let captured = {
        let mut guard = captured.lock().await;
        Captured {
            method: guard.method.clone(),
            params: guard.params.clone(),
        }
    };
    drop(writer);
    (result, captured)
}

#[tokio::test]
async fn request_shape_and_language_mapping() {
    let (result, captured) = read_with(Some(json!({ "language": "  Deutsch  " }))).await;
    assert_eq!(captured.method, "session/readReplyLanguage");
    assert_eq!(captured.params, json!({ "sessionId": "sess_lang" }));
    // 内存原值带空白：按 schema 语义 trim 后再交出去。
    assert_eq!(result.unwrap(), Some("Deutsch".to_owned()));
}

#[tokio::test]
async fn null_language_maps_to_none() {
    let (result, _) = read_with(Some(json!({ "language": null }))).await;
    assert_eq!(result.unwrap(), None);
}

#[tokio::test]
async fn invalid_response_is_an_error_not_none() {
    // 非字符串与超界长度都按读取失败（跳过公告），绝不当「未设置」。
    let (result, _) = read_with(Some(json!({ "language": 42 }))).await;
    assert!(result.unwrap_err().contains("not a string"));
    let long = "x".repeat(300);
    let (result, _) = read_with(Some(json!({ "language": long }))).await;
    assert!(result.unwrap_err().contains("failed validation"));
    let (result, _) = read_with(Some(json!({}))).await;
    assert!(result.unwrap_err().contains("missing `language`"));
}

#[tokio::test]
async fn hung_host_times_out() {
    let started = std::time::Instant::now();
    let (result, _) = read_with(None).await;
    assert!(result.unwrap_err().contains("timed out"));
    // 短超时让这次读取的耗时可控：2 s 封顶，而不是跟着 60 s 的其他反向请求排队。
    assert!(started.elapsed() >= LIMIT);
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}
