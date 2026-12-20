//! W0-10：fake `nibi-rs app-server --stdio` 契约测试。
//!
//! 同一个测试可执行文件双身份运行：
//! - 普通启动（`cargo test`）时是测试运行器，逐项执行契约用例；
//! - 被 [`KernelClient::spawn_with_binary`] 以 `app-server --stdio --surface desktop`
//!   拉起时进入 fake kernel 模式，从 stdin 读 NDJSON、向 stdout 写响应与通知。
//!
//! fake kernel 的场景由工作区目录里的 `fake-scenario.json` 决定（工作区即子进程 cwd），
//! 因此不同用例可并行使用各自的场景，不依赖进程级环境变量。

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use nibi_desktop_gpui::app_control::{
    AppControlAction, AppControlBridge, AppControlDispatcher, ok_result,
};
use nibi_desktop_gpui::kernel::{CommandQueryResult, KernelClient, KernelEvent, SendTextExtras};
use nibi_desktop_gpui::reverse::ReverseRouter;
use serde_json::{Value, json};
use smol::channel::Receiver;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|arg| arg == "--stdio") {
        run_fake_kernel();
        return ExitCode::SUCCESS;
    }

    let tests: &[(&str, fn())] = &[
        (
            "protocol_round_trip_frames_fragments_deltas_reverse_requests_and_cas",
            protocol_round_trip_frames_fragments_deltas_reverse_requests_and_cas,
        ),
        (
            "generate_text_timeout_cancel_and_graceful_shutdown",
            generate_text_timeout_cancel_and_graceful_shutdown,
        ),
        (
            "crash_reports_closed_and_new_client_reconnects",
            crash_reports_closed_and_new_client_reconnects,
        ),
        (
            "reverse_request_router_answers_host_protocol_methods",
            reverse_request_router_answers_host_protocol_methods,
        ),
        (
            "app_control_bridge_routes_kernel_reverse_request",
            app_control_bridge_routes_kernel_reverse_request,
        ),
        (
            "worktree_contract_capabilities_release_and_command_query",
            worktree_contract_capabilities_release_and_command_query,
        ),
        (
            "lifecycle_get_state_ensure_ready_stop_and_restart_contract",
            lifecycle_get_state_ensure_ready_stop_and_restart_contract,
        ),
    ];
    let mut failures = 0usize;
    for (name, test) in tests {
        match std::panic::catch_unwind(test) {
            Ok(()) => println!("test {name} ... ok"),
            Err(_) => {
                failures += 1;
                println!("test {name} ... FAILED");
            }
        }
    }
    if failures > 0 {
        println!(
            "fake kernel contract tests: {} passed; {failures} failed",
            tests.len() - failures
        );
        ExitCode::FAILURE
    } else {
        println!(
            "fake kernel contract tests: {} passed; 0 failed",
            tests.len()
        );
        ExitCode::SUCCESS
    }
}

fn temp_workspace(label: &str, scenario: Value) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "nibi-fake-kernel-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp workspace");
    write_scenario(&dir, &scenario);
    dir
}

fn write_scenario(workspace: &Path, scenario: &Value) {
    std::fs::write(workspace.join("fake-scenario.json"), scenario.to_string())
        .expect("write fake scenario");
}

fn wait_for_events(
    receiver: &Receiver<KernelEvent>,
    timeout: Duration,
    done: impl Fn(&[KernelEvent]) -> bool,
) -> Vec<KernelEvent> {
    let deadline = Instant::now() + timeout;
    let mut events = Vec::new();
    loop {
        while let Ok(event) = receiver.try_recv() {
            events.push(event);
        }
        if done(&events) {
            return events;
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for kernel events; got {events:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn protocol_round_trip_frames_fragments_deltas_reverse_requests_and_cas() {
    let workspace = temp_workspace("basic", json!({"scenario": "basic"}));
    let binary = std::env::current_exe().expect("current exe");
    let client = KernelClient::spawn_with_binary(&binary, &workspace).expect("spawn fake kernel");
    let events = client.events();

    let sessions = client.list_sessions(&workspace).expect("list sessions");
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0].id, "s1");
    assert_eq!(sessions[1].title, "Second");

    // 反向请求：fake 在 session/list 后发 session/readReplyLanguage，客户端读线程应答；
    // 用 test/reverseProbe 轮询 fake 记录到的应答。
    let deadline = Instant::now() + Duration::from_secs(2);
    let reverse_reply = loop {
        let probe = client
            .request("test/reverseProbe", json!({}))
            .expect("reverse probe");
        if probe["answer"].is_object() {
            break probe["answer"].clone();
        }
        assert!(
            Instant::now() < deadline,
            "fake kernel did not record reverse reply: {probe}"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(reverse_reply["id"], json!(9001));
    assert!(
        reverse_reply["result"].get("language").is_some(),
        "reverse reply lacks result.language: {reverse_reply}"
    );

    let ack = client
        .subscribe_conversation(&workspace, "s1", None)
        .expect("subscribe conversation");
    assert_eq!(ack.subscription_id, "sub-1");
    assert_eq!(ack.log_epoch, "epoch-1");
    assert_eq!(ack.mode, "snapshot");

    let range = client.rows_range("s1", Some(1), 20).expect("rows range");
    assert_eq!(range["rows"][0]["rowId"], json!(0));
    assert_eq!(range["echo"]["beforeRowId"], json!(1));
    assert_eq!(range["echo"]["sessionId"], json!("s1"));

    let reconciled = client
        .reconcile_sessions(&workspace, &["s1".to_owned(), "ghost".to_owned()])
        .expect("reconcile");
    assert_eq!(reconciled.len(), 2);
    assert!(reconciled[0].exists && !reconciled[0].deleted);
    assert!(!reconciled[1].exists && reconciled[1].deleted);

    let index_ack = client
        .subscribe_sessions_index(&workspace)
        .expect("subscribe sessions index");
    assert_eq!(index_ack.subscription_id, "idx-1");

    let resynced = client
        .resync_conversation("s1", "sub-1", Some(("epoch-1", 6)), false)
        .expect("resync");
    assert_eq!(resynced.log_epoch, "epoch-2");

    let unsubscribed = client
        .unsubscribe_conversation("s1", "sub-1")
        .expect("unsubscribe");
    assert_eq!(unsubscribed["ok"], json!(true));

    let accepted = client
        .send_queued_now("s1", "q1", None, 7)
        .expect("cas accepted");
    assert_eq!(accepted["status"], json!("accepted"));
    let stale = client
        .send_queued_now("s1", "q1", None, 6)
        .expect_err("cas stale must fail");
    assert!(stale.contains("立即发送队列项被拒（stale）"), "{stale}");
    assert!(stale.contains("base revision stale"), "{stale}");

    let generated = client
        .generate_text(
            &workspace,
            ("provider-a", "model-b", Some("high")),
            "rewrite this draft",
            "prompt_enhance",
            "op-1",
            Some("s1"),
        )
        .expect("generate text");
    assert_eq!(generated, "generated");
    let last_generate = client
        .request("test/lastGenerate", json!({}))
        .expect("last generate params");
    assert_eq!(
        last_generate["selection"]["providerId"],
        json!("provider-a")
    );
    assert_eq!(last_generate["selection"]["modelId"], json!("model-b"));
    assert_eq!(
        last_generate["selection"]["options"]["reasoningLevel"],
        json!("high")
    );
    assert_eq!(last_generate["prompt"], json!("rewrite this draft"));
    assert_eq!(last_generate["querySource"], json!("prompt_enhance"));
    assert_eq!(last_generate["operationId"], json!("op-1"));
    assert_eq!(last_generate["sessionId"], json!("s1"));

    // W1-07：提交/编辑/目标/停止命令的缺失字段（delivery、模型、模式、计划、引用、执行 ID）。
    let quotes = [json!({"text": "quoted", "comment": "note"})];
    let attachment = [json!({
        "ref": "nibi-artifact://fake-upload",
        "fileName": "a.txt",
        "mime": "text/plain",
        "bytes": 3
    })];
    client
        .send_text(
            "s1",
            "hello",
            &attachment,
            SendTextExtras {
                shared_context_id: Some("ctx-1"),
                held_queue_disposition: Some("keepQueueAndSend"),
                expected_held_queue_item_ids: Some(&["q1".to_owned()]),
                conversation_quotes: &quotes,
                requested_delivery: Some("startNow"),
                mode: Some("build"),
                plan_enabled: Some(true),
                model_selection: Some(("provider-a", "model-b", "high")),
                ..SendTextExtras::default()
            },
        )
        .expect("send text");
    let last = client
        .request("test/lastCommand", json!({}))
        .expect("last command");
    assert_eq!(last["type"], json!("sendText"));
    let payload = &last["payload"];
    assert_eq!(payload["requestedDelivery"], json!("startNow"));
    assert_eq!(payload["mode"], json!("build"));
    assert_eq!(payload["planEnabled"], json!(true));
    assert_eq!(payload["modelSelection"]["providerId"], json!("provider-a"));
    assert_eq!(payload["modelSelection"]["modelId"], json!("model-b"));
    assert_eq!(
        payload["modelSelection"]["options"]["reasoningLevel"],
        json!("high")
    );
    assert_eq!(payload["conversationQuotes"][0]["text"], json!("quoted"));
    assert_eq!(
        payload["attachments"][0]["ref"],
        json!("nibi-artifact://fake-upload")
    );
    assert_eq!(payload["context_refs"][0]["context_id"], json!("ctx-1"));
    assert_eq!(payload["heldQueueDisposition"], json!("keepQueueAndSend"));
    assert_eq!(payload["expectedHeldQueueItemIds"][0], json!("q1"));

    // W2-06：自动化派发透传 automationId / botDeliveryTarget / toolDisallowlist。
    let tools = vec![
        "CronCreate".to_owned(),
        "CronUpdate".to_owned(),
        "CronDelete".to_owned(),
    ];
    let bot_target = json!({"kind": "bot", "platform": "qq", "conversationId": "c1"});
    client
        .send_text(
            "s1",
            "scheduled prompt",
            &[],
            SendTextExtras {
                automation_id: Some("automation-1"),
                bot_delivery_target: Some(&bot_target),
                tool_disallowlist: Some(&tools),
                mode: Some("plan"),
                plan_enabled: Some(true),
                model_selection: Some(("provider-a", "model-b", "high")),
                ..SendTextExtras::default()
            },
        )
        .expect("send automation text");
    let last = client
        .request("test/lastCommand", json!({}))
        .expect("last automation command");
    assert_eq!(last["type"], json!("sendText"));
    let payload = &last["payload"];
    assert_eq!(payload["automationId"], json!("automation-1"));
    assert_eq!(payload["botDeliveryTarget"], bot_target);
    assert_eq!(
        payload["toolDisallowlist"],
        json!(["CronCreate", "CronUpdate", "CronDelete"])
    );
    assert_eq!(payload["mode"], json!("plan"));
    assert_eq!(payload["planEnabled"], json!(true));
    assert_eq!(payload["modelSelection"]["providerId"], json!("provider-a"));

    let created = client
        .create_session(
            &workspace,
            "first",
            Some(("provider-a", "model-b", "high")),
            &attachment,
            &["/extra".to_owned()],
            "build",
            true,
        )
        .expect("create session");
    assert_eq!(created, "new-session");
    let last = client
        .request("test/lastCommand", json!({}))
        .expect("last command");
    assert_eq!(last["type"], json!("createSession"));
    assert_eq!(last["payload"]["firstInput"]["mode"], json!("build"));
    assert_eq!(last["payload"]["firstInput"]["planEnabled"], json!(true));
    assert_eq!(
        last["payload"]["firstInput"]["modelSelection"]["providerId"],
        json!("provider-a")
    );
    assert_eq!(last["payload"]["additionalDirectories"][0], json!("/extra"));

    client
        .edit_user_query(
            "s1",
            (3, "m3"),
            "edited",
            Some(&[]),
            &quotes,
            Some(("provider-a", "model-b", "low")),
            2,
            "epoch-1",
        )
        .expect("edit user query");
    let last = client
        .request("test/lastCommand", json!({}))
        .expect("last command");
    assert_eq!(last["type"], json!("editUserQuery"));
    assert!(last["payload"]["attachments"].is_array());
    assert_eq!(
        last["payload"]["attachments"].as_array().map(Vec::len),
        Some(0)
    );
    assert_eq!(
        last["payload"]["conversationQuotes"][0]["text"],
        json!("quoted")
    );
    assert_eq!(
        last["payload"]["modelSelection"]["modelId"],
        json!("model-b")
    );

    client
        .edit_queue_item(
            "s1",
            "q1",
            "updated",
            "editor-1",
            &quotes,
            Some(("provider-a", "model-b", "low")),
            Some("edit"),
            Some(false),
        )
        .expect("edit queue item");
    let last = client
        .request("test/lastCommand", json!({}))
        .expect("last command");
    assert_eq!(last["type"], json!("editQueueItem"));
    assert_eq!(last["payload"]["editorId"], json!("editor-1"));
    assert_eq!(last["payload"]["mode"], json!("edit"));
    assert_eq!(last["payload"]["planEnabled"], json!(false));
    assert_eq!(
        last["payload"]["conversationQuotes"][0]["text"],
        json!("quoted")
    );
    assert_eq!(
        last["payload"]["modelSelection"]["modelId"],
        json!("model-b")
    );

    client
        .send_goal_command(
            "s1",
            "objective",
            "display",
            None,
            None,
            Some(("provider-a", "model-b", "low")),
            Some("guarded"),
            Some(false),
        )
        .expect("send goal command");
    let last = client
        .request("test/lastCommand", json!({}))
        .expect("last command");
    assert_eq!(last["type"], json!("sendGoalCommand"));
    assert_eq!(last["payload"]["mode"], json!("guarded"));
    assert_eq!(last["payload"]["planEnabled"], json!(false));
    assert_eq!(
        last["payload"]["modelSelection"]["modelId"],
        json!("model-b")
    );

    client
        .send_queued_now("s1", "q1", Some(("provider-a", "model-b", "high")), 7)
        .expect("send queued now with model");
    let last = client
        .request("test/lastCommand", json!({}))
        .expect("last command");
    assert_eq!(
        last["payload"]["modelSelection"]["modelId"],
        json!("model-b")
    );

    client
        .stop_session_with_execution("s1", Some("exec-9"))
        .expect("stop with execution id");
    let last = client
        .request("test/lastCommand", json!({}))
        .expect("last command");
    assert_eq!(last["type"], json!("stop"));
    assert_eq!(
        last["payload"]["expectedForegroundExecutionId"],
        json!("exec-9")
    );

    let begin = client
        .attachment_begin("upload-1", "s1", "a.txt", "text/plain", 3, 1, "sha256:abc")
        .expect("attachment begin");
    assert_eq!(begin["state"], json!("staging"));
    let chunk = client
        .attachment_chunk("upload-1", "s1", 0, "YWJj")
        .expect("attachment chunk");
    assert_eq!(chunk["nextChunkIndex"], json!(1));
    let commit = client
        .attachment_commit("upload-1", "s1")
        .expect("attachment commit");
    assert_eq!(commit["ref"], json!("nibi-artifact://fake-upload"));
    client
        .attachment_abort("upload-1", "s1")
        .expect("attachment abort");

    let collected = wait_for_events(&events, Duration::from_secs(2), |events| {
        let frames: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                KernelEvent::Frame {
                    from_seq, to_seq, ..
                } => Some((*from_seq, *to_seq)),
                _ => None,
            })
            .collect();
        frames.contains(&(1, 2))
            && frames.contains(&(3, 4))
            && frames.contains(&(5, 6))
            && events
                .iter()
                .any(|event| matches!(event, KernelEvent::Lifecycle { .. }))
            && events
                .iter()
                .any(|event| matches!(event, KernelEvent::Telemetry { .. }))
            && events
                .iter()
                .any(|event| matches!(event, KernelEvent::StorageState { .. }))
    });
    let snapshot_frame = collected
        .iter()
        .find(|event| {
            matches!(
                event,
                KernelEvent::Frame {
                    from_seq: 1,
                    to_seq: 2,
                    ..
                }
            )
        })
        .expect("snapshot frame");
    let KernelEvent::Frame { payload, .. } = snapshot_frame else {
        unreachable!();
    };
    assert_eq!(payload["kind"], json!("snapshot"));
    assert_eq!(payload["snapshot"]["meta"]["title"], json!("First"));

    let fragmented = collected
        .iter()
        .find(|event| {
            matches!(
                event,
                KernelEvent::Frame {
                    from_seq: 3,
                    to_seq: 4,
                    ..
                }
            )
        })
        .expect("fragmented delta frame");
    let KernelEvent::Frame { payload, .. } = fragmented else {
        unreachable!();
    };
    assert_eq!(payload["kind"], json!("deltas"));
    assert_eq!(payload["deltas"][0]["row"]["rowId"], json!(2));
    assert_eq!(payload["deltas"][0]["row"]["text"], json!("world"));

    let appended = collected
        .iter()
        .find(|event| {
            matches!(
                event,
                KernelEvent::Frame {
                    from_seq: 5,
                    to_seq: 6,
                    ..
                }
            )
        })
        .expect("complete delta frame");
    let KernelEvent::Frame { payload, .. } = appended else {
        unreachable!();
    };
    assert_eq!(payload["deltas"][0]["append"], json!("!"));

    let lifecycle = collected
        .iter()
        .find_map(|event| match event {
            KernelEvent::Lifecycle {
                session_id,
                payload,
            } => Some((session_id.clone(), payload.clone())),
            _ => None,
        })
        .expect("lifecycle event");
    assert_eq!(lifecycle.0, "s1");
    assert_eq!(lifecycle.1["state"], json!("ready"));

    drop(client);
    let _ = std::fs::remove_dir_all(&workspace);
}

fn worktree_contract_capabilities_release_and_command_query() {
    let workspace = temp_workspace("worktree", json!({"scenario": "worktree"}));
    let binary = std::env::current_exe().expect("current exe");
    let client = KernelClient::spawn_with_binary(&binary, &workspace).expect("spawn fake kernel");

    let capabilities = client.runtime_capabilities().expect("runtime capabilities");
    assert_eq!(capabilities["worktreeCwd"], json!(true));

    let released = client
        .release_sessions_under_directory("/data/.nibi/worktrees/0a1f/repo")
        .expect("release under directory");
    assert_eq!(released.released, vec!["s0".to_owned()]);
    assert!(released.busy.is_empty());
    let last_release = client
        .request("test/lastRelease", json!({}))
        .expect("last release");
    assert_eq!(
        last_release["directory"],
        json!("/data/.nibi/worktrees/0a1f/repo")
    );

    let query = client
        .query_command_result(Some("parent-1"), "cmd-unknown")
        .expect("query unknown");
    assert_eq!(query, CommandQueryResult::Unknown);

    let ack = client
        .send_v4_command_raw(
            "cmd-fork",
            Some("parent-1"),
            "forkAssistant",
            json!({
                "target": {"rowId": 3, "entityId": "entity-3"},
                "targetCwd": {
                    "cwd": "/data/.nibi/worktrees/0a1f/repo",
                    "childSessionId": "child-1",
                    "worktreeCreation": {
                        "path": "/data/.nibi/worktrees/0a1f/repo",
                        "sha": "abc123",
                        "ref": "main",
                        "output": "created"
                    }
                }
            }),
            Some(9),
            Some("epoch-7"),
        )
        .expect("fork assistant with worktree");
    assert_eq!(ack["status"], json!("accepted"));
    assert_eq!(ack["result"]["sessionId"], json!("child-1"));
    let last = client
        .request("test/lastCommand", json!({}))
        .expect("last command");
    assert_eq!(last["type"], json!("forkAssistant"));
    assert_eq!(last["sessionId"], json!("parent-1"));
    assert_eq!(last["baseRevision"], json!(9));
    assert_eq!(last["baseLogEpoch"], json!("epoch-7"));
    assert_eq!(
        last["payload"]["targetCwd"]["worktreeCreation"]["ref"],
        json!("main")
    );

    let busy_workspace = temp_workspace("release-busy", json!({"scenario": "release-busy"}));
    let busy_client =
        KernelClient::spawn_with_binary(&binary, &busy_workspace).expect("spawn busy fake");
    let busy = busy_client
        .release_sessions_under_directory("/data/.nibi/worktrees/0b2c/repo")
        .expect("release busy");
    assert!(busy.released.is_empty());
    assert_eq!(busy.busy, vec!["s1".to_owned()]);

    let accepted_workspace =
        temp_workspace("query-accepted", json!({"scenario": "query-accepted"}));
    let accepted_client =
        KernelClient::spawn_with_binary(&binary, &accepted_workspace).expect("spawn query fake");
    match accepted_client
        .query_command_result(Some("parent-1"), "cmd-accepted")
        .expect("query accepted")
    {
        CommandQueryResult::Ack(ack) => {
            assert_eq!(ack["result"]["sessionId"], json!("queried-session"));
        }
        other => panic!("expected ack, got {other:?}"),
    }
}

fn lifecycle_get_state_ensure_ready_stop_and_restart_contract() {
    let workspace = temp_workspace("lifecycle", json!({"scenario": "basic"}));
    let binary = std::env::current_exe().expect("current exe");
    let client = KernelClient::spawn_with_binary(&binary, &workspace).expect("spawn fake kernel");

    let snapshot = client
        .session_lifecycle_state("s1")
        .expect("getState snapshot");
    assert_eq!(snapshot.session_id, "s1");
    assert_eq!(snapshot.state, "ready");
    assert_eq!(snapshot.generation, 1);
    assert_eq!(snapshot.revision, 2);
    assert_eq!(snapshot.last_error, None);
    assert!(snapshot.is_ready());

    let missing = client
        .session_lifecycle_state("missing")
        .expect_err("missing session must fail");
    assert!(missing.contains("Session unavailable"), "{missing}");

    client.ensure_session_ready("s1").expect("ensureReady");
    client.stop_session_runtime("s1").expect("stop");
    client.restart_session_lifecycle("s1").expect("restart");

    let calls = client
        .request("test/lifecycleCalls", json!({}))
        .expect("lifecycle calls probe");
    let calls = calls["calls"].as_array().expect("calls array");
    let methods: Vec<&str> = calls
        .iter()
        .filter_map(|call| call["method"].as_str())
        .collect();
    assert_eq!(
        methods,
        vec![
            "session/lifecycle/getState",
            "session/lifecycle/getState",
            "session/lifecycle/ensureReady",
            "session/lifecycle/stop",
            "session/lifecycle/restart",
        ]
    );
    for (index, call) in calls.iter().enumerate() {
        assert!(
            call["params"].get("workspace").is_none(),
            "lifecycle calls rely on persisted workspace: {call}"
        );
        let expected_id = if index == 1 { "missing" } else { "s1" };
        assert_eq!(call["params"]["sessionId"], json!(expected_id));
    }

    client
        .subscribe_conversation(&workspace, "s1", Some(("epoch-1", 42)))
        .expect("subscribe with resume base");
    let last_subscribe = client
        .request("test/lastSubscribe", json!({}))
        .expect("last subscribe probe");
    assert_eq!(last_subscribe["topic"], json!("conversation/s1"));
    assert_eq!(
        last_subscribe["base"],
        json!({"logEpoch": "epoch-1", "seq": 42})
    );
    client.shutdown();
    let _ = std::fs::remove_dir_all(&workspace);
}

fn generate_text_timeout_cancel_and_graceful_shutdown() {
    let workspace = temp_workspace(
        "timeout",
        json!({"scenario": "basic", "exitMarker": "exited-by-eof.txt"}),
    );
    let binary = std::env::current_exe().expect("current exe");
    let client = KernelClient::spawn_with_binary(&binary, &workspace).expect("spawn fake kernel");

    let timed_out = client
        .request_with_timeout(
            "workspace/generateText",
            json!({
                "operationId": "hang",
                "prompt": "never answered",
            }),
            Duration::from_millis(120),
        )
        .expect_err("request should time out");
    assert!(
        timed_out.contains("等待内核响应超时：workspace/generateText"),
        "{timed_out}"
    );

    let cancel = client.cancel_generate_text("hang").expect("cancel first");
    assert_eq!(cancel["cancelled"], json!(true));
    let cancel_again = client.cancel_generate_text("hang").expect("cancel second");
    assert_eq!(cancel_again["cancelled"], json!(false));

    let started = Instant::now();
    client.shutdown_gracefully(Duration::from_secs(2));
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(1),
        "graceful shutdown should wait for EOF exit, took {elapsed:?}"
    );
    let marker = workspace.join("exited-by-eof.txt");
    assert!(
        marker.is_file(),
        "fake kernel should observe stdin EOF and exit cleanly"
    );

    let _ = std::fs::remove_dir_all(&workspace);
}

fn crash_reports_closed_and_new_client_reconnects() {
    let workspace = temp_workspace("crash", json!({"scenario": "crash"}));
    let binary = std::env::current_exe().expect("current exe");
    let client = KernelClient::spawn_with_binary(&binary, &workspace).expect("spawn fake kernel");
    let events = client.events();

    let started = Instant::now();
    let error = client
        .list_sessions(&workspace)
        .expect_err("crashed kernel must fail pending request");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "pending request should fail immediately on kernel exit"
    );
    assert!(error.contains("连接已关闭"), "{error}");
    wait_for_events(&events, Duration::from_secs(2), |events| {
        events
            .iter()
            .any(|event| matches!(event, KernelEvent::Exited(_)))
    });
    drop(client);

    write_scenario(&workspace, &json!({"scenario": "basic"}));
    let reconnected =
        KernelClient::spawn_with_binary(&binary, &workspace).expect("respawn fake kernel");
    let sessions = reconnected
        .list_sessions(&workspace)
        .expect("list sessions after reconnect");
    assert_eq!(sessions.len(), 2);
    drop(reconnected);
    let _ = std::fs::remove_dir_all(&workspace);
}

fn reverse_request_router_answers_host_protocol_methods() {
    let workspace = temp_workspace("reverse", json!({"scenario": "reverse"}));
    let binary = std::env::current_exe().expect("current exe");
    let client = KernelClient::spawn_with_binary(&binary, &workspace).expect("spawn fake kernel");
    let fired = client
        .request("test/fireReverseBurst", json!({}))
        .expect("fire reverse burst");
    assert_eq!(fired["sent"], json!(true));

    let deadline = Instant::now() + Duration::from_secs(3);
    let answers = loop {
        let probe = client
            .request("test/reverseBurstProbe", json!({}))
            .expect("reverse burst probe");
        let answers = probe["answers"].as_object().cloned().unwrap_or_default();
        if answers.len() >= 8 {
            break answers;
        }
        assert!(
            Instant::now() < deadline,
            "fake kernel did not collect reverse replies: {probe}"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let reply = |id: &str| {
        answers
            .get(id)
            .unwrap_or_else(|| panic!("missing answer {id}"))
    };

    let preferences = reply("9101");
    assert!(preferences.get("error").is_none(), "{preferences}");
    assert!(preferences["result"]["nativeSearchEnhancementsEnabled"].is_boolean());
    assert_eq!(preferences["result"]["additionalDirectories"], json!([]));

    assert_eq!(
        reply("9102")["result"],
        json!({"kind": "built-in-fallback"})
    );
    assert_eq!(reply("9103")["result"], json!({"browsers": []}));
    assert_eq!(reply("9104")["result"]["ok"], json!(false));
    assert_eq!(
        reply("9104")["result"]["error"]["code"],
        json!("backend_unavailable")
    );
    assert_eq!(reply("9104")["result"]["elapsedMs"], json!(0));
    assert_eq!(reply("9105")["result"]["ok"], json!(false));
    assert_eq!(
        reply("9105")["result"]["error"]["code"],
        json!("unavailable")
    );
    assert_eq!(reply("9106")["error"]["code"], json!(-32603));
    assert_eq!(reply("9107")["error"]["code"], json!(-32601));
    assert_eq!(reply("9108")["error"]["code"], json!(-32602));

    drop(client);
    let _ = std::fs::remove_dir_all(&workspace);
}

fn app_control_bridge_routes_kernel_reverse_request() {
    let workspace = temp_workspace("app-control", json!({"scenario": "reverse"}));
    let binary = std::env::current_exe().expect("current exe");
    let (bridge, inbox) = AppControlBridge::channel(Duration::from_secs(2));
    let (seen_tx, seen_rx) = std::sync::mpsc::channel();
    let ui = std::thread::spawn(move || {
        while let Ok(call) = inbox.recv_blocking() {
            let response = match call.request().action.clone() {
                AppControlAction::ListProjects { query } => {
                    seen_tx.send(query).expect("record query");
                    ok_result(json!({
                        "projects": [{
                            "project": {"kind": "app", "projectId": "proj-1"},
                            "title": "Alpha"
                        }],
                        "searchScope": {
                            "scopes": [{"kind": "app", "scope": "host"}],
                            "unavailableSources": []
                        }
                    }))
                }
                _ => ok_result(json!({})),
            };
            call.respond(response);
        }
    });
    let dispatcher: Arc<dyn AppControlDispatcher> = bridge;
    let router = Arc::new(ReverseRouter::with_app_control(Some(dispatcher)));
    let client = KernelClient::spawn_with_binary_and_router(&binary, &workspace, router)
        .expect("spawn fake kernel with app control dispatcher");
    let fired = client
        .request("test/fireReverseBurst", json!({}))
        .expect("fire reverse burst");
    assert_eq!(fired["sent"], json!(true));

    let deadline = Instant::now() + Duration::from_secs(3);
    let answer = loop {
        let probe = client
            .request("test/reverseBurstProbe", json!({}))
            .expect("reverse burst probe");
        if let Some(answer) = probe["answers"].get("9105") {
            break answer.clone();
        }
        assert!(
            Instant::now() < deadline,
            "fake kernel did not collect appControl reply: {probe}"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(answer["result"]["ok"], json!(true), "{answer}");
    assert_eq!(
        answer["result"]["result"]["projects"][0]["title"],
        json!("Alpha")
    );
    assert_eq!(
        seen_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("ui saw request"),
        Some("alpha".to_owned())
    );
    client.shutdown();
    ui.join().expect("ui thread");
    let _ = std::fs::remove_dir_all(&workspace);
}

// ---------------------------------------------------------------------------
// fake kernel（子进程模式）
// ---------------------------------------------------------------------------

struct FakeState {
    scenario: String,
    exit_marker: Option<String>,
    reverse_reply: Option<Value>,
    reverse_replies: BTreeMap<String, Value>,
    operations: BTreeMap<String, bool>,
    last_generate: Option<Value>,
    last_command: Option<Value>,
    last_release: Option<Value>,
    last_subscribe: Option<Value>,
    lifecycle_calls: Vec<Value>,
}

fn run_fake_kernel() {
    let config = std::fs::read_to_string("fake-scenario.json")
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or_else(|| json!({"scenario": "basic"}));
    let mut state = FakeState {
        scenario: config["scenario"].as_str().unwrap_or("basic").to_owned(),
        exit_marker: config["exitMarker"].as_str().map(str::to_owned),
        reverse_reply: None,
        reverse_replies: BTreeMap::new(),
        operations: BTreeMap::new(),
        last_generate: None,
        last_command: None,
        last_release: None,
        last_subscribe: None,
        lifecycle_calls: Vec::new(),
    };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if message.get("method").and_then(Value::as_str).is_none() {
            if let Some(id) = message.get("id").and_then(Value::as_u64) {
                state
                    .reverse_replies
                    .insert(id.to_string(), message.clone());
                if id == 9001 {
                    state.reverse_reply = Some(message);
                }
            }
            continue;
        }
        let method = message["method"].as_str().unwrap_or_default().to_owned();
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        handle_fake_request(&mut state, &method, &id, &params, &mut stdout);
    }
    if let Some(marker) = &state.exit_marker {
        let _ = std::fs::write(marker, b"eof");
    }
}

fn fake_send(stdout: &mut std::io::Stdout, value: &Value) {
    let _ = writeln!(stdout, "{value}");
    let _ = stdout.flush();
}

fn respond(stdout: &mut std::io::Stdout, id: &Value, result: Value) {
    fake_send(stdout, &json!({"id": id, "result": result}));
}

fn respond_error(stdout: &mut std::io::Stdout, id: &Value, code: i64, message: &str) {
    fake_send(
        stdout,
        &json!({"id": id, "error": {"code": code, "message": message}}),
    );
}

fn handle_fake_request(
    state: &mut FakeState,
    method: &str,
    id: &Value,
    params: &Value,
    stdout: &mut std::io::Stdout,
) {
    if state.scenario == "crash" && method == "session/list" {
        std::process::exit(1);
    }
    match method {
        "session/list" => {
            respond(
                stdout,
                id,
                json!({"sessions": [
                    {"sessionId": "s1", "title": "First", "phase": "idle"},
                    {"sessionId": "s2", "title": "Second", "phase": "running", "lastActivityAt": 1700000000000u64}
                ]}),
            );
            fake_send(
                stdout,
                &json!({
                    "id": 9001,
                    "method": "session/readReplyLanguage",
                    "params": {"sessionId": "s1"}
                }),
            );
        }
        "test/reverseProbe" => {
            respond(stdout, id, json!({"answer": state.reverse_reply}));
        }
        "test/fireReverseBurst" => {
            fake_send(
                stdout,
                &json!({
                    "id": 9101,
                    "method": "session/requestRuntimePreferences",
                    "params": {"sessionId": "s1", "scope": "runtime-materialization"}
                }),
            );
            fake_send(
                stdout,
                &json!({
                    "id": 9102,
                    "method": "subagents/readRuntimeConfig",
                    "params": {"sessionId": "s1"}
                }),
            );
            fake_send(
                stdout,
                &json!({
                    "id": 9103,
                    "method": "interaction/browserList",
                    "params": {
                        "requestId": "b1",
                        "sessionId": "s1",
                        "workspaceKey": "/w",
                        "workspacePath": "/w",
                        "clientMode": "desktop-continuous",
                        "sessionContext": "live"
                    }
                }),
            );
            fake_send(
                stdout,
                &json!({
                    "id": 9104,
                    "method": "interaction/browserExecute",
                    "params": {
                        "requestId": "b2",
                        "sessionId": "s1",
                        "command": {"method": "getState"}
                    }
                }),
            );
            fake_send(
                stdout,
                &json!({
                    "id": 9105,
                    "method": "appControl/listProjects",
                    "params": {
                        "callerSessionId": "caller",
                        "callId": "call-1",
                        "workspacePath": "/w",
                        "input": {"query": "alpha"}
                    }
                }),
            );
            fake_send(
                stdout,
                &json!({
                    "id": 9106,
                    "method": "topic/resource/read",
                    "params": {
                        "requestId": "t1",
                        "taskId": "task",
                        "inputId": "in",
                        "authorizationId": "auth",
                        "messageId": "m",
                        "resourceIndex": 0
                    }
                }),
            );
            fake_send(
                stdout,
                &json!({"id": 9107, "method": "unknown/method", "params": {}}),
            );
            fake_send(
                stdout,
                &json!({
                    "id": 9108,
                    "method": "interaction/requestProviderRuntimeHeaders",
                    "params": {}
                }),
            );
            respond(stdout, id, json!({"sent": true}));
        }
        "test/reverseBurstProbe" => {
            respond(stdout, id, json!({"answers": state.reverse_replies}));
        }
        "test/lastGenerate" => {
            respond(
                stdout,
                id,
                state.last_generate.clone().unwrap_or(Value::Null),
            );
        }
        "test/lastCommand" => {
            respond(
                stdout,
                id,
                state.last_command.clone().unwrap_or(Value::Null),
            );
        }
        "runtime/capabilities" => {
            respond(
                stdout,
                id,
                json!({"worktreeCwd": state.scenario != "no-worktree"}),
            );
        }
        "session/releaseUnderDirectory" => {
            state.last_release = Some(params.clone());
            if state.scenario == "release-busy" {
                respond(stdout, id, json!({"released": [], "busy": ["s1"]}));
            } else {
                respond(stdout, id, json!({"released": ["s0"], "busy": []}));
            }
        }
        "v4/commands/query" => {
            if state.scenario == "query-accepted" {
                respond(
                    stdout,
                    id,
                    json!({"results": [{
                        "key": "query-key",
                        "result": {
                            "status": "accepted",
                            "result": {"type": "createSession", "sessionId": "queried-session"}
                        }
                    }]}),
                );
            } else {
                respond(
                    stdout,
                    id,
                    json!({"results": [{"key": "query-key", "result": "unknown"}]}),
                );
            }
        }
        "test/lastRelease" => {
            respond(
                stdout,
                id,
                state.last_release.clone().unwrap_or(Value::Null),
            );
        }
        "test/lastSubscribe" => {
            respond(
                stdout,
                id,
                state.last_subscribe.clone().unwrap_or(Value::Null),
            );
        }
        "test/lifecycleCalls" => {
            respond(stdout, id, json!({"calls": state.lifecycle_calls}));
        }
        "session/lifecycle/getState" => {
            state
                .lifecycle_calls
                .push(json!({"method": method, "params": params}));
            let session_id = params["sessionId"].as_str().unwrap_or_default();
            if session_id == "missing" {
                respond_error(stdout, id, -32000, "Session unavailable: missing");
            } else {
                respond(
                    stdout,
                    id,
                    json!({
                        "sessionId": session_id,
                        "state": "ready",
                        "generation": 1,
                        "revision": 2,
                        "lastError": null
                    }),
                );
            }
        }
        "session/lifecycle/ensureReady"
        | "session/lifecycle/stop"
        | "session/lifecycle/restart" => {
            state
                .lifecycle_calls
                .push(json!({"method": method, "params": params}));
            respond(stdout, id, json!({"completed": true}));
        }
        "v4/conversation/subscribe" => {
            state.last_subscribe = Some(params.clone());
            let topic = params["topic"].as_str().unwrap_or_default();
            if topic.starts_with("sessions-index/") {
                respond(
                    stdout,
                    id,
                    json!({"ack": {"subscriptionId": "idx-1", "mode": "snapshot", "logEpoch": "idx-epoch"}}),
                );
            } else {
                respond(
                    stdout,
                    id,
                    json!({"ack": {"subscriptionId": "sub-1", "mode": "snapshot", "logEpoch": "epoch-1"}}),
                );
                send_subscription_fixture(stdout);
            }
        }
        "v4/conversation/unsubscribe" => {
            respond(stdout, id, json!({"ok": true}));
        }
        "v4/conversation/resync" => {
            respond(
                stdout,
                id,
                json!({"ack": {"subscriptionId": "sub-1", "mode": "snapshot", "logEpoch": "epoch-2"}}),
            );
        }
        "v4/conversation/rowsRange" => {
            respond(
                stdout,
                id,
                json!({
                    "rows": [{"rowId": 0, "kind": "userInput", "text": "older"}],
                    "hasMore": false,
                    "echo": params,
                }),
            );
        }
        "v4/sessionsIndex/reconcile" => {
            respond(
                stdout,
                id,
                json!({"sessions": [
                    {"sessionId": "s1", "exists": true, "deleted": false},
                    {"sessionId": "ghost", "exists": false, "deleted": true}
                ]}),
            );
        }
        "v4/command" => {
            state.last_command = Some(params.clone());
            let command_type = params["type"].as_str().unwrap_or_default();
            if command_type == "sendQueuedNow" && params["baseRevision"].as_u64() != Some(7) {
                respond(
                    stdout,
                    id,
                    json!({
                        "status": "stale",
                        "reasonCode": "revision_mismatch",
                        "message": "base revision stale",
                    }),
                );
            } else if command_type == "createSession" {
                let session_id = params["payload"]["sessionId"]
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .unwrap_or("new-session");
                respond(
                    stdout,
                    id,
                    json!({
                        "status": "accepted",
                        "result": {"type": "createSession", "sessionId": session_id}
                    }),
                );
            } else if command_type == "forkAssistant" {
                let session_id = params["payload"]["targetCwd"]["childSessionId"]
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .unwrap_or("fork-session");
                respond(
                    stdout,
                    id,
                    json!({
                        "status": "accepted",
                        "result": {"type": "forkAssistant", "sessionId": session_id}
                    }),
                );
            } else {
                respond(stdout, id, json!({"status": "accepted"}));
            }
        }
        "v4/attachment/begin" => {
            respond(stdout, id, json!({"state": "staging", "nextChunkIndex": 0}));
        }
        "v4/attachment/chunk" => {
            let next = params["chunkIndex"].as_u64().unwrap_or(0) + 1;
            respond(
                stdout,
                id,
                json!({"uploadId": params["uploadId"], "nextChunkIndex": next}),
            );
        }
        "v4/attachment/commit" => {
            respond(stdout, id, json!({"ref": "nibi-artifact://fake-upload"}));
        }
        "v4/attachment/abort" => {
            respond(stdout, id, json!({}));
        }
        "workspace/generateText" => {
            state.last_generate = Some(params.clone());
            let operation_id = params["operationId"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            state.operations.insert(operation_id.clone(), false);
            if operation_id == "hang" {
                return;
            }
            respond(
                stdout,
                id,
                json!({
                    "text": "generated",
                    "modelSelection": {"providerId": "provider-a", "modelId": "model-b"},
                }),
            );
        }
        "workspace/cancelGenerateText" => {
            let operation_id = params["operationId"].as_str().unwrap_or_default();
            let cancelled = match state.operations.get_mut(operation_id) {
                Some(flag) if !*flag => {
                    *flag = true;
                    true
                }
                _ => false,
            };
            respond(stdout, id, json!({"cancelled": cancelled}));
        }
        _ => {
            respond_error(stdout, id, -32601, "Method not found");
        }
    }
}

fn send_subscription_fixture(stdout: &mut std::io::Stdout) {
    fake_send(
        stdout,
        &json!({"method": "startup/storageState", "params": {"phase": "ready"}}),
    );
    fake_send(
        stdout,
        &json!({
            "method": "session/lifecycle/changed",
            "params": {"sessionId": "s1", "state": "ready", "generation": 1, "revision": 2}
        }),
    );
    fake_send(
        stdout,
        &json!({
            "method": "v4/telemetry/event",
            "params": {"kind": "request", "eventId": "ev1", "sessionId": "s1"}
        }),
    );
    fake_send(
        stdout,
        &json!({
            "method": "v4/conversation/frame",
            "params": {
                "kind": "complete",
                "frame": {
                    "topic": "conversation/s1",
                    "subscriptionId": "sub-1",
                    "fromSeq": 1,
                    "toSeq": 2,
                    "sentAt": 1700000000000u64,
                    "payload": {
                        "kind": "snapshot",
                        "snapshot": {
                            "sessionId": "s1",
                            "seq": 2,
                            "logEpoch": "epoch-1",
                            "meta": {"title": "First"},
                            "control": {"phase": "idle"},
                            "config": {},
                            "availability": {},
                            "usage": {},
                            "inputRouting": {},
                            "queue": {},
                            "rows": {
                                "firstRowId": 1,
                                "window": [
                                    {"rowId": 1, "kind": "userInput", "text": "hello"}
                                ]
                            }
                        }
                    }
                }
            }
        }),
    );

    // 分片帧：乱序发送（先 index 1 再 index 0），验证 read_loop 的字节重组。
    let logical_frame = json!({
        "topic": "conversation/s1",
        "subscriptionId": "sub-1",
        "fromSeq": 3,
        "toSeq": 4,
        "sentAt": 1700000000001u64,
        "payload": {
            "kind": "deltas",
            "deltas": [{
                "op": "row.appended",
                "row": {"rowId": 2, "kind": "assistantText", "model": "m", "text": "world"}
            }]
        }
    });
    let bytes = logical_frame.to_string().into_bytes();
    let midpoint = bytes.len() / 2;
    let fragments = [&bytes[..midpoint], &bytes[midpoint..]];
    for index in [1usize, 0usize] {
        fake_send(
            stdout,
            &json!({
                "method": "v4/conversation/frame",
                "params": {
                    "kind": "fragment",
                    "logicalFrameId": "lf-1",
                    "fragmentCount": 2,
                    "fragmentIndex": index,
                    "dataBase64": STANDARD.encode(fragments[index]),
                }
            }),
        );
    }

    fake_send(
        stdout,
        &json!({
            "method": "v4/conversation/frame",
            "params": {
                "kind": "complete",
                "frame": {
                    "topic": "conversation/s1",
                    "subscriptionId": "sub-1",
                    "fromSeq": 5,
                    "toSeq": 6,
                    "sentAt": 1700000000002u64,
                    "payload": {
                        "kind": "deltas",
                        "deltas": [{"op": "row.delta", "rowId": 2, "path": "text", "append": "!"}]
                    }
                }
            }
        }),
    );
}
