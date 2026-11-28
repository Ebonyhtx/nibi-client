//! Skill 工具（ext.md §2.4）：结果形状与错误文本。

use std::sync::Arc;

use nibi_kernel_api::permission::PermissionMode;
use nibi_kernel_api::testing::{MemoryEnvironment, SequentialIds};
use nibi_kernel_policy::PolicyGate;
use serde_json::json;

use super::*;
use crate::skills::PluginSkillRoot;
use crate::skills::runner;
use crate::test_support::{CWD, EchoBash, facts, tool_context};

const GREET: &str = "---\ndescription: Greet someone by name\nwhen_to_use: When the user asks for a greeting\nargument-hint: <name>\narguments: [who]\nallowed-tools: Bash(echo:*)\n---\nSay hello to $ARGUMENTS ($who, first: $0).\nSkill dir: ${CLAUDE_SKILL_DIR}\nInline: !`echo inline-ok`\n";
const HELPER: &str = "---\nname: Helper\ndescription: A helper the model must not call\ndisable-model-invocation: true\n---\nHidden helper.\n";

fn env() -> Arc<MemoryEnvironment> {
    Arc::new(
        MemoryEnvironment::new(facts())
            .with_file(&format!("{CWD}/.nibi/skills/greet/SKILL.md"), GREET)
            .with_file(&format!("{CWD}/.nibi/skills/helper/SKILL.md"), HELPER)
            .with_file(
                &format!("{CWD}/.nibi/skills/plain/SKILL.md"),
                "# Plain skill\n\nNo frontmatter here.\n",
            )
            .with_file(
                &format!("{CWD}/.nibi/skills/vars/SKILL.md"),
                "${NIBI_PROJECT_DIR} ${CLAUDE_SESSION_ID}\n",
            ),
    )
}

fn tool(env: Arc<MemoryEnvironment>) -> SkillTool {
    let catalog = Arc::new(SkillCatalog::new(env.clone(), env));
    let ids: Arc<dyn Ids> = Arc::new(SequentialIds::default());
    let bash = Arc::new(EchoBash::default());
    SkillTool::new(
        catalog,
        ids.clone(),
        Some(runner(bash, Arc::new(PolicyGate::default()), ids)),
    )
}

fn text(output: &ToolOutput) -> &str {
    match &output.content[..] {
        [ToolResultContent::Text { text }] => text,
        other => panic!("unexpected content {other:?}"),
    }
}

fn body(call: &ToolCallOutput) -> &str {
    match &call.new_messages[..] {
        [
            Message::User(UserMessage {
                content,
                origin: UserOrigin::Meta { source, .. },
                ..
            }),
        ] if source == SKILL_MESSAGE_SOURCE => match &content[..] {
            [ContentBlock::Text { text }] => text,
            other => panic!("unexpected content {other:?}"),
        },
        other => panic!("unexpected messages {other:?}"),
    }
}

struct Expired;

impl nibi_kernel_api::paid_plugin::PaidPluginGate for Expired {
    fn is_paid(&self, _plugin: &str) -> bool {
        true
    }

    fn check(&self, _plugin: &str) -> Result<(), String> {
        Err("会员已到期，续费后重试".to_owned())
    }
}

/// 付费插件的 skill：名字仍在目录里，调用时门禁拒绝；续费后同一调用直接通过。
#[tokio::test]
async fn paid_plugin_skill_is_gated_at_call_time() {
    let env = Arc::new(MemoryEnvironment::new(facts()).with_file(
        "/plugins/paid/skills/secret/SKILL.md",
        "---\ndescription: secret\n---\nsecret body\n",
    ));
    let catalog = Arc::new(SkillCatalog::new(env.clone(), env.clone()));
    catalog.set_plugin_roots(vec![PluginSkillRoot {
        plugin: "paid".to_owned(),
        dir: "/plugins/paid/skills".to_owned(),
    }]);
    let ids: Arc<dyn Ids> = Arc::new(SequentialIds::default());
    let tool = SkillTool::new(catalog, ids, None);
    tool.set_paid_gate(Arc::new(Expired));
    let (progress, _ignored) = mpsc::channel(4);
    let error = tool
        .call_with_messages(
            json!({"skill": "paid:secret"}),
            tool_context(env, PermissionMode::DontAsk),
            progress,
        )
        .await
        .unwrap_err();
    match error {
        nibi_kernel_api::tool::ToolError::Failed { message } => {
            assert!(message.contains("到期"), "{message}");
        }
        other => panic!("unexpected error {other:?}"),
    }
}

#[tokio::test]
async fn k1_greet_loads_the_body_after_the_result() {
    let env = env();
    let tool = tool(env.clone());
    let context = tool_context(env, PermissionMode::DontAsk);
    let (progress, _ignored) = mpsc::channel(4);
    let call = tool
        .call_with_messages(json!({"skill": "greet", "args": "Ada"}), context, progress)
        .await
        .unwrap();
    assert_eq!(text(&call.output), "Launching skill: greet");
    assert_eq!(
        body(&call),
        format!(
            "Base directory for this skill: {CWD}/.nibi/skills/greet\n\nSay hello to Ada (Ada, first: Ada).\nSkill dir: {CWD}/.nibi/skills/greet\nInline: out:echo inline-ok\n"
        )
    );
}

#[tokio::test]
async fn k1_plain_and_variables() {
    let env = env();
    let tool = tool(env.clone());
    let (progress, _ignored) = mpsc::channel(4);
    let context = tool_context(env.clone(), PermissionMode::DontAsk);
    let call = tool
        .call_with_messages(
            json!({"skill": "/plain", "args": "extra words"}),
            context.clone(),
            progress.clone(),
        )
        .await
        .unwrap();
    assert_eq!(text(&call.output), "Launching skill: plain");
    assert_eq!(
        body(&call),
        format!(
            "Base directory for this skill: {CWD}/.nibi/skills/plain\n\n# Plain skill\n\nNo frontmatter here.\n\n\nARGUMENTS: extra words"
        )
    );
    let vars = tool
        .call_with_messages(json!({"skill": "vars"}), context, progress)
        .await
        .unwrap();
    assert!(
        body(&vars).ends_with(&format!("{CWD} sess_1\n")),
        "{}",
        body(&vars)
    );
}

#[tokio::test]
async fn k1_validation_errors() {
    let env = env();
    let tool = tool(env.clone());
    let context = tool_context(env, PermissionMode::DontAsk);
    let message = |validation: Validation| match validation {
        Validation::Invalid { message, .. } => message,
        Validation::Ok => panic!("expected an error"),
    };
    assert_eq!(
        message(
            tool.validate_input(&json!({"skill": "nope"}), &context)
                .await
        ),
        "Unknown skill: nope"
    );
    assert_eq!(
        message(
            tool.validate_input(&json!({"skill": "gret"}), &context)
                .await
        ),
        "Unknown skill: gret. Did you mean greet?"
    );
    assert_eq!(
        message(tool.validate_input(&json!({"skill": "  "}), &context).await),
        "Invalid skill format:   "
    );
    assert_eq!(
        message(
            tool.validate_input(&json!({"skill": "helper"}), &context)
                .await
        ),
        "Skill helper cannot be used with Skill tool due to disable-model-invocation. Ask the user to run /helper themselves — it cannot be invoked via the Skill tool. Do not replicate this skill's workflow by other means — it is reserved for explicit user invocation."
    );
    assert_eq!(
        tool.validate_input(&json!({"skill": "greet"}), &context)
            .await,
        Validation::Ok
    );
}

#[tokio::test]
async fn only_safe_skills_skip_the_permission_chain() {
    let env = env();
    let tool = tool(env.clone());
    let context = tool_context(env, PermissionMode::Default);
    let decision = |name: &'static str| {
        let tool = &tool;
        let context = &context;
        async move {
            tool.check_permissions(&json!({"skill": name}), context)
                .await
        }
    };
    assert_eq!(
        decision("plain").await,
        PermissionDecision::Allow {
            updated_input: None
        }
    );
    assert_eq!(decision("greet").await, PermissionDecision::Passthrough);
}

#[tokio::test]
async fn the_k1_dont_ask_run_asks_for_greet_and_admits_plain() {
    // K1 第一次抓取（没有 allow 规则）：greet 带 allowed-tools，dontAsk 下被拒；plain 放行。
    let env = env();
    let tool = tool(env.clone());
    let context = tool_context(env, PermissionMode::DontAsk);
    let gate = PolicyGate::default();
    use nibi_kernel_api::orchestration::PermissionGate;
    let greet = gate
        .decide(&tool, &json!({"skill": "greet", "args": "Ada"}), &context)
        .await;
    let PermissionDecision::Deny { message } = greet else {
        panic!("expected a denial, got {greet:?}");
    };
    assert!(
        message.starts_with(
            "Permission to use Skill has been denied because NIBI is running in don't ask mode."
        ),
        "{message}"
    );
    let plain = gate
        .decide(&tool, &json!({"skill": "plain"}), &context)
        .await;
    assert!(
        matches!(plain, PermissionDecision::Allow { .. }),
        "{plain:?}"
    );
}

/// 动态工作流工具面探针的替身：固定返回构造时的状态。
struct FixedDeferral(nibi_kernel_api::workflow::WorkflowToolSurfaceDeferral);

impl nibi_kernel_api::workflow::WorkflowToolSurfaceProbe for FixedDeferral {
    fn deferral(
        &self,
        _session: &nibi_kernel_api::ids::SessionId,
    ) -> nibi_kernel_api::workflow::WorkflowToolSurfaceDeferral {
        self.0
    }
}

const DWF_SKILL_BODY: &str = "---\ndescription: dynamic workflows\n---\n# Dynamic workflows\n";

/// onDemand 尚未激活的会话：Skill 加载 `dynamic-workflows` 时正文前有「发 /workflow 启用」的提示；
/// 其他技能与已激活会话不加提示；子 runtime 拿到的是「报告父代理」的版本。
#[tokio::test]
async fn a_deferred_dynamic_workflows_load_carries_the_activation_notice() {
    let env = Arc::new(MemoryEnvironment::new(facts()).with_file(
        &format!("{CWD}/.nibi/skills/dynamic-workflows/SKILL.md"),
        DWF_SKILL_BODY,
    ));
    let tool_session = tool(env.clone());
    tool_session.set_workflow_surface_probe(Arc::new(FixedDeferral(
        nibi_kernel_api::workflow::WorkflowToolSurfaceDeferral::Session,
    )));

    let (progress, _ignored) = mpsc::channel(4);
    let call = tool_session
        .call_with_messages(
            json!({"skill": "dynamic-workflows"}),
            tool_context(env.clone(), PermissionMode::Default),
            progress,
        )
        .await
        .unwrap();
    assert!(
        body(&call).starts_with(DEFERRED_NOTICE),
        "body should start with the deferred notice, got: {}",
        body(&call)
    );

    // 已激活（探针回 None）：不加提示。
    let tool_active = tool(env.clone());
    tool_active.set_workflow_surface_probe(Arc::new(FixedDeferral(
        nibi_kernel_api::workflow::WorkflowToolSurfaceDeferral::None,
    )));
    let (progress, _ignored) = mpsc::channel(4);
    let call = tool_active
        .call_with_messages(
            json!({"skill": "dynamic-workflows"}),
            tool_context(env.clone(), PermissionMode::Default),
            progress,
        )
        .await
        .unwrap();
    assert!(!body(&call).contains("Note: the workflow tools"), "{:?}", body(&call));

    // 子 runtime：拿到子代理版本的提示，探针缺席也一样。
    let mut context = tool_context(env, PermissionMode::Default);
    context.agent = Some(nibi_kernel_api::ids::AgentId::new("agent_1"));
    let (progress, _ignored) = mpsc::channel(4);
    let call = tool_session
        .call_with_messages(json!({"skill": "dynamic-workflows"}), context, progress)
        .await
        .unwrap();
    assert!(body(&call).starts_with(DEFERRED_SUBAGENT_NOTICE), "{:?}", body(&call));
}
