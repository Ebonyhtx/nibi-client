//! 作者工具面的纯函数与契约测试（引擎在 sidecar，这里只测内核这一半）。

use nibi_kernel_api::ids::{MessageId, ToolUseId};
use nibi_kernel_api::message::{
    AssistantMessage, ContentBlock, Message, ToolResultContent, UserMessage, UserOrigin,
};
use serde_json::json;

use super::{amend_is_owned, iso_timestamp, skill_loaded_in};

fn assistant(calls: &[(&str, &str, serde_json::Value)]) -> Message {
    Message::Assistant(AssistantMessage {
        id: MessageId::new("m1"),
        content: calls
            .iter()
            .map(|(id, name, input)| ContentBlock::ToolUse {
                id: ToolUseId::new(*id),
                name: (*name).to_owned(),
                input: input.clone(),
            })
            .collect(),
        model: "test".to_owned(),
        stop_reason: None,
        usage: None,
    })
}

fn result(tool_use: &str, is_error: bool) -> Message {
    Message::User(UserMessage {
        id: MessageId::new("u1"),
        content: vec![ContentBlock::ToolResult {
            tool_use_id: ToolUseId::new(tool_use),
            content: vec![ToolResultContent::Text {
                text: "Launching skill".to_owned(),
            }],
            is_error,
        }],
        origin: UserOrigin::ToolResult {
            assistant: MessageId::new("m1"),
        },
    })
}

#[test]
fn the_skill_gate_reads_the_visible_history() {
    let called = vec![
        assistant(&[("t1", "Skill", json!({"skill": "dynamic-workflows"}))]),
        result("t1", false),
    ];
    assert!(skill_loaded_in(&called, "dynamic-workflows"));
    // 调用失败不算读过。
    assert!(!skill_loaded_in(
        &[
            assistant(&[("t1", "Skill", json!({"skill": "dynamic-workflows"}))]),
            result("t1", true),
        ],
        "dynamic-workflows"
    ));
    // 压缩后历史里没有那次调用：门重新关上。
    assert!(!skill_loaded_in(&called[1..], "dynamic-workflows"));
    // 别的 skill 不算。
    assert!(!skill_loaded_in(
        &[
            assistant(&[("t1", "Skill", json!({"name": "other"}))]),
            result("t1", false),
        ],
        "dynamic-workflows"
    ));
}

#[test]
fn owned_amend_matches_the_node_predicate() {
    assert!(amend_is_owned(&json!({
        "owned_by_this_session": true,
        "status": "running"
    })));
    assert!(!amend_is_owned(&json!({
        "owned_by_this_session": true,
        "stop_reason": "user"
    })));
    assert!(!amend_is_owned(&json!({
        "owned_by_this_session": true,
        "introduces_providers": ["other"]
    })));
    assert!(!amend_is_owned(&json!({"owned_by_this_session": false})));
}

#[test]
fn list_timestamps_match_node_date_to_iso_string() {
    assert_eq!(iso_timestamp(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(iso_timestamp(1_792_231_650_123), "2026-10-17T10:07:30.123Z");
    // 闰日。
    assert_eq!(iso_timestamp(1_709_164_800_000), "2024-02-29T00:00:00.000Z");
}

/// Eval/Resume 的模型入参必须被 Rust 的 schema 校验接受（真机 bug：它们曾共用空 schema，
/// `code`/`path`/`run_id` 都被判成「不认识的参数」，工具处理器根本没机会运行）。
#[test]
fn eval_and_resume_schemas_accept_their_real_fields() {
    use crate::validate::validate;
    use super::Kind;
    assert!(
        validate(
            "EvalWorkflowSnippet",
            &Kind::Eval.schema(),
            &json!({"code": "return 1;"})
        )
        .is_none()
    );
    assert!(
        validate(
            "EvalWorkflowSnippet",
            &Kind::Eval.schema(),
            &json!({"path": "snippet.ts", "timeoutMs": 5000})
        )
        .is_none()
    );
    assert!(
        validate(
            "ResumeWorkflowRun",
            &Kind::Resume.schema(),
            &json!({"run_id": "dwfrun-1"})
        )
        .is_none()
    );
    assert!(
        validate("ResumeWorkflowRun", &Kind::Resume.schema(), &json!({})).is_some()
    );
}

#[test]
fn list_rows_carry_the_node_attributes() {
    use nibi_kernel_api::workflow::WorkflowRunListRow;
    let row = WorkflowRunListRow {
        run_id: "dwfrun-1".to_owned(),
        name: None,
        script_text: Some("// probe\nreturn 1;".to_owned()),
        status: "completed".to_owned(),
        stop_reason: None,
        resumed_from: Some("dwfrun-0".to_owned()),
        superseded_by: None,
        parent_session_id: Some("s1".to_owned()),
        created_at: 1_792_231_650_000,
        updated_at: 1_792_231_651_000,
        spent_tokens: 7,
    };
    let value = super::run_row(&row, "s1", None);
    assert_eq!(value["label"], "// probe");
    assert_eq!(value["labelSource"], "script");
    assert_eq!(value["ownedByThisSession"], true);
    assert!(value.get("possiblyInterrupted").is_none());
    let line = super::run_line(&value);
    assert!(line.contains("label=\"// probe\""), "{line}");
    assert!(line.contains("label_source=\"script\""), "{line}");
    assert!(line.contains("owned_by_this_session=\"true\""), "{line}");
    assert!(line.contains("resumed_from=\"dwfrun-0\""), "{line}");
    assert!(line.contains("spent_tokens=\"7\""), "{line}");
    assert!(
        line.contains("created_at=\"2026-10-17T10:07:30.000Z\""),
        "{line}"
    );
}

/// `possiblyInterrupted`：在飞、不属于本会话，且不在同进程引擎的活 run 里才标注。
#[test]
fn possibly_interrupted_follows_the_live_run_registry() {
    use std::collections::HashSet;

    use nibi_kernel_api::workflow::WorkflowRunListRow;
    let row = WorkflowRunListRow {
        run_id: "dwfrun-2".to_owned(),
        name: Some("other session run".to_owned()),
        script_text: None,
        status: "running".to_owned(),
        stop_reason: None,
        resumed_from: None,
        superseded_by: None,
        parent_session_id: Some("s_other".to_owned()),
        created_at: 1,
        updated_at: 2,
        spent_tokens: 0,
    };
    // 没有引擎（不跟踪活 run）：保守标注。
    let value = super::run_row(&row, "s1", None);
    assert_eq!(value["possiblyInterrupted"], true);
    // 引擎知道它还在飞：这是另一会话的正常在飞 run，不是残骸。
    let live: HashSet<String> = ["dwfrun-2".to_owned()].into_iter().collect();
    let value = super::run_row(&row, "s1", Some(&live));
    assert!(value.get("possiblyInterrupted").is_none(), "{value}");
    // 引擎不知道它（上一个进程留下的）：标注。
    let empty: HashSet<String> = HashSet::new();
    let value = super::run_row(&row, "s1", Some(&empty));
    assert_eq!(value["possiblyInterrupted"], true);
    // 本会话自己的在飞 run 从不标注。
    let value = super::run_row(&row, "s_other", Some(&empty));
    assert!(value.get("possiblyInterrupted").is_none(), "{value}");
}

/// 描述必须同时写出两个消费方：CreateSession 的 `model` 与工作流的 `subagent_model`。
#[test]
fn list_models_description_names_both_consumers() {
    let description = super::list_models_description();
    assert!(description.contains("CreateSession"));
    assert!(description.contains("subagent_model"));
    assert!(description.contains("does NOT change the model you are running on"));
    assert!(description.contains("[current]"));
}

#[test]
fn model_schemas_never_expose_adjustable_settings() {
    use super::Kind;
    let create = Kind::Create.schema();
    let amend = Kind::Amend.schema();
    assert!(create["properties"].get("adjustable_settings").is_none());
    assert!(amend["properties"].get("adjustable_settings").is_none());
}

#[test]
fn adjustable_settings_overwrites_model_supplied_block() {
    use super::{Kind, resolve_adjustable_settings};
    let model_input = json!({
        "name": "demo",
        "script": "{}",
        "adjustable_settings": { "subagent_model": true, "concurrency_ceiling": 999 }
    });
    // 引擎未返回有效块：必须剥离模型伪造字段。
    let (stripped, meta) = resolve_adjustable_settings(Kind::Create, model_input.clone(), &json!({}));
    assert!(meta.is_none());
    assert!(stripped.get("adjustable_settings").is_none());

    // 引擎返回真实块：严格覆写并裁剪未知键。
    let reply = json!({
        "ok": true,
        "adjustable_settings": { "subagent_model": false, "concurrency_ceiling": 4, "extra": "ignored" }
    });
    let (updated, meta) = resolve_adjustable_settings(Kind::Create, model_input, &reply);
    assert_eq!(
        meta,
        Some(json!({ "subagent_model": false, "concurrency_ceiling": 4 }))
    );
    assert_eq!(
        updated["adjustable_settings"],
        json!({ "subagent_model": false, "concurrency_ceiling": 4 })
    );
}

#[test]
fn normalize_author_display_keeps_frozen_create_workflow_fields_and_falls_back_from_json() {
    use super::{Kind, format_permission_ask_message, normalize_author_display};

    let raw_reply = json!({
        "ok": true,
        "display": {
            "kind": "create_workflow",
            "ok": true,
            "errorCount": 0,
            "diagnostics": [],
            "extraUnknownKey": "must-be-dropped",
            "causalityGraph": {
                "steps": [{ "id": "s1", "kind": "ask", "label": "s1", "lane": "lane#1", "phase": "phase#1" }],
                "lanes": [{ "id": "lane#1", "name": "reader" }],
                "participants": [{ "id": "phase#1:lane#1", "phase": "phase#1", "lane": "lane#1", "steps": ["s1"] }],
                "handoffs": [],
                "phases": [{ "id": "phase#1", "name": "gather" }],
                "phaseEdges": [],
                "exits": ["phase#1"]
            }
        }
    });
    let sanitized = normalize_author_display(Kind::Create, &json!({}), &raw_reply, None);
    assert_eq!(sanitized["kind"], "create_workflow");
    assert!(sanitized.get("extraUnknownKey").is_none());

    // 引擎省略 display 时，从结构化 JSON 工作流兜底生成因果图摘要。
    let input = json!({
        "name": "fallback-demo",
        "max_concurrency": 2,
        "script": json!({
            "phases": ["gather", "write"],
            "steps": [
                { "id": "s1", "phase": "gather", "actor": "reader", "prompt": "read" },
                { "id": "s2", "phase": "write", "actor": "writer", "depends_on": ["s1"], "prompt": "write" }
            ]
        }).to_string()
    });
    let fallback = normalize_author_display(Kind::Create, &input, &json!({ "ok": true }), None);
    assert_eq!(fallback["kind"], "create_workflow");
    assert_eq!(fallback["causalityGraph"]["steps"].as_array().unwrap().len(), 2);
    assert_eq!(
        fallback["causalityGraph"]["phaseEdges"].as_array().unwrap().len(),
        1
    );

    let msg = format_permission_ask_message(
        Kind::Create,
        "CreateWorkflow",
        &input,
        Some(&fallback),
        Some(&json!({ "subagent_model": true, "concurrency_ceiling": 4 })),
    );
    assert!(msg.contains("max_concurrency=2"), "{msg}");
    assert!(msg.contains("2 step(s)"), "{msg}");
    assert!(msg.contains("gather -> write"), "{msg}");
    assert!(msg.contains("adjustable_settings: subagent_model=true, concurrency_ceiling=4"), "{msg}");
}

#[tokio::test]
async fn authoring_tool_propagates_display_and_adjustable_settings_end_to_end() {
    use std::sync::{Arc, Mutex};
    use async_trait::async_trait;
    use nibi_kernel_api::env::{EnvPath, OperationContext, Origin, WorkspaceRef};
    use nibi_kernel_api::ids::{
        EnvironmentId, Generation, OperationId, OwnerEpoch, RunId, SessionId, ToolUseId,
    };
    use nibi_kernel_api::permission::{ExecutionState, PermissionDecision, PermissionMode};
    use nibi_kernel_api::testing::{
        MemoryStore, ScriptedInteractions, UnusedEnvironment, local_services, machine,
    };
    use nibi_kernel_api::tool::{Tool, ToolUseContext};
    use nibi_kernel_api::workflow::{
        WorkflowAmend, WorkflowEngine, WorkflowEngineError, WorkflowFillOutcome,
        WorkflowFillTarget, WorkflowRunStarted, WorkflowStart,
    };
    use super::{AuthoringTool, Kind, PreparedCache};

    struct StubEngine {
        seen_exec_input: Mutex<Option<serde_json::Value>>,
    }

    #[async_trait]
    impl WorkflowEngine for StubEngine {
        async fn start_saved(&self, _: &SessionId, _: WorkflowStart) -> Result<WorkflowRunStarted, WorkflowEngineError> {
            Err(WorkflowEngineError::new("unsupported"))
        }
        async fn resume(&self, _: &str, _: Option<&str>) -> Result<WorkflowRunStarted, WorkflowEngineError> {
            Err(WorkflowEngineError::new("unsupported"))
        }
        async fn amend(&self, _: WorkflowAmend) -> Result<WorkflowRunStarted, WorkflowEngineError> {
            Err(WorkflowEngineError::new("unsupported"))
        }
        async fn cancel(&self, _: &str) -> Result<(), WorkflowEngineError> {
            Ok(())
        }
        async fn fill_target(&self, _: &str) -> Result<WorkflowFillTarget, WorkflowEngineError> {
            Err(WorkflowEngineError::new("run_not_found"))
        }
        async fn fill_hole(&self, _: &SessionId, _: &str, _: &str, _: &str) -> Result<WorkflowFillOutcome, WorkflowEngineError> {
            Err(WorkflowEngineError::new("unsupported"))
        }
        async fn author_prepare(&self, req: nibi_kernel_api::workflow::WorkflowAuthorRequest) -> Result<serde_json::Value, WorkflowEngineError> {
            assert!(
                req.input.get("adjustable_settings").is_none(),
                "model-supplied adjustable_settings must be stripped before author_prepare"
            );
            Ok(json!({
                "ok": true,
                "gate": "ask",
                "input": req.input,
                "adjustable_settings": { "subagent_model": true, "concurrency_ceiling": 4 },
                "display": {
                    "kind": "create_workflow",
                    "ok": true,
                    "errorCount": 0,
                    "diagnostics": [],
                    "causalityGraph": {
                        "steps": [{ "id": "s1", "kind": "ask", "label": "s1", "lane": "lane#1", "phase": "phase#1" }],
                        "lanes": [{ "id": "lane#1", "name": "worker" }],
                        "participants": [{ "id": "phase#1:lane#1", "phase": "phase#1", "lane": "lane#1", "steps": ["s1"] }],
                        "handoffs": [],
                        "phases": [{ "id": "phase#1", "name": "run" }],
                        "phaseEdges": [],
                        "exits": ["phase#1"]
                    }
                }
            }))
        }
        async fn author_execute(&self, req: nibi_kernel_api::workflow::WorkflowAuthorRequest) -> Result<serde_json::Value, WorkflowEngineError> {
            *self.seen_exec_input.lock().unwrap() = Some(req.input);
            Ok(json!({ "ok": true, "isError": false, "content": "started" }))
        }
        async fn hub_list_saved_workflows(&self, _: &str, _: &str) -> Result<serde_json::Value, WorkflowEngineError> {
            Ok(json!({}))
        }
        async fn hub_get_saved_workflow(&self, _: &str, _: &str, _: &str) -> Result<serde_json::Value, WorkflowEngineError> {
            Ok(json!({}))
        }
        async fn hub_save_workflow_from_run(&self, _: &str, _: &str, _: &str, _: serde_json::Value, _: &str, _: bool) -> Result<serde_json::Value, WorkflowEngineError> {
            Ok(json!({}))
        }
        async fn hub_update_saved_workflow_meta(&self, _: &str, _: &str, _: serde_json::Value, _: &str) -> Result<serde_json::Value, WorkflowEngineError> {
            Ok(json!({}))
        }
        async fn hub_delete_saved_workflow(&self, _: &str, _: &str, _: &str) -> Result<serde_json::Value, WorkflowEngineError> {
            Ok(json!({}))
        }
        async fn hub_move_saved_workflow(&self, _: &str, _: &str) -> Result<serde_json::Value, WorkflowEngineError> {
            Ok(json!({}))
        }
        async fn hub_find_saved_workflow_for_run(&self, _: &str, _: &str, _: serde_json::Value) -> Result<serde_json::Value, WorkflowEngineError> {
            Ok(json!({}))
        }
    }

    let stub = Arc::new(StubEngine {
        seen_exec_input: Mutex::new(None),
    });
    let slot = Arc::new(std::sync::Mutex::new(Some(stub.clone() as Arc<dyn WorkflowEngine>)));
    let tool = AuthoringTool::new(Kind::Create, slot, Arc::new(PreparedCache::default()), None);
    let env = Arc::new(UnusedEnvironment);
    let ctx = ToolUseContext {
        session: SessionId::new("s1"),
        run: RunId::new("run_1"),
        tool_use: ToolUseId::new("tu1"),
        agent: None,
        workspace: WorkspaceRef {
            environment: EnvironmentId::new("local"),
            root: EnvPath::new("/ws"),
        },
        mode: PermissionMode::Default,
        execution: ExecutionState::from(PermissionMode::Default),
        cancel: tokio_util::sync::CancellationToken::new(),
        machine: machine(env.clone()),
        local: local_services(env),
        artifacts: Arc::new(MemoryStore::default()),
        interactions: Arc::new(ScriptedInteractions::default()),
        operation: OperationContext {
            environment: EnvironmentId::new("local"),
            generation: Generation::new("g1"),
            owner_epoch: OwnerEpoch::LOCAL,
            operation: OperationId::new("op1"),
            origin: Origin::Agent {
                session: SessionId::new("s1"),
                run: RunId::new("run_1"),
            },
        },
    };
    let input = json!({
        "name": "e2e",
        "script": r#"{ "steps": [{ "id": "s1", "prompt": "go" }] }"#,
        "max_concurrency": 2,
        "adjustable_settings": { "subagent_model": false, "concurrency_ceiling": 99 }
    });
    assert!(matches!(
        tool.validate_input(&input, &ctx).await,
        nibi_kernel_api::tool::Validation::Ok
    ));
    let decision = tool.check_permissions(&input, &ctx).await;
    let PermissionDecision::Ask { message, .. } = decision else {
        panic!("expected Ask, got {decision:?}");
    };
    assert!(message.contains("1 step(s)"), "{message}");
    assert!(message.contains("adjustable_settings: subagent_model=true, concurrency_ceiling=4"), "{message}");

    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let output = tool.call(input, ctx, tx).await.unwrap();
    assert_eq!(output.display["kind"], "create_workflow");
    assert_eq!(
        stub.seen_exec_input.lock().unwrap().as_ref().unwrap()["adjustable_settings"],
        json!({ "subagent_model": true, "concurrency_ceiling": 4 })
    );
}

