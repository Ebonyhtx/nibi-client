#![allow(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stderr,
    reason = "集成测试：准备临时目录、超时判定、打印诊断"
)]

//! 忙时 v4 `sendText` 立即发送（startNow）的端到端（桌面用户路径：Host → Rust app-server）：
//! 协议层照常入队后立即提升（`sendQueuedNow` 的同一条通道），会话 actor 以 `Submit` 抢占当前
//! 回合——在跑的前台子代理转后台（Agent 工具结果回“已启动”`async_launched`，子循环不取消），
//! 提升的输入开新回合；子代理后台跑完，终态通知送回顶层会话（`BackgroundWork`）。
//!
//! 真实组装：`LocalKernel`（主循环、agents、执行管线）+ 真实 protocol 层（`serve` 经 duplex
//! 对拍；模型按请求来源分流，子代理的第一个模型请求挂起、由测试放行）。协议层 sendText 解析的
//! 单元测试在 protocol-nibi（`commands::tests::a_busy_start_now_*`），这里从 `v4/command` 一路
//! 打到内核。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream};
use nibi_kernel_api::env::{EnvPath, WorkspaceRef};
use nibi_kernel_api::ids::{EnvironmentId, ToolUseId};
use nibi_kernel_api::message::{ContentBlock, Message, StopReason, ToolResultContent, Usage};
use nibi_kernel_api::model::{
    BlockDelta, ModelError, ModelEvent, ModelPort, ModelRequest, QuerySource,
};
use nibi_kernel_api::permission::PermissionMode;
use nibi_kernel_api::session_api::{
    CreateSession, Kernel, KernelEvent, TurnOutcome,
};
use nibi_kernel_api::testing::{ScriptedModel, environments, selection, text_response};
use nibi_kernel_base::TaskScope;
use nibi_kernel_env_local::{LocalEnvironment, ShellConfig};
use nibi_kernel_node_store::{NodeIds, NodeStore, SystemClock};
use nibi_kernel_paths::{StoragePaths, StorageSettings};
use nibi_kernel_protocol_core::connection::{self, Options};
use nibi_kernel_protocol_nibi::{Context as ProtocolContext, Defaults as ProtocolDefaults, serve};
use nibi_kernel_runtime::{Defaults as KernelDefaults, LocalKernel, Ports};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const MARK: &str = "SEND-NOW-AGENT";

type Events = Vec<Result<ModelEvent, ModelError>>;

fn tools_response(calls: &[(&str, &str, Value)]) -> Events {
    let mut events = vec![Ok(ModelEvent::MessageStart {
        id: "msg_api".to_owned(),
        model: "scripted".to_owned(),
        usage: Usage::default(),
    })];
    for (index, (id, name, input)) in calls.iter().enumerate() {
        events.extend([
            Ok(ModelEvent::BlockStart {
                index,
                block: ContentBlock::ToolUse {
                    id: ToolUseId::new(*id),
                    name: (*name).to_owned(),
                    input: json!({}),
                },
            }),
            Ok(ModelEvent::BlockDelta {
                index,
                delta: BlockDelta::InputJson(input.to_string()),
            }),
            Ok(ModelEvent::BlockStop { index }),
        ]);
    }
    events.extend([
        Ok(ModelEvent::MessageDelta {
            stop_reason: Some(StopReason::ToolUse),
            usage: Usage::default(),
        }),
        Ok(ModelEvent::MessageStop),
    ]);
    events
}

fn one(id: &str, name: &str, input: Value) -> Events {
    tools_response(&[(id, name, input)])
}

/// 主线程按剧本：派前台子代理 → 回答提升的输入 → 收下后台通知轮。
/// 子代理按来源分流；它的第一个模型请求挂起，等测试放行（或取消）后放出剧本。
struct Routed {
    main: ScriptedModel,
    child: ScriptedModel,
    release: Arc<Notify>,
}

impl ModelPort for Routed {
    fn stream(
        &self,
        request: ModelRequest,
        cancel: CancellationToken,
    ) -> BoxStream<'static, Result<ModelEvent, ModelError>> {
        match &request.source {
            QuerySource::MainThread => self.main.stream(request, cancel),
            QuerySource::Subagent(_) => {
                // 请求先登记（计数含挂起的这一个），剧本在放行后才放出。
                let scripted = self.child.stream(request, cancel.clone());
                let release = self.release.clone();
                let cancel_for_gate = cancel;
                stream::once(async move {
                    release.notified().await;
                    scripted
                })
                .flatten()
                .take_until(cancel_for_gate.cancelled_owned())
                .boxed()
            }
            _ => stream::iter(text_response(&["side"])).boxed(),
        }
    }
}

fn routed() -> Arc<Routed> {
    Arc::new(Routed {
        main: ScriptedModel::new(vec![
            one(
                "toolu_main_a",
                "Agent",
                json!({
                    "description": "Dig",
                    "prompt": format!("{MARK}: dig deep"),
                    "subagent_type": "general-purpose",
                    "run_in_background": false,
                }),
            ),
            text_response(&["Second done."]),
            text_response(&["Noted."]),
        ]),
        child: ScriptedModel::new(vec![text_response(&["Child done."])]),
        release: Arc::new(Notify::new()),
    })
}

struct Harness {
    _dirs: Vec<tempfile::TempDir>,
    kernel: Arc<LocalKernel>,
    model: Arc<Routed>,
}

fn harness() -> Harness {
    let system = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(system.path()).unwrap();
    let home = base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let root = base.join("work");
    std::fs::create_dir_all(&root).unwrap();
    let model = routed();
    let paths = StoragePaths::resolve(&StorageSettings::default(), &home, &home);
    let clock = Arc::new(SystemClock::utc());
    let ids = Arc::new(NodeIds::new(clock.clone()));
    let store = Arc::new(NodeStore::new(paths, ids.clone()));
    let shell = ShellConfig {
        scratch: base.join("nibi-shell/sessions"),
        ledger: base.join("nibi-shell/ledger"),
        bash: Some(PathBuf::from("/bin/bash")),
        bwrap: None,
        embedded: None,
        env: vec![
            (
                "PATH".to_owned(),
                "/usr/bin:/bin:/usr/sbin:/sbin".to_owned(),
            ),
            ("HOME".to_owned(), home.to_string_lossy().into_owned()),
        ]
        .into(),
    };
    let ports = Ports {
        model: model.clone(),
        environments: environments(Arc::new(
            LocalEnvironment::new(Some(home)).with_shell(shell),
        )),
        store: store.clone(),
        artifacts: store,
        clock,
        ids,
    };
    let kernel = Arc::new(LocalKernel::new(
        ports,
        KernelDefaults {
            selection: selection(),
            mode: PermissionMode::Default,
            max_turns: None,
            search_tools: false,
            task_tools: None,
            // 前台子代理只在 fork 关着时有（`NIBI_FORK_SUBAGENT=0`，agents.md §8.1.1）。
            limits: nibi_kernel_runtime::Limits {
                fork_subagent: Some(false),
                ..Default::default()
            },
        },
    ));
    Harness {
        _dirs: vec![system],
        kernel,
        model,
    }
}

/// Host 侧的对拍线：写请求、读回包；内核的反向请求（启动偏好）答一个空对象，通知丢弃。
/// Host 侧的对拍线：写请求、等回包。后台读任务持续抽干线（不读会把协议桥的写出堵死，
/// 反向压到会话的事件广播上，整个 actor 跟着停），内核的反向请求（启动偏好）按空对象回答，
/// 通知与回包都进通道由 request 认领。
struct Host {
    messages: tokio::sync::mpsc::Receiver<Value>,
    output: Arc<tokio::sync::Mutex<DuplexStream>>,
    next_id: u64,
}

#[expect(
    clippy::await_holding_invalid_type,
    reason = "test duplex writer serializes sequential JSON lines over tokio::sync::Mutex"
)]
async fn write_json_line(
    writer: &tokio::sync::Mutex<DuplexStream>,
    value: &Value,
) -> std::io::Result<()> {
    let mut output = writer.lock().await;
    output
        .write_all(format!("{value}\n").as_bytes())
        .await
}

impl Host {
    /// 发一个 v4/command 请求并等它的回包。
    async fn request(&mut self, params: Value) -> Value {
        self.next_id += 1;
        let id = Value::from(self.next_id);
        write_json_line(
            &self.output,
            &json!({"id": id, "method": "v4/command", "params": params}),
        )
        .await
        .unwrap();
        loop {
            let message = tokio::time::timeout(Duration::from_secs(30), self.messages.recv())
                .await
                .expect("timed out waiting for a reply")
                .expect("the host reader ended");
            if message["id"] == id {
                assert!(
                    message.get("error").is_none(),
                    "the command failed: {message}"
                );
                return message["result"].clone();
            }
        }
    }
}

/// 真实协议层 + 真实内核的对拍装配（serve 经 duplex 连 Host 线）。
async fn protocol(harness: &Harness) -> (Host, TaskScope) {
    let scope = TaskScope::root("send-now-e2e", |_| {});
    let (host_stdin, server_reader) = duplex(1 << 16);
    let (server_writer, host_stdout) = duplex(1 << 16);
    let (peer, _writer) = connection::start(server_writer, &scope.spawner(), Options::default());
    let context = Arc::new(ProtocolContext::new(peer, Arc::new(SystemClock::utc())));
    let kernel: Arc<dyn Kernel> = harness.kernel.clone();
    let defaults = ProtocolDefaults {
        selection: selection(),
        mode: PermissionMode::Default,
        environment: EnvironmentId::new("local"),
    };
    let _serve = scope.spawner().spawn(
        "protocol",
        serve(
            BufReader::new(server_reader),
            context,
            kernel,
            defaults,
            scope.spawner(),
            Options::default(),
        ),
    );
    let output = Arc::new(tokio::sync::Mutex::new(host_stdin));
    let (messages, reader) = tokio::sync::mpsc::channel(4096);
    let mut lines = BufReader::new(host_stdout).lines();
    let writer = output.clone();
    // 抽干线：反向请求答空对象，其余进通道（回包由 request 认领，通知丢弃）。
    let _reader_task = scope.spawner().spawn("host-reader", async move {
        loop {
            let line = match tokio::time::timeout(Duration::from_secs(120), lines.next_line()).await
            {
                Ok(Ok(Some(line))) => line,
                _ => break,
            };
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message.get("id").is_some() && message.get("method").is_some() {
                let reply = json!({"id": message["id"].clone(), "result": {}});
                let _ = write_json_line(&writer, &reply).await;
                continue;
            }
            if messages.send(message).await.is_err() {
                break;
            }
        }
    });
    (
        Host {
            messages: reader,
            output,
            next_id: 0,
        },
        scope,
    )
}

fn send_text_params(command: &str, text: &str) -> Value {
    json!({
        "commandId": command,
        "clientId": "desktop",
        "sessionId": "sess_1",
        "type": "sendText",
        "payload": {"text": text, "requestedDelivery": "startNow"},
        "issuedAt": 1,
        "inputOrigin": "desktop",
    })
}

/// 消息里工具结果的文字（同步用的工具结果判定）。
fn tool_texts(message: &Message) -> Vec<String> {
    match message {
        Message::User(user) => user
            .content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::ToolResult { content, .. } => Some(
                    content
                        .iter()
                        .filter_map(|part| match part {
                            ToolResultContent::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                ),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

async fn wait_for(mut condition: impl FnMut() -> bool) {
    for _ in 0..4_000 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the condition did not hold");
}

#[tokio::test]
async fn a_send_now_preempts_the_running_turn_and_the_agent_moves_to_background() {
    let harness = harness();
    let workspace = WorkspaceRef {
        environment: EnvironmentId::new("local"),
        root: EnvPath::new("/work"),
    };
    let id = harness
        .kernel
        .create_session(CreateSession {
            // 协议命令按显式 sessionId 找会话：创建时就定死（与 Host 同做法）。
            id: Some(nibi_kernel_api::ids::SessionId::new("sess_1")),
            workspace,
            selection: selection(),
            mode: PermissionMode::Default,
            plan: false,
        })
        .await
        .unwrap();
    let session = harness.kernel.open_session(&id).await.unwrap();
    let mut events = session.subscribe(Some(0));
    let (mut host, _scope) = protocol(&harness).await;

    // 回合 1：派前台子代理。它的第一个模型请求挂起（测试还没放行）。
    let first = host
        .request(send_text_params("sn1", "Spawn the digger."))
        .await;
    assert_eq!(
        first["result"]["delivery"],
        json!("startNow"),
        "the idle first send is startNow: {first}"
    );
    wait_for(|| harness.model.child.requests().len() == 1).await;

    // 立即发送：忙时抢占。ack 报 startNow（入队 + 立即提升都在协议层内部完成）。
    let second = host.request(send_text_params("sn2", "second input")).await;
    let receipt = second["result"].clone();
    assert_eq!(
        receipt["delivery"],
        json!("startNow"),
        "the busy send-now ack reports startNow: {receipt}"
    );

    // 抢占落地：回合 1 以 Interrupted 结束（子代理没有被等），提升的输入开回合 2。
    let (mut preempted, mut turn2) = (false, false);
    loop {
        let next = tokio::time::timeout(Duration::from_secs(20), events.next()).await;
        let Ok(Some(event)) = next else {
            panic!(
                "timed out waiting for the preemption events; receipt={receipt:?} child_requests={} main_requests={}",
                harness.model.child.requests().len(),
                harness.model.main.requests().len()
            );
        };
        eprintln!("event: {:?}", event.event);
        match event.event {
            KernelEvent::TurnFinished {
                outcome: TurnOutcome::Interrupted,
                ..
            } => preempted = true,
            KernelEvent::TurnStarted {
                command: Some(command),
                ..
            } if command.as_str() == "sn2" => turn2 = true,
            _ => {}
        }
        if preempted && turn2 {
            break;
        }
    }

    // 回合 1 的 Agent 工具结果是“已启动”（async_launched 的文字，含 agentId），
    // 不是前台交回的子代理报告。
    let view = session.view().await.unwrap();
    let launched: Vec<String> = view
        .messages
        .iter()
        .flat_map(tool_texts)
        .filter(|text| text.contains("agentId:"))
        .collect();
    assert_eq!(launched.len(), 1, "one Agent tool result: {launched:?}");
    assert!(
        launched[0].contains("Async agent launched successfully"),
        "the preempted foreground agent returns the launch result: {:?}",
        launched[0]
    );
    assert!(
        !launched[0].contains("Child done."),
        "the child's report must not come back through the preempted call: {:?}",
        launched[0]
    );
    // 提升的输入进了模型请求（新回合在跑）。
    wait_for(|| harness.model.main.requests().len() >= 2).await;
    let main = harness.model.main.requests();
    assert!(
        tool_texts_of_request(&main[1])
            .iter()
            .any(|text| text.contains("second input")),
        "the promoted input drives the new turn"
    );

    // 放行：子代理在后台跑完，终态通知送顶层会话（后台工作的完成事件）。
    harness.model.release.notify_waiters();
    loop {
        let next = tokio::time::timeout(Duration::from_secs(20), events.next()).await;
        let Ok(Some(event)) = next else {
            panic!("timed out waiting for the background completion");
        };
        if let KernelEvent::BackgroundWork { status, .. } = event.event {
            assert_eq!(status, "completed");
            break;
        }
    }
}

/// 模型请求里的工具结果文字（历史回放：Api 消息的 User 角色带工具结果块）。
fn tool_texts_of_request(request: &nibi_kernel_api::model::ModelRequest) -> Vec<String> {
    request
        .messages
        .iter()
        .filter(|message| message.role == nibi_kernel_api::model::ApiRole::User)
        .flat_map(|message| {
            message
                .content
                .iter()
                .filter_map(|api| match &api.block {
                    ContentBlock::Text { text } => Some(text.clone()),
                    ContentBlock::ToolResult { content, .. } => Some(
                        content
                            .iter()
                            .filter_map(|part| match part {
                                ToolResultContent::Text { text } => Some(text.as_str()),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join("
"),
                    ),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .collect()
}
