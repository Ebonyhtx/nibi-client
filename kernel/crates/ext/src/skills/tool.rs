//! Skill 工具（docs/specs/rust-cli/ext.md §2.4）。描述与 schema 在 `prompts/tools/Skill.json`。
//!
//! inline 执行：tool_result 是 `Launching skill: <名字>`，skill 正文作为 meta user 消息排在其后
//! （[`Tool::call_with_messages`]）。

use std::sync::Arc;

use async_trait::async_trait;
use nibi_kernel_api::clock::Ids;
use nibi_kernel_api::message::{ContentBlock, Message, ToolResultContent, UserMessage, UserOrigin};
use nibi_kernel_api::permission::PermissionDecision;
use nibi_kernel_api::tool::{
    PromptContext, Tool, ToolCallOutput, ToolError, ToolOutput, ToolProgress, ToolUseContext,
    Validation,
};
use serde_json::Value;
use tokio::sync::mpsc;

use super::inline::Runner;
use super::{Skill, SkillCatalog};

/// 工具名。
pub(crate) const NAME: &str = "Skill";
/// skill 正文消息的来源标签（meta user 消息，node-store 按原文保存）。
pub const SKILL_MESSAGE_SOURCE: &str = "skill";
/// 结果的字符上限。
const MAX_RESULT_CHARS: usize = 100_000;
/// 随包内置的工作流技能（`/workflow` 的 `skills:` 预加载读得到它）。
const DYNAMIC_WORKFLOW_SKILL_NAME: &str = "dynamic-workflows";

/**
 * `onDemand` 会话在激活之前加载 [`DYNAMIC_WORKFLOW_SKILL_NAME`] 时，排在 skill 正文之前的提示
 * （docs/dynamic-workflow/launch.md「On demand: activation」）。
 *
 * 修复原因：onDemand 下技能仍在列表里（`/workflow` 的 `skills:` 预加载要读得到它），用户只用文字说
 * 「用工作流做 X」时模型会加载它；正文要求点名工作流就必须调 CreateWorkflow，而十个工作流工具在激活前
 * 没有注册——模型卡住，或悄悄改用 Agent，用户不知道该发 `/workflow`。
 *
 * 为什么放在 Skill 结果里：只有真的加载这份技能的那一次调用才付这段 token，没提工作流的会话的工具声明、
 * 系统提示、技能列表逐字不变。`/workflow` 命令路径读不到它：命令的激活发生在展开处，早于 `skills:`
 * 预加载，那时探针已经是 false。文字请求仍然不是激活触发条件，这里只告知、不激活。
 */
const DEFERRED_NOTICE: &str = "Note: the workflow tools (CreateWorkflow and the others this skill names) were not enabled in this session at the moment this skill was loaded, so the instructions below cannot be followed yet. Do not try to call those tools, and do not stand in for a workflow with the Agent tool. Tell the user, in the user's language, to send a message that starts with `/workflow` to enable workflows in this session; the tools appear after that.";

/**
 * 子 runtime 的提示（Agent 子代理等 workflow 子会话）。修复原因（评审 CR-01）：子 runtime 的工具面是
 * 创建时从父配置带来的，它没有 `/workflow` 入口，用户在父会话发命令也不会让工具出现在这个已经启动的
 * 子会话里。上面那段话在这里是一条无法兑现的恢复步骤，所以它只被告知「这里跑不了工作流、把限制报告给
 * 父代理」，由有命令入口的父会话去转告用户。
 */
const DEFERRED_SUBAGENT_NOTICE: &str = "Note: the workflow tools (CreateWorkflow and the others this skill names) are not available in this child agent session and will not become available in it, so the instructions below cannot be followed here. Do not try to call those tools, and do not stand in for a workflow with the Agent tool. Report this limitation in your result to the parent agent: workflows can only be started from the main session, after the user sends a message there that starts with `/workflow`.";

pub struct SkillTool {
    catalog: Arc<SkillCatalog>,
    ids: Arc<dyn Ids>,
    /// `!` 命令的执行者；注册表里没有 Bash 时为 None（命令原样保留）。
    runner: Option<Runner>,
    /// 付费插件执行期门禁；skill 来自付费插件时在调用前复核。
    paid_gate: std::sync::RwLock<Option<Arc<dyn nibi_kernel_api::paid_plugin::PaidPluginGate>>>,
    /// 动态工作流工具面探针；没装时（测试/嵌入）不加未激活提示。
    workflow_surface:
        std::sync::RwLock<Option<Arc<dyn nibi_kernel_api::workflow::WorkflowToolSurfaceProbe>>>,
}

impl SkillTool {
    pub(crate) fn new(
        catalog: Arc<SkillCatalog>,
        ids: Arc<dyn Ids>,
        runner: Option<Runner>,
    ) -> Self {
        Self {
            catalog,
            ids,
            runner,
            paid_gate: std::sync::RwLock::new(None),
            workflow_surface: std::sync::RwLock::new(None),
        }
    }

    /// 入口装上执行期门禁（工具表不增删，调用时复核）。
    pub(crate) fn set_paid_gate(
        &self,
        gate: Arc<dyn nibi_kernel_api::paid_plugin::PaidPluginGate>,
    ) {
        *self
            .paid_gate
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(gate);
    }

    /// 入口装上动态工作流工具面探针（见 [`Ext::set_workflow_surface_probe`]）。
    pub(crate) fn set_workflow_surface_probe(
        &self,
        probe: Arc<dyn nibi_kernel_api::workflow::WorkflowToolSurfaceProbe>,
    ) {
        *self
            .workflow_surface
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(probe);
    }

    /// 动态工作流技能正文前的未激活提示；其他技能或已激活会话返回空。
    fn deferred_notice(&self, skill: &str, context: &ToolUseContext) -> String {
        if skill != DYNAMIC_WORKFLOW_SKILL_NAME {
            return String::new();
        }
        // 判据是请求里的名字，与技能门认的是同一个；探针缺席时不加提示。
        if context.agent.is_some() {
            // 子 runtime 的工具面是创建时从父配置带来的，永远等不到激活。
            return DEFERRED_SUBAGENT_NOTICE.to_owned();
        }
        match self
            .workflow_surface
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|probe| probe.deferral(&context.session))
        {
            Some(nibi_kernel_api::workflow::WorkflowToolSurfaceDeferral::Session) => {
                DEFERRED_NOTICE.to_owned()
            }
            _ => String::new(),
        }
    }

    fn check_skill_license(&self, skill: &super::Skill) -> Result<(), String> {
        let super::SkillSource::Plugin { plugin } = &skill.source else {
            return Ok(());
        };
        let gate = self
            .paid_gate
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        match gate {
            Some(gate) => gate.check(plugin),
            None => Ok(()),
        }
    }
}

/// 模型给的名字：去掉首尾空白与前导 `/`。
fn requested(input: &Value) -> (String, String) {
    let raw = input
        .get("skill")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let trimmed = raw.trim();
    let name = trimmed.strip_prefix('/').unwrap_or(trimmed);
    (raw.to_owned(), name.to_owned())
}

/// 编辑距离不超过 2 的最近的 skill 名（`maxEditDistance: 2`；算法在
/// `closest.rs`，F58）。
fn closest(name: &str, skills: &[Arc<Skill>]) -> Option<String> {
    let names = skills.iter().map(|skill| skill.name.as_str());
    super::closest::closest(name, names).map(str::to_owned)
}

fn invalid(message: String, code: i32) -> Validation {
    Validation::Invalid {
        message,
        error_code: Some(code),
    }
}

#[async_trait]
impl Tool for SkillTool {
    fn name(&self) -> &str {
        NAME
    }

    fn input_schema(&self) -> Value {
        nibi_kernel_prompts::tool(NAME)
            .map(|prompt| prompt.input_schema.clone())
            .unwrap_or(Value::Null)
    }

    fn description(&self, _context: &PromptContext) -> String {
        nibi_kernel_prompts::tool(NAME)
            .map(|prompt| prompt.description.clone())
            .unwrap_or_default()
    }

    fn max_result_size_chars(&self) -> Option<usize> {
        Some(MAX_RESULT_CHARS)
    }

    async fn validate_input(&self, input: &Value, context: &ToolUseContext) -> Validation {
        let (raw, name) = requested(input);
        if raw.trim().is_empty() {
            return invalid(format!("Invalid skill format: {raw}"), 1);
        }
        let skills = self
            .catalog
            .skills_for(Some(&context.session), &context.workspace)
            .await;
        let Some(skill) = skills.iter().find(|skill| skill.name == name) else {
            let message = match closest(&name, &skills) {
                Some(close) => format!("Unknown skill: {name}. Did you mean {close}?"),
                None => format!("Unknown skill: {name}"),
            };
            return invalid(message, 2);
        };
        if skill.disable_model_invocation {
            return invalid(
                format!(
                    "Skill {name} cannot be used with {NAME} tool due to disable-model-invocation. Ask the user to run /{name} themselves \u{2014} it cannot be invoked via the {NAME} tool. Do not replicate this skill's workflow by other means \u{2014} it is reserved for explicit user invocation."
                ),
                4,
            );
        }
        Validation::Ok
    }

    /// 只有安全字段的 skill 放行；其余交给判决链（`Skill(...)` 规则与询问在 policy，ext.md §2.4）。
    async fn check_permissions(
        &self,
        input: &Value,
        context: &ToolUseContext,
    ) -> PermissionDecision {
        let (_, name) = requested(input);
        match self
            .catalog
            .find_for(Some(&context.session), &context.workspace, &name)
            .await
        {
            Some(skill) if skill.is_safe() => PermissionDecision::Allow {
                updated_input: None,
            },
            _ => PermissionDecision::Passthrough,
        }
    }

    async fn call(
        &self,
        input: Value,
        context: ToolUseContext,
        progress: mpsc::Sender<ToolProgress>,
    ) -> Result<ToolOutput, ToolError> {
        Ok(self
            .call_with_messages(input, context, progress)
            .await?
            .output)
    }

    async fn call_with_messages(
        &self,
        input: Value,
        context: ToolUseContext,
        _progress: mpsc::Sender<ToolProgress>,
    ) -> Result<ToolCallOutput, ToolError> {
        let (_, name) = requested(&input);
        let Some(skill) = self
            .catalog
            .find_for(Some(&context.session), &context.workspace, &name)
            .await
        else {
            return Err(ToolError::Failed {
                message: format!("Unknown skill: {name}"),
            });
        };
        // 付费插件的 skill：工具表里的名字不变，执行时按当前 license 复核。错误是工具结果，
        // 只追加在会话尾部，不改前缀缓存。
        if let Err(message) = self.check_skill_license(&skill) {
            return Err(ToolError::Failed { message });
        }
        let args = input
            .get("args")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let content =
            super::body::render(&self.catalog, self.runner.as_ref(), &skill, args, &context)
                .await
                .map_err(|message| ToolError::Failed { message })?;
        // 未激活提示排在正文之前（含 `<skill_content>` 一类包裹的话也在它前面）。
        let notice = self.deferred_notice(&name, &context);
        let content = if notice.is_empty() {
            content
        } else {
            format!("{notice}\n\n{content}")
        };
        Ok(self.launched(&name, content))
    }
}

impl SkillTool {
    /// tool_result 是 `Launching skill: <名字>`，正文作为 meta user 消息排在其后。
    fn launched(&self, name: &str, content: String) -> ToolCallOutput {
        let output = ToolOutput {
            content: vec![ToolResultContent::Text {
                text: format!("Launching skill: {name}"),
            }],
            is_error: false,
            display: Value::Null,
        };
        let message = Message::User(UserMessage {
            id: self.ids.message(),
            content: vec![ContentBlock::Text { text: content }],
            origin: UserOrigin::Meta {
                source: SKILL_MESSAGE_SOURCE.to_owned(),
                origin_meta: None,
            },
        });
        ToolCallOutput {
            output,
            new_messages: vec![message],
        }
    }
}

#[cfg(test)]
#[path = "tool_tests.rs"]
mod tests;
