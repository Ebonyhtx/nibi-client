//! 纯 Rust 内置动态工作流（DWF）引擎实现。
//!
//! 定位与迁移边界：
//! - 未显式配置外部 `NIBI_DWF_ENGINE_CMD`（或配置不可用）时，`app-server` 默认装配本引擎，
//!   不再返回 `fault.command.capabilityUnsupported`。
//! - 若显式配置了可执行的 `NIBI_DWF_ENGINE_CMD`，仍委托给 [`crate::dwf_engine_client::SidecarEngine`]
//!   以兼容历史 JS/TS 任意脚本工作流；待所有存量脚本迁入结构化 JSON/DSL 规格后可移除 sidecar 路径。
//!
//! 设计要点：
//! - 所有状态均归本模块内 `Arc<EngineShared>` / `Arc<RunRecord>` 单一拥有，锁绝不跨 `.await`。
//! - 结构化工作流支持 JSON 规格（裸对象 / markdown 围栏 / `@nibi-workflow` 注释块）与轻量声明式 DSL；
//!   无法解析的任意 JS/TS 脚本明确返回带示例的结构化错误与诊断，绝不静默伪造结果或 panic。
//! - 并发控制采用支持运行中 `amend` 就地调整上限的 [`ConcurrencyGate`]（零忙等、取消安全）。
//! - 事件先经递归脱敏（[`nibi_kernel_base::redact::redact_secrets`]）再落 JSONL journal
//!   （首行经 `atomic_write` 以 Unix `0o600` 建档，后续行 `append`），再投影为
//!   [`WorkflowRunProgress`] 推送给内核会话事件流（驱动 GPUI `workflowRun.updated` 调试器）。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use async_trait::async_trait;
use nibi_kernel_api::clock::{Clock, Ids};
use nibi_kernel_api::env::{EnvPath, WorkspaceRef};
use nibi_kernel_api::env_files::{FileKind, ListDir};
use nibi_kernel_api::ids::SessionId;
use nibi_kernel_api::machine::MachineEnv;
use nibi_kernel_api::model::ModelSelection;
use nibi_kernel_api::provider::ModelDirectory;
use nibi_kernel_api::session_api::{Kernel, WorkflowLifecycleFact, WorkflowLifecyclePhase};
use nibi_kernel_api::workflow::{
    WorkflowAmend, WorkflowAuthorRequest, WorkflowEngine, WorkflowEngineError,
    WorkflowFillDiagnostic, WorkflowFillOutcome, WorkflowFillTarget, WorkflowFillTargetHole,
    WorkflowLaunchTurn, WorkflowQuestionResolved, WorkflowQuestions, WorkflowRunProgress,
    WorkflowRunStarted, WorkflowSettingsTurn, WorkflowStart,
};
use nibi_kernel_base::Spawner;
use nibi_kernel_base::redact::redact_secrets;
use nibi_kernel_fs::{FileMode, NODE_RENAME_RETRY, ParentDir, TempName, WriteOptions};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// 纯 Rust 引擎默认并发上限。
pub const DEFAULT_CONCURRENCY_LIMIT: u64 = 4;
/// 并发上限硬天花板，防止误配置耗尽宿主资源。
pub const MAX_CONCURRENCY_LIMIT: u64 = 64;

const MAX_DIAGNOSTICS: usize = 100;
const MAX_MESSAGE_CHARS: usize = 2_048;
const MAX_STEPS: usize = 64;
const MAX_LANES: usize = 32;
const MAX_PARTICIPANTS: usize = 64;
const MAX_HANDOFFS: usize = 256;
const MAX_PHASES: usize = 32;
const MAX_PHASE_EDGES: usize = 128;
const MAX_HOLES: usize = 32;
const MAX_ID_CHARS: usize = 64;
const MAX_NAME_CHARS: usize = 128;
const MAX_REPORT_PREVIEW: usize = 256;
const DYNAMIC_WORKFLOW_SKILL: &str = "dynamic-workflows";
const JOURNAL_DIR_NAME: &str = "dwf-journal";
const WORKFLOWS_REL_DIR: &str = ".nibi/workflows";

/// 支持的纯 Rust 工作流格式示例（拒绝任意 JS/TS 脚本时返回给调用方）。
pub const SUPPORTED_WORKFLOW_FORMAT_EXAMPLE: &str = r#"Supported pure-Rust workflow formats (no arbitrary JS/TS execution):

1) JSON specification:
{
  "name": "review-and-summarize",
  "concurrency_limit": 2,
  "phases": [{ "name": "gather" }, { "name": "synthesize" }],
  "steps": [
    { "id": "scan", "kind": "ask", "phase": "gather", "actor": "reader", "prompt": "Inspect {{args.target}}" },
    { "id": "summary", "kind": "ask", "phase": "synthesize", "actor": "writer", "depends_on": ["scan"], "prompt": "Summarize: {{steps.scan.text}}" }
  ]
}

2) Declarative DSL:
workflow review-and-summarize
concurrency 2
phase gather
phase synthesize
ask scan phase=gather actor=reader: Inspect {{args.target}}
ask summary phase=synthesize actor=writer deps=scan: Summarize: {{steps.scan.text}}

Step kinds: ask, question, hole, report, checkpoint.
To execute arbitrary legacy JS/TS workflow scripts, configure NIBI_DWF_ENGINE_CMD explicitly."#;

// ————————————————————————————————————————————————————————————————
// 结构化工作流规格与解析
// ————————————————————————————————————————————————————————————————

/// 工作流步骤类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StepKind {
    #[default]
    Ask,
    Question,
    Hole,
    Report,
    Checkpoint,
}

impl StepKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Question => "question",
            Self::Hole => "hole",
            Self::Report => "report",
            Self::Checkpoint => "checkpoint",
        }
    }

    fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "ask" => Ok(Self::Ask),
            "question" => Ok(Self::Question),
            "hole" => Ok(Self::Hole),
            "report" => Ok(Self::Report),
            "checkpoint" => Ok(Self::Checkpoint),
            other => Err(format!(
                "unknown step kind `{other}`; expected one of ask, question, hole, report, checkpoint"
            )),
        }
    }

    fn graph_kind(self) -> &'static str {
        match self {
            Self::Hole => "hole",
            Self::Report | Self::Checkpoint => "world-read",
            Self::Ask | Self::Question => "ask",
        }
    }
}

/// 工作流阶段声明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhaseSpec {
    pub name: String,
    pub alongside: Vec<String>,
}

impl PhaseSpec {
    fn to_json(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("name".to_owned(), json!(self.name));
        if !self.alongside.is_empty() {
            obj.insert("alongside".to_owned(), json!(self.alongside));
        }
        Value::Object(obj)
    }

    fn from_json(value: &Value) -> Result<Self, String> {
        if let Some(name) = value.as_str() {
            return Ok(Self {
                name: name.to_owned(),
                alongside: Vec::new(),
            });
        }
        let Some(obj) = value.as_object() else {
            return Err("each phase must be a string or an object with `name`".to_owned());
        };
        let Some(name) = obj.get("name").and_then(Value::as_str) else {
            return Err("phase object requires string field `name`".to_owned());
        };
        let alongside = opt_string_vec(obj, &["alongside"])?.unwrap_or_default();
        Ok(Self {
            name: name.to_owned(),
            alongside,
        })
    }
}

/// 单个 DAG 步骤规格。
#[derive(Debug, Clone, PartialEq)]
pub struct StepSpec {
    pub id: String,
    pub kind: StepKind,
    pub phase: Option<String>,
    pub actor: Option<String>,
    pub persona: Option<String>,
    pub label: Option<String>,
    pub prompt: Option<String>,
    pub depends_on: Vec<String>,
    pub model: Option<String>,
    pub allow: Option<Vec<String>>,
    pub deny: Vec<String>,
    pub max_turns: Option<u32>,
    pub submit_schema: Option<Value>,
    pub question: Option<String>,
    pub context: Option<String>,
    pub hole_name: Option<String>,
    pub hole_type: Option<String>,
    pub artifact_id: Option<String>,
    pub line: Option<u64>,
}

impl StepSpec {
    fn to_json(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("id".to_owned(), json!(self.id));
        obj.insert("kind".to_owned(), json!(self.kind.as_str()));
        insert_opt_str(&mut obj, "phase", &self.phase);
        insert_opt_str(&mut obj, "actor", &self.actor);
        insert_opt_str(&mut obj, "persona", &self.persona);
        insert_opt_str(&mut obj, "label", &self.label);
        insert_opt_str(&mut obj, "prompt", &self.prompt);
        if !self.depends_on.is_empty() {
            obj.insert("depends_on".to_owned(), json!(self.depends_on));
        }
        insert_opt_str(&mut obj, "model", &self.model);
        if let Some(allow) = &self.allow {
            obj.insert("allow".to_owned(), json!(allow));
        }
        if !self.deny.is_empty() {
            obj.insert("deny".to_owned(), json!(self.deny));
        }
        if let Some(max_turns) = self.max_turns {
            obj.insert("max_turns".to_owned(), json!(max_turns));
        }
        if let Some(schema) = &self.submit_schema {
            obj.insert("submit_schema".to_owned(), schema.clone());
        }
        insert_opt_str(&mut obj, "question", &self.question);
        insert_opt_str(&mut obj, "context", &self.context);
        insert_opt_str(&mut obj, "hole_name", &self.hole_name);
        insert_opt_str(&mut obj, "hole_type", &self.hole_type);
        insert_opt_str(&mut obj, "artifact_id", &self.artifact_id);
        if let Some(line) = self.line {
            obj.insert("line".to_owned(), json!(line));
        }
        Value::Object(obj)
    }

    fn from_json(value: &Value) -> Result<Self, String> {
        let Some(obj) = value.as_object() else {
            return Err("each step must be a JSON object".to_owned());
        };
        let Some(id) = obj.get("id").and_then(Value::as_str) else {
            return Err("step requires string field `id`".to_owned());
        };
        let kind = match obj.get("kind") {
            None | Some(Value::Null) => StepKind::Ask,
            Some(Value::String(s)) => StepKind::parse(s)?,
            Some(_) => return Err(format!("step `{id}` field `kind` must be a string")),
        };
        let max_turns = match obj.get("max_turns").or_else(|| obj.get("maxTurns")) {
            None | Some(Value::Null) => None,
            Some(v) => {
                let n = v
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| format!("step `{id}` field `max_turns` must be a u32"))?;
                Some(n)
            }
        };
        let line = match obj.get("line") {
            None | Some(Value::Null) => None,
            Some(v) => Some(
                v.as_u64()
                    .ok_or_else(|| format!("step `{id}` field `line` must be an integer"))?,
            ),
        };
        Ok(Self {
            id: id.to_owned(),
            kind,
            phase: opt_str(obj, &["phase"])?,
            actor: opt_str(obj, &["actor"])?,
            persona: opt_str(obj, &["persona"])?,
            label: opt_str(obj, &["label"])?,
            prompt: opt_str(obj, &["prompt"])?,
            depends_on: opt_string_vec(obj, &["depends_on", "dependsOn"])?.unwrap_or_default(),
            model: opt_str(obj, &["model"])?,
            allow: opt_string_vec(obj, &["allow"])?,
            deny: opt_string_vec(obj, &["deny"])?.unwrap_or_default(),
            max_turns,
            submit_schema: obj
                .get("submit_schema")
                .or_else(|| obj.get("submitSchema"))
                .filter(|v| !v.is_null())
                .cloned(),
            question: opt_str(obj, &["question"])?,
            context: opt_str(obj, &["context"])?,
            hole_name: opt_str(obj, &["hole_name", "holeName"])?,
            hole_type: opt_str(obj, &["hole_type", "holeType"])?,
            artifact_id: opt_str(obj, &["artifact_id", "artifactId"])?,
            line,
        })
    }
}

/// 已解析的结构化工作流定义。
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowSpec {
    pub name: Option<String>,
    pub description: Option<String>,
    pub when_to_use: Option<String>,
    pub args: Option<Value>,
    pub concurrency_limit: Option<u64>,
    pub subagent_model: Option<String>,
    pub phases: Vec<PhaseSpec>,
    pub steps: Vec<StepSpec>,
}

impl WorkflowSpec {
    fn to_json(&self) -> Value {
        let mut obj = Map::new();
        insert_opt_str(&mut obj, "name", &self.name);
        insert_opt_str(&mut obj, "description", &self.description);
        insert_opt_str(&mut obj, "when_to_use", &self.when_to_use);
        if let Some(args) = &self.args {
            obj.insert("args".to_owned(), args.clone());
        }
        if let Some(limit) = self.concurrency_limit {
            obj.insert("concurrency_limit".to_owned(), json!(limit));
        }
        insert_opt_str(&mut obj, "subagent_model", &self.subagent_model);
        if !self.phases.is_empty() {
            obj.insert(
                "phases".to_owned(),
                Value::Array(self.phases.iter().map(PhaseSpec::to_json).collect()),
            );
        }
        obj.insert(
            "steps".to_owned(),
            Value::Array(self.steps.iter().map(StepSpec::to_json).collect()),
        );
        Value::Object(obj)
    }

    fn to_pretty_bytes(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec_pretty(&self.to_json()).map_err(|error| error.to_string())
    }

    fn from_json(raw: &Value) -> Result<Self, String> {
        let Some(obj) = raw.as_object() else {
            return Err("Workflow JSON specification must be an object.".to_owned());
        };
        let concurrency_limit =
            match obj
                .get("concurrency_limit")
                .or_else(|| obj.get("concurrencyLimit"))
                .or_else(|| obj.get("max_concurrency"))
                .or_else(|| obj.get("maxConcurrency"))
            {
                None | Some(Value::Null) => None,
                Some(v) => Some(v.as_u64().ok_or_else(|| {
                    "`concurrency_limit` must be a non-negative integer".to_owned()
                })?),
            };
        let mut phases = Vec::new();
        if let Some(raw_phases) = obj.get("phases").and_then(Value::as_array) {
            for phase in raw_phases {
                phases.push(PhaseSpec::from_json(phase)?);
            }
        }
        let mut steps = Vec::new();
        if let Some(raw_steps) = obj.get("steps") {
            let Some(arr) = raw_steps.as_array() else {
                return Err("`steps` must be an array".to_owned());
            };
            for step in arr {
                steps.push(StepSpec::from_json(step)?);
            }
        }
        Ok(Self {
            name: opt_str(obj, &["name"])?,
            description: opt_str(obj, &["description"])?,
            when_to_use: opt_str(obj, &["when_to_use", "whenToUse"])?,
            args: obj.get("args").filter(|v| !v.is_null()).cloned(),
            concurrency_limit,
            subagent_model: opt_str(obj, &["subagent_model", "subagentModel"])?,
            phases,
            steps,
        })
    }
}

fn insert_opt_str(map: &mut Map<String, Value>, key: &str, value: &Option<String>) {
    if let Some(text) = value {
        map.insert(key.to_owned(), json!(text));
    }
}

fn opt_str(map: &Map<String, Value>, keys: &[&str]) -> Result<Option<String>, String> {
    for key in keys {
        if let Some(value) = map.get(*key) {
            return match value {
                Value::Null => Ok(None),
                Value::String(s) => Ok(Some(s.clone())),
                _ => Err(format!("field `{key}` must be a string")),
            };
        }
    }
    Ok(None)
}

fn opt_string_vec(map: &Map<String, Value>, keys: &[&str]) -> Result<Option<Vec<String>>, String> {
    for key in keys {
        if let Some(value) = map.get(*key) {
            return match value {
                Value::Null => Ok(None),
                Value::Array(items) => {
                    let mut out = Vec::with_capacity(items.len());
                    for item in items {
                        let Some(s) = item.as_str() else {
                            return Err(format!("field `{key}` must be an array of strings"));
                        };
                        out.push(s.to_owned());
                    }
                    Ok(Some(out))
                }
                _ => Err(format!("field `{key}` must be an array of strings")),
            };
        }
    }
    Ok(None)
}

/// 结构化诊断条目（与 `create_workflow` display 契约逐字段对齐）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecDiagnostic {
    pub line: u64,
    pub column: u64,
    pub code: u64,
    pub message: String,
}

fn diagnostics_to_json(diagnostics: &[SpecDiagnostic]) -> Value {
    Value::Array(
        diagnostics
            .iter()
            .take(MAX_DIAGNOSTICS)
            .map(|d| {
                json!({
                    "line": d.line,
                    "column": d.column,
                    "code": d.code,
                    "message": d.message,
                })
            })
            .collect(),
    )
}

/// 校验与解析失败详情。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecError {
    pub code: &'static str,
    pub message: String,
    pub diagnostics: Vec<SpecDiagnostic>,
}

impl SpecError {
    fn single(code: &'static str, diag_code: u64, line: u64, message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            code,
            message: message.clone(),
            diagnostics: vec![SpecDiagnostic {
                line,
                column: 1,
                code: diag_code,
                message: truncate_chars(&message, MAX_MESSAGE_CHARS),
            }],
        }
    }
}

/// 校验并拓扑排序后的执行计划。
#[derive(Debug, Clone)]
pub struct CompiledWorkflow {
    pub spec: WorkflowSpec,
    /// Kahn 拓扑顺序下的步骤索引。
    pub topo_order: Vec<usize>,
    /// 每个步骤的下游依赖下标列表。
    pub dependents: Vec<Vec<usize>>,
    /// 每个步骤的因果边 `(from_id, to_id)`。
    pub causal_edges: Vec<(String, String)>,
    /// `hole` 步骤的稳定站点 id（`step.id` → `hole#<hash8>`）。
    pub hole_site_ids: HashMap<String, String>,
    /// 符合 `create_workflow` 冻结契约的 `causalityGraph` JSON。
    pub causality_graph: Value,
    /// 声明的有名阶段表（含补齐的步骤阶段）。
    pub phase_names: Vec<String>,
    /// 与 `phase_names` 对齐的 `alongside` 下标表。
    pub phase_alongside: Option<Vec<Vec<usize>>>,
}

impl CompiledWorkflow {
    pub fn effective_concurrency(&self, override_limit: Option<u64>) -> u64 {
        clamp_concurrency(
            override_limit
                .or(self.spec.concurrency_limit)
                .unwrap_or(DEFAULT_CONCURRENCY_LIMIT),
        )
    }

    pub fn display(&self) -> Value {
        json!({
            "kind": "create_workflow",
            "ok": true,
            "errorCount": 0,
            "diagnostics": [],
            "causalityGraph": self.causality_graph,
        })
    }
}

/// 解析并校验纯 Rust 结构化工作流定义（JSON 或声明式 DSL）。
pub fn parse_and_compile(script: &str) -> Result<CompiledWorkflow, SpecError> {
    let spec = parse_workflow_spec(script)?;
    compile_workflow_spec(spec)
}

/// 解析 JSON 或声明式 DSL 工作流规格；任意 JS/TS 脚本返回结构化错误与示例。
pub fn parse_workflow_spec(script: &str) -> Result<WorkflowSpec, SpecError> {
    let trimmed = script.trim();
    if trimmed.is_empty() {
        return Err(SpecError::single(
            "compile_failed",
            9100,
            1,
            format!("Workflow specification is empty.\n\n{SUPPORTED_WORKFLOW_FORMAT_EXAMPLE}"),
        ));
    }

    if let Some(json_text) = extract_json_payload(trimmed) {
        return parse_json_spec(json_text);
    }

    // 检查是否看起来像任意 JS/TS 脚本，直接给出清晰迁移提示而非误当 DSL 解析。
    if looks_like_js_or_ts_script(trimmed) {
        return Err(SpecError::single(
            "unsupported_script_format",
            9101,
            1,
            format!(
                "Pure-Rust workflow engine only executes structured JSON or declarative DSL specifications, \
not arbitrary JS/TS scripts.\n\n{SUPPORTED_WORKFLOW_FORMAT_EXAMPLE}"
            ),
        ));
    }

    parse_dsl_spec(trimmed)
}

fn extract_json_payload(trimmed: &str) -> Option<&str> {
    if trimmed.starts_with('{') {
        return Some(trimmed);
    }
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("workflow"))
            .unwrap_or(rest);
        let after_header = after_lang
            .strip_prefix('\n')
            .or_else(|| after_lang.strip_prefix("\r\n"))?;
        let body = after_header.rsplit_once("```")?.0.trim();
        if body.starts_with('{') {
            return Some(body);
        }
    }
    if let Some(after_open) = trimmed.strip_prefix("/*")
        && let Some((comment, rest)) = after_open.split_once("*/")
        && comment.contains("@nibi-workflow")
    {
        let body = rest.trim();
        if body.starts_with('{') {
            return Some(body);
        }
    }
    None
}

fn parse_json_spec(text: &str) -> Result<WorkflowSpec, SpecError> {
    let raw: Value = serde_json::from_str(text).map_err(|error| {
        SpecError::single(
            "compile_failed",
            9102,
            u64::try_from(error.line()).unwrap_or(1).max(1),
            format!("Invalid workflow JSON specification: {error}"),
        )
    })?;
    WorkflowSpec::from_json(&raw).map_err(|error| {
        SpecError::single(
            "compile_failed",
            9103,
            1,
            format!("Workflow JSON schema error: {error}"),
        )
    })
}

fn looks_like_js_or_ts_script(text: &str) -> bool {
    let js_markers = [
        "import ",
        "export ",
        "const ",
        "let ",
        "var ",
        "function ",
        "async ",
        "await ",
        "agent(",
        "phase(",
        "world.",
        "=>",
        "return ",
    ];
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        if js_markers.iter().any(|marker| trimmed.contains(marker)) {
            return true;
        }
    }
    false
}

fn parse_dsl_spec(text: &str) -> Result<WorkflowSpec, SpecError> {
    let mut spec = WorkflowSpec {
        name: None,
        description: None,
        when_to_use: None,
        args: None,
        concurrency_limit: None,
        subagent_model: None,
        phases: Vec::new(),
        steps: Vec::new(),
    };
    let mut diagnostics = Vec::new();
    for (index, raw_line) in text.lines().enumerate() {
        let line_no = u64::try_from(index + 1).unwrap_or(u64::MAX);
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let Some((keyword, rest)) = line.split_once(char::is_whitespace) else {
            diagnostics.push(SpecDiagnostic {
                line: line_no,
                column: 1,
                code: 9110,
                message: format!("Unrecognized workflow directive `{line}`."),
            });
            continue;
        };
        let rest = rest.trim();
        match keyword {
            "workflow" | "name" => {
                if rest.is_empty() {
                    diagnostics.push(diag(line_no, 9111, "Directive `workflow` requires a name."));
                } else {
                    spec.name = Some(rest.to_owned());
                }
            }
            "description" => {
                if !rest.is_empty() {
                    spec.description = Some(rest.to_owned());
                }
            }
            "concurrency" => match rest.parse::<u64>() {
                Ok(value) if value >= 1 => spec.concurrency_limit = Some(value),
                _ => diagnostics.push(diag(
                    line_no,
                    9112,
                    format!("Directive `concurrency` expects a positive integer, got `{rest}`."),
                )),
            },
            "model" => {
                if rest.is_empty() {
                    diagnostics.push(diag(
                        line_no,
                        9113,
                        "Directive `model` requires a model id.",
                    ));
                } else {
                    spec.subagent_model = Some(rest.to_owned());
                }
            }
            "phase" => {
                let (name, alongside) = parse_dsl_phase(rest);
                if name.is_empty() {
                    diagnostics.push(diag(line_no, 9114, "Directive `phase` requires a name."));
                } else {
                    spec.phases.push(PhaseSpec { name, alongside });
                }
            }
            "ask" | "question" | "hole" | "report" | "checkpoint" => {
                match parse_dsl_step(keyword, rest, line_no) {
                    Ok(step) => spec.steps.push(step),
                    Err(error) => diagnostics.push(error),
                }
            }
            other => {
                diagnostics.push(diag(
                    line_no,
                    9110,
                    format!("Unknown workflow DSL directive `{other}`."),
                ));
            }
        }
    }
    if !diagnostics.is_empty() {
        let message = format!(
            "Failed to parse declarative workflow DSL ({} error(s)): {}\n\n{SUPPORTED_WORKFLOW_FORMAT_EXAMPLE}",
            diagnostics.len(),
            diagnostics
                .first()
                .map(|d| d.message.as_str())
                .unwrap_or("invalid syntax")
        );
        return Err(SpecError {
            code: "compile_failed",
            message,
            diagnostics,
        });
    }
    Ok(spec)
}

fn parse_dsl_phase(rest: &str) -> (String, Vec<String>) {
    let mut name = String::new();
    let mut alongside = Vec::new();
    for token in rest.split_whitespace() {
        if let Some(value) = token.strip_prefix("alongside=") {
            alongside.extend(split_csv(value));
        } else if name.is_empty() {
            name = token.to_owned();
        }
    }
    (name, alongside)
}

fn parse_dsl_step(keyword: &str, rest: &str, line_no: u64) -> Result<StepSpec, SpecDiagnostic> {
    let (header, body) = match rest.split_once(':') {
        Some((header, body)) => (header.trim(), Some(body.trim().to_owned())),
        None => (rest.trim(), None),
    };
    let mut tokens = header.split_whitespace();
    let Some(id) = tokens.next().filter(|id| !id.is_empty()) else {
        return Err(diag(
            line_no,
            9115,
            format!("Step `{keyword}` requires a non-empty step id."),
        ));
    };
    let kind = match keyword {
        "ask" => StepKind::Ask,
        "question" => StepKind::Question,
        "hole" => StepKind::Hole,
        "report" => StepKind::Report,
        _ => StepKind::Checkpoint,
    };
    let mut step = StepSpec {
        id: id.to_owned(),
        kind,
        phase: None,
        actor: None,
        persona: None,
        label: None,
        prompt: None,
        depends_on: Vec::new(),
        model: None,
        allow: None,
        deny: Vec::new(),
        max_turns: None,
        submit_schema: None,
        question: None,
        context: None,
        hole_name: None,
        hole_type: None,
        artifact_id: None,
        line: Some(line_no),
    };
    for token in tokens {
        let Some((key, value)) = token.split_once('=') else {
            return Err(diag(
                line_no,
                9116,
                format!(
                    "Step `{id}` has unexpected token `{token}`; expected key=value before `:`."
                ),
            ));
        };
        match key {
            "phase" => step.phase = Some(value.to_owned()),
            "actor" => step.actor = Some(value.to_owned()),
            "persona" => step.persona = Some(value.to_owned()),
            "label" => step.label = Some(value.to_owned()),
            "deps" | "depends_on" | "dependsOn" => step.depends_on.extend(split_csv(value)),
            "model" => step.model = Some(value.to_owned()),
            "type" | "hole_type" => step.hole_type = Some(value.to_owned()),
            "name" | "hole_name" => step.hole_name = Some(value.to_owned()),
            "artifact" | "artifact_id" => step.artifact_id = Some(value.to_owned()),
            "max_turns" => match value.parse::<u32>() {
                Ok(n) if n >= 1 => step.max_turns = Some(n),
                _ => {
                    return Err(diag(
                        line_no,
                        9117,
                        format!("Step `{id}` expects positive integer for max_turns."),
                    ));
                }
            },
            other => {
                return Err(diag(
                    line_no,
                    9118,
                    format!("Step `{id}` has unknown attribute `{other}`."),
                ));
            }
        }
    }
    match kind {
        StepKind::Question => step.question = body,
        _ => step.prompt = body,
    }
    Ok(step)
}

fn split_csv(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

fn diag(line: u64, code: u64, message: impl Into<String>) -> SpecDiagnostic {
    SpecDiagnostic {
        line,
        column: 1,
        code,
        message: truncate_chars(&message.into(), MAX_MESSAGE_CHARS),
    }
}

/// 校验步骤、依赖存在性、并发上界，执行 Kahn 拓扑排序与环检测，并投影因果图。
pub fn compile_workflow_spec(spec: WorkflowSpec) -> Result<CompiledWorkflow, SpecError> {
    let mut diagnostics = Vec::new();
    if let Some(limit) = spec.concurrency_limit
        && limit == 0
    {
        diagnostics.push(diag(1, 9200, "`concurrency_limit` must be at least 1."));
    }
    if spec.steps.is_empty() {
        diagnostics.push(diag(
            1,
            9201,
            "Workflow must declare at least one step in `steps`.",
        ));
    }

    let mut index_by_id: HashMap<String, usize> = HashMap::new();
    for (idx, step) in spec.steps.iter().enumerate() {
        let line = step.line.unwrap_or(u64::try_from(idx + 1).unwrap_or(1));
        if !is_safe_identifier(&step.id) {
            diagnostics.push(diag(
                line,
                9202,
                format!(
                    "Invalid step id `{}`: use 1-64 ASCII letters, digits, `.`, `_`, or `-` (not `.` or `..`).",
                    step.id
                ),
            ));
            continue;
        }
        if index_by_id.insert(step.id.clone(), idx).is_some() {
            diagnostics.push(diag(
                line,
                9203,
                format!("Duplicate step id `{}`.", step.id),
            ));
        }
        match step.kind {
            StepKind::Ask => {
                if step.prompt.as_deref().is_none_or(|p| p.trim().is_empty()) {
                    diagnostics.push(diag(
                        line,
                        9204,
                        format!("Ask step `{}` requires a non-empty `prompt`.", step.id),
                    ));
                }
            }
            StepKind::Question => {
                let text = step.question.as_deref().or(step.prompt.as_deref());
                if text.is_none_or(|q| q.trim().is_empty()) {
                    diagnostics.push(diag(
                        line,
                        9205,
                        format!(
                            "Question step `{}` requires a non-empty `question` or `prompt`.",
                            step.id
                        ),
                    ));
                }
            }
            StepKind::Hole | StepKind::Report | StepKind::Checkpoint => {}
        }
    }

    // 依赖检查与邻接表构造。
    let count = spec.steps.len();
    let mut in_degree = vec![0usize; count];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut causal_edges: Vec<(String, String)> = Vec::new();
    let mut seen_edges: HashSet<(usize, usize)> = HashSet::new();

    for (idx, step) in spec.steps.iter().enumerate() {
        let line = step.line.unwrap_or(u64::try_from(idx + 1).unwrap_or(1));
        for dep in &step.depends_on {
            if dep == &step.id {
                diagnostics.push(diag(
                    line,
                    9206,
                    format!(
                        "Dependency cycle detected: step `{}` depends on itself.",
                        step.id
                    ),
                ));
                continue;
            }
            let Some(&dep_idx) = index_by_id.get(dep) else {
                diagnostics.push(diag(
                    line,
                    9207,
                    format!("Step `{}` depends on unknown step `{dep}`.", step.id),
                ));
                continue;
            };
            if seen_edges.insert((dep_idx, idx)) {
                in_degree[idx] += 1;
                dependents[dep_idx].push(idx);
                causal_edges.push((dep.clone(), step.id.clone()));
            }
        }
    }

    if !diagnostics.is_empty() {
        let summary = diagnostics
            .first()
            .map(|d| d.message.as_str())
            .unwrap_or("invalid workflow specification");
        return Err(SpecError {
            code: "compile_failed",
            message: format!(
                "Workflow validation failed ({} error(s)): {summary}",
                diagnostics.len()
            ),
            diagnostics,
        });
    }

    // Kahn 拓扑排序与环检测。
    let mut queue: VecDeque<usize> = in_degree
        .iter()
        .enumerate()
        .filter_map(|(idx, &deg)| (deg == 0).then_some(idx))
        .collect();
    let mut topo_order = Vec::with_capacity(count);
    while let Some(node) = queue.pop_front() {
        topo_order.push(node);
        for &next in &dependents[node] {
            in_degree[next] = in_degree[next].saturating_sub(1);
            if in_degree[next] == 0 {
                queue.push_back(next);
            }
        }
    }
    if topo_order.len() != count {
        let cycle_nodes: Vec<&str> = spec
            .steps
            .iter()
            .enumerate()
            .filter_map(|(idx, step)| (in_degree[idx] > 0).then_some(step.id.as_str()))
            .collect();
        return Err(SpecError::single(
            "compile_failed",
            9208,
            1,
            format!(
                "Dependency cycle detected involving step(s): {}.",
                cycle_nodes.join(", ")
            ),
        ));
    }

    // 为 hole 步骤计算确定性站点 id。
    let mut hole_site_ids = HashMap::new();
    for step in &spec.steps {
        if step.kind == StepKind::Hole {
            hole_site_ids.insert(step.id.clone(), hole_site_id(&step.id));
        }
    }

    let (causality_graph, phase_names, phase_alongside) =
        build_causality_graph(&spec, &topo_order, &index_by_id, &hole_site_ids);

    Ok(CompiledWorkflow {
        spec,
        topo_order,
        dependents,
        causal_edges,
        hole_site_ids,
        causality_graph,
        phase_names,
        phase_alongside,
    })
}

/// 构造严格符合 `CreateWorkflowCausalityGraphSchema` 冻结字段集的因果图。
fn build_causality_graph(
    spec: &WorkflowSpec,
    topo_order: &[usize],
    index_by_id: &HashMap<String, usize>,
    hole_site_ids: &HashMap<String, String>,
) -> (Value, Vec<String>, Option<Vec<Vec<usize>>>) {
    let mut truncated = false;

    // 收集有名阶段（保留声明序 + 补齐步骤中引用的阶段）。
    let mut phase_order: Vec<PhaseSpec> = Vec::new();
    let mut phase_index: HashMap<String, usize> = HashMap::new();
    for phase in &spec.phases {
        let name = phase.name.trim();
        if !name.is_empty() && !phase_index.contains_key(name) {
            phase_index.insert(name.to_owned(), phase_order.len());
            phase_order.push(PhaseSpec {
                name: name.to_owned(),
                alongside: phase.alongside.clone(),
            });
        }
    }
    for step in &spec.steps {
        if let Some(name) = step
            .phase
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            && !phase_index.contains_key(name)
        {
            phase_index.insert(name.to_owned(), phase_order.len());
            phase_order.push(PhaseSpec {
                name: name.to_owned(),
                alongside: Vec::new(),
            });
        }
    }
    let has_phases = !phase_order.is_empty();
    let emit_phases = has_phases && phase_order.len() <= MAX_PHASES;
    if has_phases && phase_order.len() > MAX_PHASES {
        truncated = true;
    }

    let phase_names: Vec<String> = phase_order
        .iter()
        .take(MAX_PHASES)
        .map(|p| truncate_chars(&p.name, MAX_NAME_CHARS))
        .collect();

    let mut phase_ids: HashMap<String, String> = HashMap::new();
    for (idx, phase) in phase_order.iter().enumerate() {
        phase_ids.insert(phase.name.clone(), format!("phase#{}", idx + 1));
    }

    let mut lane_ids: BTreeMap<String, String> = BTreeMap::new();
    for &idx in topo_order {
        let step = &spec.steps[idx];
        let lane_name = step_lane_name(step);
        if !lane_ids.contains_key(&lane_name) {
            if lane_ids.len() >= MAX_LANES {
                truncated = true;
                continue;
            }
            let lane_id = match lane_name.as_str() {
                "main" | "workspace" => lane_name.clone(),
                _ => format!("lane#{}", lane_ids.len() + 1),
            };
            lane_ids.insert(lane_name, lane_id);
        }
    }

    let mut step_values = Vec::new();
    let mut step_phase_map: HashMap<String, String> = HashMap::new();
    let mut step_participant_map: HashMap<String, String> = HashMap::new();
    let mut participant_steps: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    let mut participant_order: Vec<(String, String)> = Vec::new();
    let mut hole_values = Vec::new();

    for &idx in topo_order {
        if step_values.len() >= MAX_STEPS {
            truncated = true;
            break;
        }
        let step = &spec.steps[idx];
        let step_id = if step.kind == StepKind::Hole {
            hole_site_ids
                .get(&step.id)
                .cloned()
                .unwrap_or_else(|| truncate_chars(&step.id, MAX_ID_CHARS))
        } else {
            truncate_chars(&step.id, MAX_ID_CHARS)
        };
        let lane_name = step_lane_name(step);
        let lane_id = lane_ids
            .get(&lane_name)
            .cloned()
            .unwrap_or_else(|| "main".to_owned());
        let phase_id = if emit_phases {
            step.phase
                .as_deref()
                .map(str::trim)
                .and_then(|name| phase_ids.get(name).cloned())
                .unwrap_or_else(|| "unphased".to_owned())
        } else {
            "unphased".to_owned()
        };
        let label = step
            .label
            .as_deref()
            .or(step.hole_name.as_deref())
            .unwrap_or(step.id.as_str());
        let mut entry = Map::new();
        entry.insert("id".to_owned(), json!(step_id));
        entry.insert("kind".to_owned(), json!(step.kind.graph_kind()));
        entry.insert(
            "label".to_owned(),
            json!(truncate_chars(label, MAX_NAME_CHARS)),
        );
        entry.insert("lane".to_owned(), json!(lane_id));
        if emit_phases {
            entry.insert("phase".to_owned(), json!(phase_id));
        }
        if let Some(line) = step.line.filter(|l| *l > 0) {
            entry.insert("line".to_owned(), json!(line));
        }
        step_values.push(Value::Object(entry));

        if step.kind == StepKind::Hole && hole_values.len() < MAX_HOLES {
            let mut hole = Map::new();
            hole.insert("siteId".to_owned(), json!(step_id));
            hole.insert(
                "name".to_owned(),
                json!(truncate_chars(
                    step.hole_name.as_deref().unwrap_or(&step.id),
                    MAX_NAME_CHARS
                )),
            );
            hole.insert(
                "type".to_owned(),
                json!(truncate_chars(
                    step.hole_type.as_deref().unwrap_or("unknown"),
                    MAX_NAME_CHARS
                )),
            );
            if emit_phases {
                hole.insert("phase".to_owned(), json!(phase_id));
            }
            hole_values.push(Value::Object(hole));
        }

        let pkey = (phase_id.clone(), lane_id);
        let entry_steps = participant_steps.entry(pkey.clone()).or_insert_with(|| {
            participant_order.push(pkey.clone());
            Vec::new()
        });
        entry_steps.push(step_id.clone());
        step_phase_map.insert(step.id.clone(), phase_id);
        let pid = truncate_chars(&format!("{}:{}", pkey.0, pkey.1), MAX_ID_CHARS);
        step_participant_map.insert(step.id.clone(), pid);
    }

    let lanes_value: Vec<Value> = lane_ids
        .iter()
        .map(|(name, id)| {
            let mut lane = Map::new();
            lane.insert("id".to_owned(), json!(id));
            if name != "main" && name != "workspace" {
                lane.insert(
                    "name".to_owned(),
                    json!(truncate_chars(name, MAX_NAME_CHARS)),
                );
            }
            Value::Object(lane)
        })
        .collect();

    let mut participants_value = Vec::new();
    for key in participant_order.into_iter().take(MAX_PARTICIPANTS) {
        if let Some(steps) = participant_steps.get(&key) {
            let pid = truncate_chars(&format!("{}:{}", key.0, key.1), MAX_ID_CHARS);
            participants_value.push(json!({
                "id": pid,
                "phase": key.0,
                "lane": key.1,
                "steps": steps,
            }));
        }
    }

    let mut handoffs_seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut phase_edges_seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut has_outgoing: HashSet<String> = HashSet::new();

    for step in &spec.steps {
        let Some(to_part) = step_participant_map.get(&step.id) else {
            continue;
        };
        let to_phase = step_phase_map.get(&step.id);
        for dep in &step.depends_on {
            has_outgoing.insert(dep.clone());
            if let Some(from_part) = step_participant_map.get(dep)
                && from_part != to_part
                && handoffs_seen.len() < MAX_HANDOFFS
            {
                handoffs_seen.insert((from_part.clone(), to_part.clone()));
            }
            if emit_phases
                && let (Some(fp), Some(tp)) = (step_phase_map.get(dep), to_phase)
                && fp != tp
                && phase_edges_seen.len() < MAX_PHASE_EDGES
            {
                phase_edges_seen.insert((fp.clone(), tp.clone()));
            }
        }
    }

    let handoffs_value: Vec<Value> = handoffs_seen
        .into_iter()
        .map(|(from, to)| json!({ "from": from, "to": to }))
        .collect();

    let mut graph = Map::new();
    graph.insert("steps".to_owned(), Value::Array(step_values));
    graph.insert("lanes".to_owned(), Value::Array(lanes_value));
    graph.insert("participants".to_owned(), Value::Array(participants_value));
    graph.insert("handoffs".to_owned(), Value::Array(handoffs_value));

    let mut phase_alongside_out: Option<Vec<Vec<usize>>> = None;
    if emit_phases {
        let mut alongside_matrix: Vec<Vec<usize>> = Vec::with_capacity(phase_order.len());
        let mut any_alongside = false;
        let mut phases_value = Vec::with_capacity(phase_order.len());
        for (self_idx, phase) in phase_order.iter().enumerate() {
            let pid = format!("phase#{}", self_idx + 1);
            let mut item = Map::new();
            item.insert("id".to_owned(), json!(pid));
            item.insert(
                "name".to_owned(),
                json!(truncate_chars(&phase.name, MAX_NAME_CHARS)),
            );
            let mut alongside_ids = Vec::new();
            let mut alongside_indices = Vec::new();
            for other_name in &phase.alongside {
                if let Some(&other_idx) = phase_index.get(other_name.trim())
                    && other_idx != self_idx
                    && !alongside_indices.contains(&other_idx)
                {
                    alongside_indices.push(other_idx);
                    alongside_ids.push(format!("phase#{}", other_idx + 1));
                }
            }
            if !alongside_ids.is_empty() {
                any_alongside = true;
                item.insert("alongside".to_owned(), json!(alongside_ids));
            }
            alongside_matrix.push(alongside_indices);
            phases_value.push(Value::Object(item));
        }
        if any_alongside {
            phase_alongside_out = Some(alongside_matrix);
        }

        let phase_edges_value: Vec<Value> = phase_edges_seen
            .into_iter()
            .map(|(from, to)| json!({ "from": from, "to": to }))
            .collect();

        let mut exit_phases: Vec<String> = Vec::new();
        for step in &spec.steps {
            if !has_outgoing.contains(&step.id)
                && let Some(fp) = step_phase_map.get(&step.id)
                && !exit_phases.contains(fp)
            {
                exit_phases.push(fp.clone());
            }
        }
        graph.insert("phases".to_owned(), Value::Array(phases_value));
        graph.insert("phaseEdges".to_owned(), Value::Array(phase_edges_value));
        graph.insert("exits".to_owned(), json!(exit_phases));
    }

    let sink: Vec<String> = spec
        .steps
        .iter()
        .filter(|step| !has_outgoing.contains(&step.id) && index_by_id.contains_key(&step.id))
        .take(MAX_STEPS)
        .map(|step| {
            if step.kind == StepKind::Hole {
                hole_site_ids
                    .get(&step.id)
                    .cloned()
                    .unwrap_or_else(|| truncate_chars(&step.id, MAX_ID_CHARS))
            } else {
                truncate_chars(&step.id, MAX_ID_CHARS)
            }
        })
        .collect();
    if !sink.is_empty() {
        graph.insert("sink".to_owned(), json!(sink));
    }
    if !hole_values.is_empty() {
        graph.insert("holes".to_owned(), Value::Array(hole_values));
    }
    if truncated {
        graph.insert("truncated".to_owned(), json!(true));
    }

    (Value::Object(graph), phase_names, phase_alongside_out)
}

fn step_lane_name(step: &StepSpec) -> String {
    match step.kind {
        StepKind::Hole => "main".to_owned(),
        StepKind::Report | StepKind::Checkpoint => "workspace".to_owned(),
        StepKind::Ask | StepKind::Question => step
            .actor
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(&step.id)
            .to_owned(),
    }
}

fn hole_site_id(step_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(step_id.as_bytes());
    let digest = hasher.finalize();
    let hex = format!(
        "{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    );
    format!("hole#{hex}")
}

// ————————————————————————————————————————————————————————————————
// 并发闸门（支持运行中 amend 就地调整上限）
// ————————————————————————————————————————————————————————————————

struct GateState {
    in_flight: usize,
    limit: usize,
}

/// 取消安全、支持热更新上限的并发闸门；锁绝不跨越 `.await`。
pub struct ConcurrencyGate {
    state: Mutex<GateState>,
    notify: Notify,
}

impl ConcurrencyGate {
    pub fn new(limit: u64) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(GateState {
                in_flight: 0,
                limit: usize::try_from(clamp_concurrency(limit))
                    .unwrap_or(DEFAULT_CONCURRENCY_LIMIT as usize),
            }),
            notify: Notify::new(),
        })
    }

    pub fn limit(&self) -> u64 {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        u64::try_from(state.limit).unwrap_or(DEFAULT_CONCURRENCY_LIMIT)
    }

    pub fn set_limit(&self, new_limit: u64) {
        let target = usize::try_from(clamp_concurrency(new_limit))
            .unwrap_or(DEFAULT_CONCURRENCY_LIMIT as usize);
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.limit = target;
        }
        // 放宽上限时唤醒全部等待者重新抢占名额。
        self.notify.notify_waiters();
    }

    pub async fn acquire(
        self: &Arc<Self>,
        cancel: &CancellationToken,
    ) -> Option<ConcurrencyPermit> {
        loop {
            // 先注册通知再检查条件，避免唤醒丢失。
            let notified = self.notify.notified();
            {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                if cancel.is_cancelled() {
                    return None;
                }
                if state.in_flight < state.limit {
                    state.in_flight += 1;
                    return Some(ConcurrencyPermit { gate: self.clone() });
                }
            }
            tokio::select! {
                () = cancel.cancelled() => return None,
                () = notified => {}
            }
        }
    }
}

pub struct ConcurrencyPermit {
    gate: Arc<ConcurrencyGate>,
}

impl Drop for ConcurrencyPermit {
    fn drop(&mut self) {
        {
            let mut state = self
                .gate
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.in_flight = state.in_flight.saturating_sub(1);
        }
        self.gate.notify.notify_waiters();
    }
}

// ————————————————————————————————————————————————————————————————
// Journal JSONL 持久化与脱敏重放
// ————————————————————————————————————————————————————————————————

/// 一条已落盘的 journal 事件记录。
#[derive(Debug, Clone, PartialEq)]
pub struct JournalRecord {
    pub sequence: u64,
    pub at: u64,
    pub event_type: String,
    pub event: Value,
}

impl JournalRecord {
    fn to_json(&self) -> Value {
        json!({
            "sequence": self.sequence,
            "at": self.at,
            "type": self.event_type,
            "event": self.event,
        })
    }

    fn from_json(value: &Value) -> Result<Self, String> {
        let Some(obj) = value.as_object() else {
            return Err("journal line must be a JSON object".to_owned());
        };
        let Some(sequence) = obj.get("sequence").and_then(Value::as_u64) else {
            return Err("journal record missing numeric `sequence`".to_owned());
        };
        let Some(at) = obj.get("at").and_then(Value::as_u64) else {
            return Err("journal record missing numeric `at`".to_owned());
        };
        let Some(event_type) = obj.get("type").and_then(Value::as_str) else {
            return Err("journal record missing string `type`".to_owned());
        };
        let event = obj.get("event").cloned().unwrap_or(Value::Null);
        Ok(Self {
            sequence,
            at,
            event_type: event_type.to_owned(),
            event,
        })
    }
}

fn is_sensitive_key(key: &str) -> bool {
    let norm: String = key
        .chars()
        .filter(|c| !matches!(c, '_' | '-'))
        .map(|c| c.to_ascii_lowercase())
        .collect();
    matches!(
        norm.as_str(),
        "apikey"
            | "authorization"
            | "password"
            | "secret"
            | "token"
            | "accesstoken"
            | "refreshtoken"
            | "clientsecret"
    )
}

fn redact_json(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact_secrets(text).into_owned()),
        Value::Array(items) => Value::Array(items.iter().map(redact_json).collect()),
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (key, item) in map {
                let redacted = if is_sensitive_key(key) && item.is_string() {
                    json!("<redacted>")
                } else {
                    redact_json(item)
                };
                out.insert(key.clone(), redacted);
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn journal_file_path(journal_dir: &Path, run_id: &str) -> Result<PathBuf, String> {
    if !is_safe_identifier(run_id) {
        return Err(format!("unsafe run id for journal path: `{run_id}`"));
    }
    Ok(journal_dir.join(format!("{run_id}.jsonl")))
}

async fn append_journal_record(
    journal_dir: &Path,
    run_id: &str,
    created: &AtomicBool,
    record: &JournalRecord,
) -> Result<(), String> {
    let path = journal_file_path(journal_dir, run_id)?;
    let redacted = JournalRecord {
        sequence: record.sequence,
        at: record.at,
        event_type: record.event_type.clone(),
        event: redact_json(&record.event),
    };
    let mut line = serde_json::to_string(&redacted.to_json()).map_err(|error| error.to_string())?;
    line.push('\n');
    if !created.load(Ordering::Acquire) {
        // 首次建档经 atomic_write 创建 Unix 0o600 私有文件；仅在成功落盘后才置位 created，
        // 防止首次失败后后续写入绕过私有权限直接走 append。
        nibi_kernel_fs::atomic_write(
            &path,
            line.as_bytes(),
            WriteOptions {
                mode: FileMode::Private,
                temp_name: TempName::Hidden,
                parent: ParentDir::Create,
                rename_retry: NODE_RENAME_RETRY,
            },
        )
        .await
        .map_err(|error| error.to_string())?;
        created.store(true, Ordering::Release);
        Ok(())
    } else {
        nibi_kernel_fs::append(&path, line.as_bytes())
            .await
            .map_err(|error| error.to_string())
    }
}

/// 读取并重放单个 run 的 JSONL journal（忽略尾部因进程崩溃截断的不完整行）。
pub async fn replay_journal_file(
    journal_dir: &Path,
    run_id: &str,
) -> Result<Vec<JournalRecord>, String> {
    let path = journal_file_path(journal_dir, run_id)?;
    let Some(bytes) = nibi_kernel_fs::read_optional(&path)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(Vec::new());
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed = serde_json::from_str::<Value>(trimmed)
            .map_err(|error| error.to_string())
            .and_then(|value| JournalRecord::from_json(&value));
        match parsed {
            Ok(record) => out.push(record),
            Err(error) => {
                if idx + 1 == lines.len() {
                    tracing::warn!(
                        event = "dwf.rust.journal.partial_tail",
                        run = run_id,
                        error = %error,
                        "ignoring truncated trailing journal line"
                    );
                } else {
                    tracing::warn!(
                        event = "dwf.rust.journal.bad_line",
                        run = run_id,
                        line = idx + 1,
                        error = %error,
                        "skipping malformed journal line"
                    );
                }
            }
        }
    }
    Ok(out)
}

// ————————————————————————————————————————————————————————————————
// 运行快照与内部状态
// ————————————————————————————————————————————————————————————————

/// 运行快照（用于 `amend` / `resume` / `fill_target` / 测试断言）。
#[derive(Debug, Clone, PartialEq)]
pub struct RunSnapshot {
    pub run_id: String,
    pub parent: String,
    pub cwd: String,
    pub name: Option<String>,
    pub script_text: String,
    pub tool_call_id: String,
    pub status: String,
    pub stop_reason: Option<String>,
    pub resumed_from: Option<String>,
    pub superseded_by: Option<String>,
    pub concurrency_limit: u64,
    pub subagent_model: Option<String>,
    pub spent_tokens: u64,
    pub step_outputs: HashMap<String, Value>,
    pub pending_questions: Vec<String>,
    pub holes: Vec<WorkflowFillTargetHole>,
    pub result_text: Option<String>,
    pub error: Option<String>,
    pub draft_path: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
}

struct PendingQuestionWaiter {
    parent: SessionId,
    run_id: String,
    sender: oneshot::Sender<String>,
}

struct OpenHoleWaiter {
    site_id: String,
    step_id: String,
    name: String,
    hole_type: String,
    line: Option<u64>,
    sender: Option<oneshot::Sender<String>>,
    filled: bool,
}

struct RunMutable {
    status: String,
    stop_reason: Option<String>,
    superseded_by: Option<String>,
    script_text: String,
    args: Value,
    subagent_model: Option<String>,
    spent_tokens: u64,
    step_outputs: HashMap<String, Value>,
    question_answers: HashMap<String, String>,
    hole_fills: HashMap<String, String>,
    reports: Vec<Value>,
    result_text: Option<String>,
    error: Option<String>,
    updated_at: u64,
}

struct RunState {
    run_id: String,
    parent: SessionId,
    cwd: String,
    name: Option<String>,
    tool_call_id: String,
    resumed_from: Option<String>,
    draft_path: Option<String>,
    created_at: u64,
    cancel: CancellationToken,
    superseded_flag: AtomicBool,
    gate: Arc<ConcurrencyGate>,
    seq: AtomicU64,
    journal_created: AtomicBool,
    /// 同一个 run 的 journal 追加串行化，保证写入序与 sequence 单调一致。
    journal_gate: tokio::sync::Semaphore,
    mutable: Mutex<RunMutable>,
    holes: Mutex<HashMap<String, OpenHoleWaiter>>,
}

impl RunState {
    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn snapshot(&self) -> RunSnapshot {
        let mut_state = self.mutable.lock().unwrap_or_else(PoisonError::into_inner);
        let holes = self
            .holes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(|hole| WorkflowFillTargetHole {
                site_id: hole.site_id.clone(),
                name: hole.name.clone(),
                hole_type: hole.hole_type.clone(),
                line: hole.line,
                waiting: !hole.filled && hole.sender.is_some(),
            })
            .collect();
        RunSnapshot {
            run_id: self.run_id.clone(),
            parent: self.parent.as_str().to_owned(),
            cwd: self.cwd.clone(),
            name: self.name.clone(),
            script_text: mut_state.script_text.clone(),
            tool_call_id: self.tool_call_id.clone(),
            status: mut_state.status.clone(),
            stop_reason: mut_state.stop_reason.clone(),
            resumed_from: self.resumed_from.clone(),
            superseded_by: mut_state.superseded_by.clone(),
            concurrency_limit: self.gate.limit(),
            subagent_model: mut_state.subagent_model.clone(),
            spent_tokens: mut_state.spent_tokens,
            step_outputs: mut_state.step_outputs.clone(),
            pending_questions: Vec::new(),
            holes,
            result_text: mut_state.result_text.clone(),
            error: mut_state.error.clone(),
            draft_path: self.draft_path.clone(),
            created_at: self.created_at,
            updated_at: mut_state.updated_at,
        }
    }
}

struct EngineShared {
    spawner: Spawner,
    ids: Arc<dyn Ids>,
    clock: Arc<dyn Clock>,
    machine: MachineEnv,
    journal_dir: PathBuf,
    global_workflows_dir: PathBuf,
    models: Arc<dyn ModelDirectory>,
    kernel: Mutex<Option<Weak<dyn Kernel>>>,
    runs: Mutex<HashMap<String, Arc<RunState>>>,
    live: Mutex<HashSet<String>>,
    questions: Mutex<HashMap<String, PendingQuestionWaiter>>,
    question_seq: AtomicU64,
}

impl EngineShared {
    fn kernel(&self) -> Option<Arc<dyn Kernel>> {
        self.kernel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(Weak::upgrade)
    }

    async fn emit(
        &self,
        run: &Arc<RunState>,
        event_type: &str,
        mut payload: Value,
        actor_session_id: Option<String>,
    ) {
        let sequence = run.next_seq();
        let now = self.clock.now_ms();
        let mut stored_event = payload.clone();
        if let Some(obj) = stored_event.as_object_mut() {
            obj.insert("type".to_owned(), json!(event_type));
        } else {
            stored_event = json!({ "type": event_type });
        }
        let record = JournalRecord {
            sequence,
            at: now,
            event_type: event_type.to_owned(),
            event: stored_event,
        };
        {
            let _permit = run.journal_gate.acquire().await;
            if let Err(error) = append_journal_record(
                &self.journal_dir,
                &run.run_id,
                &run.journal_created,
                &record,
            )
            .await
            {
                tracing::warn!(
                    event = "dwf.rust.journal.write_failed",
                    run = %run.run_id,
                    event_type,
                    error = %error,
                    "failed to persist workflow journal event"
                );
            }
        }
        if let Some(obj) = payload.as_object_mut() {
            obj.remove("type");
        }
        let progress = WorkflowRunProgress {
            run_id: run.run_id.clone(),
            tool_call_id: Some(run.tool_call_id.clone()),
            sequence,
            event_type: event_type.to_owned(),
            payload: redact_json(&payload),
            actor_session_id,
        };
        if let Some(kernel) = self.kernel() {
            let _ = kernel.note_workflow_run_progress(&run.parent, progress);
            if matches!(
                event_type,
                "escalation-raised" | "escalation-resolved" | "hole-reached" | "hole-filled"
            ) && let Some(blocked) = kernel.workflow_blocked()
            {
                blocked.open_set_changed(&run.parent, &run.run_id);
            }
        }
    }

    async fn resolve_model(&self, reference: Option<&str>) -> Result<Option<String>, String> {
        let Some(reference) = reference.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let catalog = self.models.catalog().await;
        crate::dwf_engine_client::resolve_model_reference(&catalog, reference).map(Some)
    }

    async fn has_model_catalog(&self) -> bool {
        !self.models.catalog().await.models.is_empty()
    }
}

/// 内置纯 Rust 动态工作流引擎。
pub struct RustWorkflowEngine {
    shared: Arc<EngineShared>,
}

impl RustWorkflowEngine {
    pub fn new(
        spawner: Spawner,
        ids: Arc<dyn Ids>,
        clock: Arc<dyn Clock>,
        machine: MachineEnv,
        database: PathBuf,
        global_workflows_dir: PathBuf,
        models: Arc<dyn ModelDirectory>,
    ) -> Self {
        let journal_dir = database
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(JOURNAL_DIR_NAME);
        Self::with_dirs(
            spawner,
            ids,
            clock,
            machine,
            journal_dir,
            global_workflows_dir,
            models,
        )
    }

    pub fn with_dirs(
        spawner: Spawner,
        ids: Arc<dyn Ids>,
        clock: Arc<dyn Clock>,
        machine: MachineEnv,
        journal_dir: PathBuf,
        global_workflows_dir: PathBuf,
        models: Arc<dyn ModelDirectory>,
    ) -> Self {
        Self {
            shared: Arc::new(EngineShared {
                spawner,
                ids,
                clock,
                machine,
                journal_dir,
                global_workflows_dir,
                models,
                kernel: Mutex::new(None),
                runs: Mutex::new(HashMap::new()),
                live: Mutex::new(HashSet::new()),
                questions: Mutex::new(HashMap::new()),
                question_seq: AtomicU64::new(0),
            }),
        }
    }

    pub fn attach_kernel(&self, kernel: Arc<dyn Kernel>) {
        *self
            .shared
            .kernel
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::downgrade(&kernel));
    }

    #[cfg(test)]
    pub fn journal_dir(&self) -> &Path {
        &self.shared.journal_dir
    }

    pub fn run_snapshot(&self, run_id: &str) -> Option<RunSnapshot> {
        let run = self
            .shared
            .runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(run_id)
            .cloned()?;
        let mut snap = run.snapshot();
        snap.pending_questions = self
            .shared
            .questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter_map(|(qid, waiter)| (waiter.run_id == run_id).then_some(qid.clone()))
            .collect();
        Some(snap)
    }

    #[cfg(test)]
    pub async fn replay_run_events(&self, run_id: &str) -> Result<Vec<JournalRecord>, String> {
        replay_journal_file(&self.shared.journal_dir, run_id).await
    }

    /// 回答一个停驻中的 `question` 步骤（校验父会话归属）。
    pub async fn resolve_question(
        &self,
        session: &SessionId,
        qid: &str,
        answer: &str,
    ) -> WorkflowQuestionResolved {
        let waiter = {
            let mut table = self
                .shared
                .questions
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match table.get(qid) {
                Some(entry) if &entry.parent == session => table.remove(qid),
                Some(_) => {
                    return WorkflowQuestionResolved::Rejected {
                        reason: "unknown_question".to_owned(),
                        message: format!("Question `{qid}` does not belong to this session."),
                    };
                }
                None => {
                    return WorkflowQuestionResolved::Rejected {
                        reason: "unknown_question".to_owned(),
                        message: format!("Question `{qid}` is not waiting for an answer."),
                    };
                }
            }
        };
        let Some(waiter) = waiter else {
            return WorkflowQuestionResolved::Rejected {
                reason: "already_resolved".to_owned(),
                message: format!("Question `{qid}` was already resolved."),
            };
        };
        if waiter.sender.send(answer.to_owned()).is_err() {
            return WorkflowQuestionResolved::Rejected {
                reason: "run_not_in_flight".to_owned(),
                message: format!(
                    "Workflow run `{}` is no longer waiting on `{qid}`.",
                    waiter.run_id
                ),
            };
        }
        WorkflowQuestionResolved::Answered {
            qid: qid.to_owned(),
        }
    }

    /// 提交并异步启动一个已校验工作流（供 `author_execute` / `start_saved` / `amend` / `resume` 复用）。
    #[expect(
        clippy::too_many_arguments,
        reason = "internal launcher takes explicit run lineage, spec, and override parameters"
    )]
    async fn launch_compiled(
        &self,
        run_id: String,
        parent: SessionId,
        cwd: String,
        tool_call_id: String,
        script_text: String,
        compiled: CompiledWorkflow,
        args: Value,
        name_override: Option<String>,
        concurrency_override: Option<u64>,
        subagent_model: Option<String>,
        resumed_from: Option<String>,
        warm_cache: HashMap<String, Value>,
        draft_path: Option<String>,
    ) -> Result<WorkflowRunStarted, WorkflowEngineError> {
        let now = self.shared.clock.now_ms();
        let name = name_override
            .or_else(|| compiled.spec.name.clone())
            .filter(|n| !n.trim().is_empty());
        let effective_limit = compiled.effective_concurrency(concurrency_override);
        let cancel = CancellationToken::new();
        let gate = ConcurrencyGate::new(effective_limit);
        let mut initial_holes = HashMap::new();
        for step in &compiled.spec.steps {
            if step.kind == StepKind::Hole
                && !warm_cache.contains_key(&step.id)
                && let Some(site_id) = compiled.hole_site_ids.get(&step.id)
            {
                initial_holes.insert(
                    site_id.clone(),
                    OpenHoleWaiter {
                        site_id: site_id.clone(),
                        step_id: step.id.clone(),
                        name: step.hole_name.clone().unwrap_or_else(|| step.id.clone()),
                        hole_type: step
                            .hole_type
                            .clone()
                            .unwrap_or_else(|| "unknown".to_owned()),
                        line: step.line,
                        sender: None,
                        filled: false,
                    },
                );
            }
        }
        let run = Arc::new(RunState {
            run_id: run_id.clone(),
            parent,
            cwd,
            name,
            tool_call_id: tool_call_id.clone(),
            resumed_from,
            draft_path,
            created_at: now,
            cancel,
            superseded_flag: AtomicBool::new(false),
            gate,
            seq: AtomicU64::new(0),
            journal_created: AtomicBool::new(false),
            journal_gate: tokio::sync::Semaphore::new(1),
            mutable: Mutex::new(RunMutable {
                status: "running".to_owned(),
                stop_reason: None,
                superseded_by: None,
                script_text,
                args,
                subagent_model,
                spent_tokens: 0,
                step_outputs: warm_cache,
                question_answers: HashMap::new(),
                hole_fills: HashMap::new(),
                reports: Vec::new(),
                result_text: None,
                error: None,
                updated_at: now,
            }),
            holes: Mutex::new(initial_holes),
        });
        {
            self.shared
                .runs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(run_id.clone(), run.clone());
            self.shared
                .live
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(run_id.clone());
        }

        let shared = self.shared.clone();
        self.shared.spawner.spawn("dwf-rust-run", async move {
            execute_run(shared, run, compiled).await;
        });

        Ok(WorkflowRunStarted {
            run_id,
            tool_call_id,
            superseded_run_id: None,
            settings_turn: None,
            launch_turn: None,
        })
    }

    async fn read_saved_entry(
        &self,
        workspace_path: &str,
        name: &str,
        scope: &str,
    ) -> Result<(PathBuf, WorkflowSpec, String), WorkflowEngineError> {
        validate_workflow_name(name)
            .map_err(|msg| WorkflowEngineError::with_message("invalid_name", msg))?;
        let dir = self.scope_dir(workspace_path, scope)?;
        let candidates = [
            dir.join(format!("{name}.dwf.json")),
            dir.join(format!("{name}.json")),
            dir.join(format!("{name}.dwf.dsl")),
            dir.join(format!("{name}.dwf.ts")),
        ];
        for path in candidates {
            ensure_inside_dir(&dir, &path).await?;
            match read_workflow_file_bounded(&path).await {
                Ok(Some(text)) => {
                    let spec = parse_workflow_spec(&text).map_err(|error| {
                        WorkflowEngineError::with_message(error.code, error.message)
                    })?;
                    return Ok((path, spec, text));
                }
                Ok(None) => continue,
                Err(error) => {
                    return Err(WorkflowEngineError::with_message("read_failed", error));
                }
            }
        }
        Err(WorkflowEngineError::with_message(
            "not_found",
            format!("Saved workflow `{name}` was not found in scope `{scope}`."),
        ))
    }

    fn scope_dir(&self, workspace_path: &str, scope: &str) -> Result<PathBuf, WorkflowEngineError> {
        match scope {
            "project" => Ok(PathBuf::from(workspace_path).join(WORKFLOWS_REL_DIR)),
            "global" => Ok(self.shared.global_workflows_dir.clone()),
            other => Err(WorkflowEngineError::with_message(
                "invalid_scope",
                format!("Unknown workflow scope `{other}`; expected `project` or `global`."),
            )),
        }
    }

    async fn list_saved_in_dir(&self, dir: &Path, scope: &str) -> (Vec<Value>, Vec<Value>) {
        let workspace = WorkspaceRef {
            environment: nibi_kernel_api::ids::EnvironmentId::new(
                nibi_kernel_api::env_registry::LOCAL_MACHINE,
            ),
            root: EnvPath::new(dir.to_string_lossy()),
        };
        let entries = match self
            .shared
            .machine
            .files()
            .list_dir(
                &workspace,
                ListDir {
                    path: EnvPath::new(dir.to_string_lossy()),
                },
            )
            .await
        {
            Ok(entries) => entries,
            Err(_) => return (Vec::new(), Vec::new()),
        };
        let mut valid = Vec::new();
        let mut invalid = Vec::new();
        for entry in entries {
            if entry.kind != FileKind::File {
                continue;
            }
            let Some(name) = strip_workflow_extension(&entry.name) else {
                continue;
            };
            if validate_workflow_name(name).is_err() {
                continue;
            }
            let path = dir.join(&entry.name);
            if ensure_inside_dir(dir, &path).await.is_err() {
                continue;
            }
            let text = match read_workflow_file_bounded(&path).await {
                Ok(Some(text)) => text,
                Ok(None) => continue,
                Err(error) => {
                    invalid.push(json!({
                        "name": name,
                        "scope": scope,
                        "path": path.to_string_lossy(),
                        "error": error,
                    }));
                    continue;
                }
            };
            match parse_workflow_spec(&text) {
                Ok(spec) => {
                    let mut item = Map::new();
                    item.insert("name".to_owned(), json!(name));
                    item.insert("scope".to_owned(), json!(scope));
                    item.insert("path".to_owned(), json!(path.to_string_lossy()));
                    if let Some(desc) = spec.description {
                        item.insert("description".to_owned(), json!(desc));
                    }
                    if let Some(when) = spec.when_to_use {
                        item.insert("whenToUse".to_owned(), json!(when));
                    }
                    if let Some(args) = spec.args {
                        item.insert("args".to_owned(), args);
                    }
                    valid.push(Value::Object(item));
                }
                Err(error) => {
                    invalid.push(json!({
                        "name": name,
                        "scope": scope,
                        "path": path.to_string_lossy(),
                        "error": error.message,
                    }));
                }
            }
        }
        (valid, invalid)
    }

    async fn adjustable_settings_block(&self) -> Value {
        let has_catalog = self.shared.has_model_catalog().await;
        json!({
            "subagent_model": has_catalog,
            "concurrency_ceiling": DEFAULT_CONCURRENCY_LIMIT,
        })
    }

    async fn prepare_script_source(
        &self,
        input: &Value,
        cwd: &str,
        has_loaded_skill: bool,
    ) -> Result<(String, CompiledWorkflow, Value), Value> {
        let has_script = input.get("script").and_then(Value::as_str).is_some();
        let has_path = input.get("path").and_then(Value::as_str).is_some();
        let has_saved = input.get("saved").and_then(Value::as_object).is_some();
        let sources = usize::from(has_script) + usize::from(has_path) + usize::from(has_saved);
        if sources != 1 {
            return Err(json!({
                "ok": false,
                "errorCode": 400,
                "message": "Provide exactly one workflow source: `script`, `saved`, or `path`.",
            }));
        }
        // 与 Node 同规：内联或文件提交需先加载 dynamic-workflows 技能；saved 免门。
        if !has_saved && !has_loaded_skill {
            return Err(json!({
                "ok": false,
                "errorCode": 403,
                "message": format!(
                    "Load the `{DYNAMIC_WORKFLOW_SKILL}` skill with the Skill tool before authoring or revising a workflow script."
                ),
            }));
        }

        let mut resolved = input.clone();
        let script_text = if let Some(inline) = input.get("script").and_then(Value::as_str) {
            inline.to_owned()
        } else if let Some(path_str) = input.get("path").and_then(Value::as_str) {
            let abs = resolve_safe_path(cwd, path_str, true)
                .await
                .map_err(|msg| json!({ "ok": false, "errorCode": 400, "message": msg }))?;
            read_workflow_file_bounded(&abs)
                .await
                .map_err(|error| json!({ "ok": false, "errorCode": 400, "message": error }))?
                .ok_or_else(|| {
                    json!({
                        "ok": false,
                        "errorCode": 404,
                        "message": format!("Workflow file `{path_str}` does not exist."),
                    })
                })?
        } else {
            let saved = input.get("saved").and_then(Value::as_object).ok_or_else(
                || json!({ "ok": false, "errorCode": 400, "message": "Invalid `saved` object." }),
            )?;
            let name = saved
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let scope = match saved.get("scope").and_then(Value::as_str) {
                Some(scope) => scope,
                None => {
                    if self.read_saved_entry(cwd, name, "project").await.is_ok() {
                        "project"
                    } else {
                        "global"
                    }
                }
            };
            let (path, _spec, text) =
                self.read_saved_entry(cwd, name, scope)
                    .await
                    .map_err(|error| {
                        json!({
                            "ok": false,
                            "errorCode": 404,
                            "message": error.message.unwrap_or(error.reason),
                        })
                    })?;
            if let Some(obj) = resolved.get_mut("saved").and_then(Value::as_object_mut) {
                obj.insert("scope".to_owned(), json!(scope));
                obj.insert("path".to_owned(), json!(path.to_string_lossy()));
            }
            text
        };

        let compiled = parse_and_compile(&script_text).map_err(|error| {
            let display = json!({
                "kind": "create_workflow",
                "ok": false,
                "errorCount": error.diagnostics.len(),
                "diagnostics": diagnostics_to_json(&error.diagnostics),
            });
            json!({
                "ok": false,
                "errorCode": 400,
                "message": error.message,
                "display": display,
            })
        })?;
        // 在解析后入参里保存归一化文本供 author_execute 使用（不覆盖原始字段语义）。
        if let Some(obj) = resolved.as_object_mut()
            && has_path
        {
            obj.insert("_resolved_script".to_owned(), json!(script_text));
        }
        Ok((script_text, compiled, resolved))
    }

    async fn read_script_for_amend(
        &self,
        run_id: &str,
    ) -> Option<(String, Option<String>, String, SessionId)> {
        if let Some(run) = self
            .shared
            .runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(run_id)
            .cloned()
        {
            let snap = run.snapshot();
            return Some((snap.script_text, snap.name, snap.cwd, run.parent.clone()));
        }
        let records = replay_journal_file(&self.shared.journal_dir, run_id)
            .await
            .ok()?;
        let launched = records.iter().find(|r| r.event_type == "run-launched")?;
        let script = launched.event["scriptText"].as_str()?.to_owned();
        let name = launched.event["name"].as_str().map(str::to_owned);
        let cwd = launched.event["cwd"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let parent = SessionId::new(
            launched.event["parentSessionId"]
                .as_str()
                .unwrap_or_default(),
        );
        Some((script, name, cwd, parent))
    }

    async fn collect_cached_outputs(&self, run_id: &str) -> HashMap<String, Value> {
        if let Some(run) = self
            .shared
            .runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(run_id)
            .cloned()
        {
            return run
                .mutable
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .step_outputs
                .clone();
        }
        let mut cache = HashMap::new();
        if let Ok(records) = replay_journal_file(&self.shared.journal_dir, run_id).await {
            for record in records {
                if record.event_type == "node-settled"
                    && record.event["outcome"].as_str() == Some("ok")
                    && let Some(site_id) = record.event["instance"]["siteId"].as_str()
                    && let Some(output) = record.event.get("output")
                {
                    cache.insert(site_id.to_owned(), output.clone());
                }
            }
        }
        cache
    }
}

// ————————————————————————————————————————————————————————————————
// DAG 执行驱动器
// ————————————————————————————————————————————————————————————————

struct StepDone {
    idx: usize,
    step_id: String,
    result: StepOutcome,
}

enum StepOutcome {
    Ok {
        output: Value,
        tokens: u64,
    },
    Failed {
        code: &'static str,
        message: String,
        tokens: u64,
    },
    Cancelled {
        tokens: u64,
    },
}

async fn execute_run(shared: Arc<EngineShared>, run: Arc<RunState>, compiled: CompiledWorkflow) {
    let (script_text, args, subagent_model, pre_cached) = {
        let mut_state = run.mutable.lock().unwrap_or_else(PoisonError::into_inner);
        (
            mut_state.script_text.clone(),
            mut_state.args.clone(),
            mut_state.subagent_model.clone(),
            mut_state.step_outputs.clone(),
        )
    };

    // 启动事件序列：run-started → run-launched（供 GPUI 调试器与 journal 重放消费）。
    let mut started_payload = json!({});
    if let Some(resumed_from) = &run.resumed_from {
        started_payload["resumedFrom"] = json!(resumed_from);
    }
    shared
        .emit(&run, "run-started", started_payload, None)
        .await;

    let mut launched_payload = json!({
        "parentSessionId": run.parent.as_str(),
        "cwd": run.cwd,
        "scriptText": script_text,
        "maxConcurrency": run.gate.limit(),
    });
    if let Some(name) = &run.name {
        launched_payload["name"] = json!(name);
    }
    if let Some(model) = &subagent_model {
        launched_payload["subagentModel"] = json!(model);
    }
    if !compiled.phase_names.is_empty() {
        launched_payload["phaseNames"] = json!(compiled.phase_names);
    }
    if let Some(alongside) = &compiled.phase_alongside {
        launched_payload["phaseAlongside"] = json!(alongside);
    }
    if let Some(holes) = compiled.causality_graph.get("holes") {
        launched_payload["holes"] = holes.clone();
    }
    if !args.is_null() {
        launched_payload["args"] = args.clone();
    }
    shared
        .emit(&run, "run-launched", launched_payload, None)
        .await;

    let total = compiled.spec.steps.len();
    let mut remaining_deps: Vec<usize> = compiled
        .spec
        .steps
        .iter()
        .map(|step| step.depends_on.iter().collect::<HashSet<_>>().len())
        .collect();
    let mut done_flags = vec![false; total];
    let mut failed_info: Option<(&'static str, String)> = None;
    let mut phase_entered: HashSet<String> = HashSet::new();
    let mut created_actors: HashSet<String> = HashSet::new();
    let mut actor_sessions: HashMap<String, SessionId> = HashMap::new();
    let mut in_flight = 0usize;
    let mut last_output_text: Option<String> = None;

    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<StepDone>();

    // 先回放热缓存命中的已完成步骤。
    let mut ready_queue: VecDeque<usize> = VecDeque::new();
    for &idx in &compiled.topo_order {
        let step = &compiled.spec.steps[idx];
        if let Some(cached) = pre_cached.get(&step.id) {
            done_flags[idx] = true;
            last_output_text = Some(value_to_text(cached));
            shared
                .emit(
                    &run,
                    "node-settled",
                    json!({
                        "instance": { "siteId": step.id, "ordinal": 1 },
                        "kind": step.kind.as_str(),
                        "outcome": "ok",
                        "cached": true,
                        "output": cached,
                    }),
                    None,
                )
                .await;
            for &dep_idx in &compiled.dependents[idx] {
                remaining_deps[dep_idx] = remaining_deps[dep_idx].saturating_sub(1);
            }
        }
    }
    for (idx, &deps) in remaining_deps.iter().enumerate() {
        if !done_flags[idx] && deps == 0 {
            ready_queue.push_back(idx);
        }
    }

    loop {
        // 取消或已失败时不再派发新步骤。
        if !run.cancel.is_cancelled() && failed_info.is_none() {
            while let Some(idx) = ready_queue.pop_front() {
                if done_flags[idx] {
                    continue;
                }
                let step = compiled.spec.steps[idx].clone();
                if let Some(phase_name) = step.phase.as_deref().filter(|p| !p.trim().is_empty())
                    && phase_entered.insert(phase_name.to_owned())
                {
                    shared
                        .emit(
                            &run,
                            "phase-entered",
                            json!({ "name": phase_name, "ordinal": 1 }),
                            None,
                        )
                        .await;
                }

                let actor_site = step_lane_name(&step);
                let actor_session = if step.kind == StepKind::Ask || step.kind == StepKind::Question
                {
                    let first = created_actors.insert(actor_site.clone());
                    let child = actor_sessions
                        .entry(actor_site.clone())
                        .or_insert_with(|| {
                            SessionId::new(format!(
                                "sess_dwf_{}",
                                shared.ids.uuid().replace(['-', ':'], "")
                            ))
                        })
                        .clone();
                    if first {
                        let mut actor_payload = json!({
                            "actor": { "siteId": actor_site, "ordinal": 1 },
                            "name": actor_site,
                        });
                        if let Some(phase) = &step.phase {
                            actor_payload["phaseName"] = json!(phase);
                        }
                        if let Some(model) = step.model.as_deref().or(subagent_model.as_deref()) {
                            actor_payload["model"] = json!(model);
                        }
                        shared
                            .emit(
                                &run,
                                "actor-created",
                                actor_payload,
                                Some(child.as_str().to_owned()),
                            )
                            .await;
                        if let Some(kernel) = shared.kernel() {
                            let _ = kernel.note_workflow_lifecycle(
                                &run.parent,
                                WorkflowLifecycleFact {
                                    run_id: run.run_id.clone(),
                                    phase: WorkflowLifecyclePhase::ActorSpawned,
                                    tool_call_id: Some(run.tool_call_id.clone()),
                                    agent_id: Some(format!("{actor_site}@1")),
                                    child_session_id: Some(child.as_str().to_owned()),
                                    status: None,
                                    stop_reason: None,
                                    error_message: None,
                                    source_command_id: None,
                                },
                            );
                        }
                    }
                    Some((child, first))
                } else {
                    None
                };

                in_flight += 1;
                let shared_task = shared.clone();
                let run_task = run.clone();
                let tx = done_tx.clone();
                let hole_site = compiled.hole_site_ids.get(&step.id).cloned();
                let default_model = subagent_model.clone();
                let step_args = args.clone();
                shared.spawner.spawn("dwf-rust-step", async move {
                    let result = execute_step(
                        shared_task,
                        run_task,
                        &step,
                        &actor_site,
                        actor_session,
                        hole_site,
                        &step_args,
                        default_model,
                    )
                    .await;
                    let _ = tx.send(StepDone {
                        idx,
                        step_id: step.id,
                        result,
                    });
                });
            }
        }

        if in_flight == 0 {
            break;
        }

        let Some(done) = done_rx.recv().await else {
            break;
        };
        in_flight = in_flight.saturating_sub(1);
        done_flags[done.idx] = true;

        let tokens = match &done.result {
            StepOutcome::Ok { tokens, .. }
            | StepOutcome::Failed { tokens, .. }
            | StepOutcome::Cancelled { tokens } => *tokens,
        };
        if tokens > 0 {
            let total_tokens = {
                let mut state = run.mutable.lock().unwrap_or_else(PoisonError::into_inner);
                state.spent_tokens = state.spent_tokens.saturating_add(tokens);
                state.spent_tokens
            };
            shared
                .emit(
                    &run,
                    "usage-updated",
                    json!({ "spentTokens": total_tokens }),
                    None,
                )
                .await;
        }

        match done.result {
            StepOutcome::Ok { output, .. } => {
                let text = value_to_text(&output);
                last_output_text = Some(text);
                {
                    let mut state = run.mutable.lock().unwrap_or_else(PoisonError::into_inner);
                    state.step_outputs.insert(done.step_id.clone(), output);
                }
                for &next in &compiled.dependents[done.idx] {
                    remaining_deps[next] = remaining_deps[next].saturating_sub(1);
                    if remaining_deps[next] == 0 && !done_flags[next] {
                        ready_queue.push_back(next);
                    }
                }
            }
            StepOutcome::Failed { code, message, .. } => {
                if failed_info.is_none() {
                    failed_info = Some((code, message));
                }
                // 某一步失败后取消剩余兄弟任务，避免无谓消耗 token。
                run.cancel.cancel();
            }
            StepOutcome::Cancelled { .. } => {}
        }
    }

    // 清理本 run 仍悬停的 question 与 hole 等待项，避免内存泄漏。
    {
        shared
            .questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, waiter| waiter.run_id != run.run_id);
        run.holes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    let superseded = run.superseded_flag.load(Ordering::Acquire);
    let now = shared.clock.now_ms();
    let (status, stop_reason, error_pair, superseded_by, result_text, reports, spent_tokens) = {
        let mut state = run.mutable.lock().unwrap_or_else(PoisonError::into_inner);
        state.updated_at = now;
        if superseded {
            state.status = "stopped".to_owned();
            state.stop_reason = Some("superseded".to_owned());
        } else if let Some((code, message)) = failed_info {
            state.status = "errored".to_owned();
            state.error = Some(message.clone());
            return_or_store_error(&mut state, code, &message);
        } else if run.cancel.is_cancelled() {
            state.status = "stopped".to_owned();
            state.stop_reason = Some("user".to_owned());
        } else {
            state.status = "completed".to_owned();
            state.result_text = last_output_text;
        }
        (
            state.status.clone(),
            state.stop_reason.clone(),
            state.error.clone(),
            state.superseded_by.clone(),
            state.result_text.clone(),
            state.reports.clone(),
            state.spent_tokens,
        )
    };

    let mut settlement = json!({ "status": status });
    if status == "stopped" {
        if let Some(reason) = &stop_reason {
            settlement["stopReason"] = json!(reason);
            settlement["reason"] = json!(reason);
        }
        if stop_reason.as_deref() == Some("superseded") {
            if let Some(by) = &superseded_by {
                settlement["supersededBy"] = json!(by);
            }
        } else {
            settlement["resumable"] = json!(true);
        }
    }
    if status == "errored" {
        let message = error_pair
            .clone()
            .unwrap_or_else(|| "Workflow run failed".to_owned());
        settlement["error"] = json!({
            "code": "StepFailed",
            "message": message,
        });
    }
    if status == "completed"
        && let Some(text) = &result_text
    {
        settlement["artifact"] = json!(text);
    }

    shared
        .emit(&run, "run-settled", settlement.clone(), None)
        .await;
    shared
        .live
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&run.run_id);

    if let Some(kernel) = shared.kernel() {
        let _ = kernel.note_workflow_lifecycle(
            &run.parent,
            WorkflowLifecycleFact {
                run_id: run.run_id.clone(),
                phase: WorkflowLifecyclePhase::RunSettled,
                tool_call_id: Some(run.tool_call_id.clone()),
                agent_id: None,
                child_session_id: None,
                status: Some(status.clone()),
                stop_reason: stop_reason.clone(),
                error_message: error_pair.clone(),
                source_command_id: None,
            },
        );
        // 被修订替代的 run 不再投终态通知，与 SidecarEngine 一致。
        if !superseded {
            let facts = crate::dwf_run_notification::RunNoticeFacts {
                name: run.name.clone(),
                tool_call_id: Some(run.tool_call_id.clone()),
                script_path: run.draft_path.clone(),
                reports: reports.iter().take(MAX_REPORT_PREVIEW).cloned().collect(),
                report_count: u64::try_from(reports.len()).unwrap_or(0),
                artifacts: Vec::new(),
                spent_tokens: Some(spent_tokens),
                duration_ms: Some(now.saturating_sub(run.created_at)),
            };
            if let Some((text, manifest)) = crate::dwf_run_notification::compose_run_settled_notice(
                &run.run_id,
                Some(&run.tool_call_id),
                &facts,
                &settlement,
            ) {
                let mut origin_meta = json!({
                    "backgroundSource": "workflow",
                    "title": run.name.as_deref().unwrap_or(&run.run_id),
                    "workId": run.run_id,
                });
                origin_meta["workflowNotification"] = manifest;
                if let Some(notices) = kernel.workflow_notices() {
                    notices.notify_with(&run.parent, text, Some(origin_meta));
                }
            }
        }
    }
}

fn return_or_store_error(state: &mut RunMutable, _code: &str, message: &str) {
    state.error = Some(message.to_owned());
}

#[expect(
    clippy::too_many_arguments,
    reason = "executes one workflow step with resolved actor, hole, args, and model context"
)]
async fn execute_step(
    shared: Arc<EngineShared>,
    run: Arc<RunState>,
    step: &StepSpec,
    actor_site: &str,
    actor_session: Option<(SessionId, bool)>,
    hole_site: Option<String>,
    args: &Value,
    default_model: Option<String>,
) -> StepOutcome {
    let instance_id = if step.kind == StepKind::Hole {
        hole_site.clone().unwrap_or_else(|| step.id.clone())
    } else {
        step.id.clone()
    };
    let raw_prompt = step.prompt.as_deref().unwrap_or_default();
    let interpolated_prompt = {
        let state = run.mutable.lock().unwrap_or_else(PoisonError::into_inner);
        interpolate_template(
            raw_prompt,
            args,
            &state.step_outputs,
            &state.hole_fills,
            &state.question_answers,
        )
    };
    let mut queued_payload = json!({
        "instance": { "siteId": instance_id, "ordinal": 1 },
        "kind": step.kind.graph_kind(),
        "instructionsHead": truncate_chars(&interpolated_prompt, 240),
    });
    if let Some(phase) = &step.phase {
        queued_payload["phaseName"] = json!(phase);
    }
    if actor_session.is_some() {
        queued_payload["actor"] = json!({ "siteId": actor_site, "ordinal": 1 });
    }
    shared.emit(&run, "node-queued", queued_payload, None).await;

    let Some(_permit) = run.gate.acquire(&run.cancel).await else {
        shared
            .emit(
                &run,
                "node-settled",
                json!({
                    "instance": { "siteId": instance_id, "ordinal": 1 },
                    "outcome": "cancelled",
                }),
                None,
            )
            .await;
        return StepOutcome::Cancelled { tokens: 0 };
    };

    let actor_session_id_str = actor_session.as_ref().map(|(s, _)| s.as_str().to_owned());
    let mut dispatched_payload = json!({
        "instance": { "siteId": instance_id, "ordinal": 1 },
        "kind": step.kind.graph_kind(),
    });
    if let Some(phase) = &step.phase {
        dispatched_payload["phaseName"] = json!(phase);
    }
    if actor_session.is_some() {
        dispatched_payload["actor"] = json!({ "siteId": actor_site, "ordinal": 1 });
        dispatched_payload["actorName"] = json!(actor_site);
    }
    if let Some(model) = step.model.as_deref().or(default_model.as_deref()) {
        dispatched_payload["actorModel"] = json!(model);
    }
    shared
        .emit(
            &run,
            "node-dispatched",
            dispatched_payload,
            actor_session_id_str.clone(),
        )
        .await;

    match step.kind {
        StepKind::Checkpoint => {
            let output = json!({ "step": step.id, "status": "ok" });
            shared
                .emit(
                    &run,
                    "node-settled",
                    json!({
                        "instance": { "siteId": step.id, "ordinal": 1 },
                        "outcome": "ok",
                        "output": output,
                    }),
                    None,
                )
                .await;
            StepOutcome::Ok { output, tokens: 0 }
        }
        StepKind::Report => {
            let item = json!(interpolated_prompt);
            {
                let mut state = run.mutable.lock().unwrap_or_else(PoisonError::into_inner);
                state.reports.push(item.clone());
            }
            let mut report_payload = json!({
                "instance": { "siteId": step.id, "ordinal": 1 },
                "item": item,
            });
            if let Some(artifact_id) = &step.artifact_id {
                report_payload["artifactId"] = json!(artifact_id);
            }
            shared.emit(&run, "report", report_payload, None).await;
            let output = json!(interpolated_prompt);
            shared
                .emit(
                    &run,
                    "node-settled",
                    json!({
                        "instance": { "siteId": step.id, "ordinal": 1 },
                        "outcome": "ok",
                        "output": output,
                    }),
                    None,
                )
                .await;
            StepOutcome::Ok { output, tokens: 0 }
        }
        StepKind::Question => {
            let q_seq = shared.question_seq.fetch_add(1, Ordering::Relaxed) + 1;
            let short_run: String = run.run_id.chars().take(16).collect();
            let qid = format!("dwfq-{short_run}-{q_seq}");
            let raw_q = step
                .question
                .as_deref()
                .or(step.prompt.as_deref())
                .unwrap_or_default();
            let question_text = {
                let state = run.mutable.lock().unwrap_or_else(PoisonError::into_inner);
                interpolate_template(
                    raw_q,
                    args,
                    &state.step_outputs,
                    &state.hole_fills,
                    &state.question_answers,
                )
            };
            let context_text = step.context.as_deref().map(|ctx| {
                let state = run.mutable.lock().unwrap_or_else(PoisonError::into_inner);
                interpolate_template(
                    ctx,
                    args,
                    &state.step_outputs,
                    &state.hole_fills,
                    &state.question_answers,
                )
            });
            let (tx, rx) = oneshot::channel();
            shared
                .questions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    qid.clone(),
                    PendingQuestionWaiter {
                        parent: run.parent.clone(),
                        run_id: run.run_id.clone(),
                        sender: tx,
                    },
                );
            let asked_at = shared.clock.now_ms();
            let mut esc_payload = json!({
                "qid": qid,
                "actor": { "siteId": actor_site, "ordinal": 1 },
                "actorName": actor_site,
                "question": question_text,
                "askedAt": asked_at,
            });
            if let Some(ctx) = &context_text {
                esc_payload["context"] = json!(ctx);
            }
            shared
                .emit(
                    &run,
                    "node-waiting",
                    json!({ "instance": { "siteId": step.id, "ordinal": 1 } }),
                    actor_session_id_str.clone(),
                )
                .await;
            shared
                .emit(
                    &run,
                    "escalation-raised",
                    esc_payload,
                    actor_session_id_str.clone(),
                )
                .await;

            if let Some(kernel) = shared.kernel()
                && let Some(notices) = kernel.workflow_notices()
            {
                let mut manifest = json!({
                    "kind": "escalation",
                    "qid": qid,
                    "actor": format!("{actor_site}@1"),
                    "question": question_text,
                });
                if let Some(ctx) = &context_text {
                    manifest["context"] = json!(ctx);
                }
                let origin_meta = json!({
                    "backgroundSource": "workflow",
                    "title": run.name.as_deref().unwrap_or(&run.run_id),
                    "workId": run.run_id,
                    "workflowNotification": manifest,
                });
                let notice_text = format!(
                    "<workflow-escalation run-id=\"{}\" qid=\"{}\">{}</workflow-escalation>",
                    escape_xml_attr(&run.run_id),
                    escape_xml_attr(&qid),
                    escape_xml_attr(&redact_secrets(&question_text))
                );
                notices.notify_with(&run.parent, notice_text, Some(origin_meta));
            }

            tokio::select! {
                () = run.cancel.cancelled() => {
                    shared
                        .questions
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&qid);
                    shared
                        .emit(
                            &run,
                            "node-settled",
                            json!({
                                "instance": { "siteId": step.id, "ordinal": 1 },
                                "outcome": "cancelled",
                            }),
                            actor_session_id_str,
                        )
                        .await;
                    StepOutcome::Cancelled { tokens: 0 }
                }
                received = rx => {
                    let Ok(answer) = received else {
                        return StepOutcome::Cancelled { tokens: 0 };
                    };
                    {
                        let mut state = run.mutable.lock().unwrap_or_else(PoisonError::into_inner);
                        state.question_answers.insert(step.id.clone(), answer.clone());
                    }
                    shared
                        .emit(
                            &run,
                            "escalation-resolved",
                            json!({ "qid": qid }),
                            actor_session_id_str.clone(),
                        )
                        .await;
                    let output = json!(answer);
                    shared
                        .emit(
                            &run,
                            "node-settled",
                            json!({
                                "instance": { "siteId": step.id, "ordinal": 1 },
                                "outcome": "ok",
                                "output": output,
                            }),
                            actor_session_id_str,
                        )
                        .await;
                    StepOutcome::Ok { output, tokens: 0 }
                }
            }
        }
        StepKind::Hole => {
            let site_id = hole_site.unwrap_or_else(|| hole_site_id(&step.id));
            let hole_name = step.hole_name.clone().unwrap_or_else(|| step.id.clone());
            let hole_type = step
                .hole_type
                .clone()
                .unwrap_or_else(|| "unknown".to_owned());
            let (tx, rx) = oneshot::channel();
            {
                let mut holes = run.holes.lock().unwrap_or_else(PoisonError::into_inner);
                holes.insert(
                    site_id.clone(),
                    OpenHoleWaiter {
                        site_id: site_id.clone(),
                        step_id: step.id.clone(),
                        name: hole_name.clone(),
                        hole_type: hole_type.clone(),
                        line: step.line,
                        sender: Some(tx),
                        filled: false,
                    },
                );
            }
            shared
                .emit(
                    &run,
                    "node-waiting",
                    json!({ "instance": { "siteId": site_id, "ordinal": 1 } }),
                    None,
                )
                .await;
            let hole_event = json!({
                "instance": { "siteId": site_id, "ordinal": 1 },
                "name": hole_name,
                "type": hole_type,
                "prompt": truncate_chars(&interpolated_prompt, 500),
            });
            shared
                .emit(&run, "hole-reached", hole_event.clone(), None)
                .await;
            if let Some(kernel) = shared.kernel()
                && let Some(notices) = kernel.workflow_notices()
                && let Some((notice_text, manifest)) =
                    crate::dwf_run_notification::compose_hole_reached_notice(
                        &run.run_id,
                        &hole_event,
                        run.name.as_deref(),
                        run.draft_path.as_deref(),
                    )
            {
                let origin_meta = json!({
                    "backgroundSource": "workflow",
                    "title": run.name.as_deref().unwrap_or(&run.run_id),
                    "workId": run.run_id,
                    "workflowNotification": manifest,
                });
                notices.notify_with(&run.parent, notice_text, Some(origin_meta));
            }
            tokio::select! {
                () = run.cancel.cancelled() => {
                    shared
                        .emit(
                            &run,
                            "node-settled",
                            json!({
                                "instance": { "siteId": site_id, "ordinal": 1 },
                                "outcome": "cancelled",
                            }),
                            None,
                        )
                        .await;
                    StepOutcome::Cancelled { tokens: 0 }
                }
                received = rx => {
                    let Ok(body) = received else {
                        return StepOutcome::Cancelled { tokens: 0 };
                    };
                    let output = serde_json::from_str::<Value>(&body)
                        .unwrap_or_else(|_| json!(body));
                    {
                        let mut state = run.mutable.lock().unwrap_or_else(PoisonError::into_inner);
                        state.hole_fills.insert(step.id.clone(), body.clone());
                        state.hole_fills.insert(site_id.clone(), body);
                    }
                    shared
                        .emit(
                            &run,
                            "node-settled",
                            json!({
                                "instance": { "siteId": site_id, "ordinal": 1 },
                                "outcome": "ok",
                                "output": output,
                            }),
                            None,
                        )
                        .await;
                    StepOutcome::Ok { output, tokens: 0 }
                }
            }
        }
        StepKind::Ask => {
            let Some(kernel) = shared.kernel() else {
                shared
                    .emit(
                        &run,
                        "node-settled",
                        json!({
                            "instance": { "siteId": step.id, "ordinal": 1 },
                            "outcome": "failed",
                        }),
                        actor_session_id_str,
                    )
                    .await;
                return StepOutcome::Failed {
                    code: "NoKernel",
                    message: "the kernel is not attached".to_owned(),
                    tokens: 0,
                };
            };
            let Some((child, first)) = actor_session else {
                return StepOutcome::Failed {
                    code: "ActorMissing",
                    message: format!("actor session missing for step `{}`", step.id),
                    tokens: 0,
                };
            };
            shared
                .emit(
                    &run,
                    "node-executing",
                    json!({ "instance": { "siteId": step.id, "ordinal": 1 } }),
                    Some(child.as_str().to_owned()),
                )
                .await;
            let selected_model = step.model.as_deref().or(default_model.as_deref());
            let selection = selected_model.and_then(parse_canonical_model_selection);
            let request = nibi_kernel_api::workflow::WorkflowActorRequest {
                actor: nibi_kernel_api::workflow::WorkflowActorSpec {
                    parent: run.parent.as_str().to_owned(),
                    child: child.as_str().to_owned(),
                    workspace: Some(run.cwd.clone()),
                    prompt: step
                        .persona
                        .clone()
                        .unwrap_or_else(|| format!("You are workflow actor `{actor_site}`.")),
                    label: step.label.clone().unwrap_or_else(|| actor_site.to_owned()),
                    selection,
                    mode: None,
                    allow: step.allow.clone(),
                    deny: step.deny.clone(),
                    max_turns: step.max_turns,
                    submit_schema: step.submit_schema.clone(),
                    run_id: run.run_id.clone(),
                    actor: format!("{actor_site}@1"),
                    actor_name: Some(actor_site.to_owned()),
                    ask: format!("{}@1", step.id),
                    seed: None,
                },
                message: interpolated_prompt,
                first,
            };
            match kernel
                .run_workflow_actor(request, Some(run.cancel.clone()))
                .await
            {
                Ok(turn) => {
                    if run.cancel.is_cancelled() || turn.stopped == "aborted" {
                        shared
                            .emit(
                                &run,
                                "node-settled",
                                json!({
                                    "instance": { "siteId": step.id, "ordinal": 1 },
                                    "outcome": "cancelled",
                                }),
                                Some(child.as_str().to_owned()),
                            )
                            .await;
                        StepOutcome::Cancelled {
                            tokens: turn.tokens,
                        }
                    } else if turn.stopped == "failed" {
                        let message = turn
                            .error
                            .unwrap_or_else(|| "the actor turn failed".to_owned());
                        shared
                            .emit(
                                &run,
                                "node-settled",
                                json!({
                                    "instance": { "siteId": step.id, "ordinal": 1 },
                                    "outcome": "failed",
                                    "error": { "code": "ActorFailed", "message": message },
                                }),
                                Some(child.as_str().to_owned()),
                            )
                            .await;
                        StepOutcome::Failed {
                            code: "ActorFailed",
                            message,
                            tokens: turn.tokens,
                        }
                    } else {
                        let output = turn.submitted.unwrap_or_else(|| json!(turn.text));
                        shared
                            .emit(
                                &run,
                                "node-settled",
                                json!({
                                    "instance": { "siteId": step.id, "ordinal": 1 },
                                    "outcome": "ok",
                                    "output": output,
                                }),
                                Some(child.as_str().to_owned()),
                            )
                            .await;
                        StepOutcome::Ok {
                            output,
                            tokens: turn.tokens,
                        }
                    }
                }
                Err(error) => {
                    let message = error.to_string();
                    shared
                        .emit(
                            &run,
                            "node-settled",
                            json!({
                                "instance": { "siteId": step.id, "ordinal": 1 },
                                "outcome": "failed",
                                "error": { "code": "ActorFailed", "message": message },
                            }),
                            Some(child.as_str().to_owned()),
                        )
                        .await;
                    StepOutcome::Failed {
                        code: "ActorFailed",
                        message,
                        tokens: 0,
                    }
                }
            }
        }
    }
}

// ————————————————————————————————————————————————————————————————
// WorkflowQuestions 与 WorkflowEngine trait 实现
// ————————————————————————————————————————————————————————————————

#[async_trait]
impl WorkflowQuestions for RustWorkflowEngine {
    async fn resolve(
        &self,
        session: &SessionId,
        qid: &str,
        answer: &str,
    ) -> WorkflowQuestionResolved {
        self.resolve_question(session, qid, answer).await
    }
}

#[async_trait]
impl WorkflowEngine for RustWorkflowEngine {
    fn live_run_ids(&self) -> Option<Vec<String>> {
        Some(
            self.shared
                .live
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .cloned()
                .collect(),
        )
    }

    async fn start_saved(
        &self,
        parent: &SessionId,
        request: WorkflowStart,
    ) -> Result<WorkflowRunStarted, WorkflowEngineError> {
        let kernel = self.shared.kernel().ok_or_else(|| {
            WorkflowEngineError::with_message("start_failed", "the kernel is not attached")
        })?;
        let view = kernel.session_snapshot(parent).await.map_err(|error| {
            WorkflowEngineError::with_message("start_failed", error.to_string())
        })?;
        let cwd = view.meta.workspace.root.as_str().to_owned();
        let scope = match request.scope.as_deref() {
            Some(scope) => scope,
            None => {
                if self
                    .read_saved_entry(&cwd, &request.name, "project")
                    .await
                    .is_ok()
                {
                    "project"
                } else {
                    "global"
                }
            }
        };
        let (path, spec, script_text) = self.read_saved_entry(&cwd, &request.name, scope).await?;
        let description = spec.description.clone();
        let compiled = compile_workflow_spec(spec)
            .map_err(|error| WorkflowEngineError::with_message(error.code, error.message))?;
        let resolved_model = self
            .shared
            .resolve_model(compiled.spec.subagent_model.as_deref())
            .await
            .map_err(|msg| WorkflowEngineError::with_message("model_unavailable", msg))?;
        let run_id = format!("dwfrun-{}", self.shared.ids.uuid().replace(['-', ':'], ""));
        let tool_call_id = format!("launch-{}", self.shared.ids.uuid().replace(['-', ':'], ""));
        let args = request.args.unwrap_or(Value::Null);
        let mut started = self
            .launch_compiled(
                run_id,
                parent.clone(),
                cwd,
                tool_call_id,
                script_text.clone(),
                compiled,
                if args.is_null() {
                    json!({})
                } else {
                    args.clone()
                },
                Some(request.name.clone()),
                None,
                resolved_model,
                None,
                HashMap::new(),
                Some(path.to_string_lossy().into_owned()),
            )
            .await?;
        started.launch_turn = Some(WorkflowLaunchTurn {
            name: request.name,
            scope: scope.to_owned(),
            path: Some(path.to_string_lossy().into_owned()),
            description,
            args: (!args.is_null()).then_some(args),
            script: Some(script_text),
        });
        Ok(started)
    }

    async fn resume(
        &self,
        run_id: &str,
        name: Option<&str>,
    ) -> Result<WorkflowRunStarted, WorkflowEngineError> {
        let existing = self
            .shared
            .runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(run_id)
            .cloned();
        if let Some(run) = &existing {
            let snap = run.snapshot();
            match snap.status.as_str() {
                "running" | "pending" => {
                    return Err(WorkflowEngineError::with_message(
                        "already_running",
                        format!("Run `{run_id}` is already running."),
                    ));
                }
                "completed" => {
                    return Err(WorkflowEngineError::with_message(
                        "not_resumable",
                        format!("Run `{run_id}` has already completed."),
                    ));
                }
                "errored" => {
                    return Err(WorkflowEngineError::with_message(
                        "not_resumable",
                        format!("Run `{run_id}` errored; revise it with AmendWorkflow instead."),
                    ));
                }
                "stopped" if snap.stop_reason.as_deref() == Some("superseded") => {
                    return Err(WorkflowEngineError::with_message(
                        "superseded",
                        format!("Run `{run_id}` was superseded and cannot be resumed."),
                    ));
                }
                _ => {}
            }
        }

        let (script_text, prev_name, cwd, parent) =
            self.read_script_for_amend(run_id).await.ok_or_else(|| {
                WorkflowEngineError::with_message(
                    "run_not_found",
                    format!("Unknown workflow run `{run_id}`."),
                )
            })?;
        let records = replay_journal_file(&self.shared.journal_dir, run_id)
            .await
            .map_err(|msg| WorkflowEngineError::with_message("start_failed", msg))?;
        if let Some(settled) = records.iter().rev().find(|r| r.event_type == "run-settled") {
            match settled.event["status"].as_str() {
                Some("completed") => {
                    return Err(WorkflowEngineError::with_message(
                        "not_resumable",
                        format!("Run `{run_id}` has already completed."),
                    ));
                }
                Some("errored") => {
                    return Err(WorkflowEngineError::with_message(
                        "not_resumable",
                        format!("Run `{run_id}` errored; revise it with AmendWorkflow instead."),
                    ));
                }
                Some("stopped")
                    if settled.event["stopReason"].as_str() == Some("superseded")
                        || settled.event["reason"].as_str() == Some("superseded") =>
                {
                    return Err(WorkflowEngineError::with_message(
                        "superseded",
                        format!("Run `{run_id}` was superseded and cannot be resumed."),
                    ));
                }
                _ => {}
            }
        }

        let warm_cache = self.collect_cached_outputs(run_id).await;
        let compiled = parse_and_compile(&script_text)
            .map_err(|error| WorkflowEngineError::with_message(error.code, error.message))?;
        let tool_call_id = format!("resume-{}", self.shared.ids.uuid().replace(['-', ':'], ""));
        self.launch_compiled(
            run_id.to_owned(),
            parent,
            cwd,
            tool_call_id,
            script_text,
            compiled,
            json!({}),
            name.map(str::to_owned).or(prev_name),
            None,
            None,
            Some(run_id.to_owned()),
            warm_cache,
            None,
        )
        .await
    }

    async fn amend(
        &self,
        request: WorkflowAmend,
    ) -> Result<WorkflowRunStarted, WorkflowEngineError> {
        let predecessor = self
            .shared
            .runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&request.run_id)
            .cloned();
        let (prev_script, prev_name, cwd, parent, prev_limit, prev_model, prev_live) =
            if let Some(run) = &predecessor {
                let snap = run.snapshot();
                let is_live = matches!(snap.status.as_str(), "pending" | "running");
                (
                    snap.script_text,
                    snap.name,
                    snap.cwd,
                    run.parent.clone(),
                    snap.concurrency_limit,
                    snap.subagent_model,
                    is_live,
                )
            } else {
                let (script, name, cwd, parent) = self
                    .read_script_for_amend(&request.run_id)
                    .await
                    .ok_or_else(|| {
                        WorkflowEngineError::with_message(
                            "run_not_found",
                            format!("Unknown workflow run `{}`.", request.run_id),
                        )
                    })?;
                (
                    script,
                    name,
                    cwd,
                    parent,
                    DEFAULT_CONCURRENCY_LIMIT,
                    None,
                    false,
                )
            };

        let mut amend_meta = Map::new();
        // 仅修改并发上限且原 run 仍在飞：就地更新并发闸门，不停止重跑。
        if request.subagent_model.is_none()
            && let Some(bound_opt) = request.max_concurrency
            && prev_live
            && let Some(run) = predecessor
        {
            let target = clamp_concurrency(bound_opt.unwrap_or(DEFAULT_CONCURRENCY_LIMIT));
            run.gate.set_limit(target);
            {
                let mut state = run.mutable.lock().unwrap_or_else(PoisonError::into_inner);
                state.updated_at = self.shared.clock.now_ms();
            }
            amend_meta.insert(
                "maxConcurrency".to_owned(),
                json!({ "from": prev_limit, "to": target }),
            );
            amend_meta.insert("ceiling".to_owned(), json!(DEFAULT_CONCURRENCY_LIMIT));
            self.shared
                .emit(
                    &run,
                    "settings-amended",
                    json!({
                        "maxConcurrency": { "from": prev_limit, "to": target },
                        "ceiling": DEFAULT_CONCURRENCY_LIMIT,
                    }),
                    None,
                )
                .await;
            let tool_call_id = format!(
                "settings-{}",
                self.shared.ids.uuid().replace(['-', ':'], "")
            );
            return Ok(WorkflowRunStarted {
                run_id: request.run_id,
                tool_call_id,
                superseded_run_id: None,
                settings_turn: Some(WorkflowSettingsTurn {
                    name: prev_name,
                    amend: Value::Object(amend_meta),
                }),
                launch_turn: None,
            });
        }

        // 需要派生后继 run：解析新模型、停下旧 run（若仍在飞）、复用已完成步骤缓存。
        let next_model = match &request.subagent_model {
            Some(Some(model_ref)) => self
                .shared
                .resolve_model(Some(model_ref))
                .await
                .map_err(|msg| WorkflowEngineError::with_message("model_unavailable", msg))?,
            Some(None) => None,
            None => prev_model.clone(),
        };
        let next_limit = match request.max_concurrency {
            Some(Some(bound)) => clamp_concurrency(bound),
            Some(None) => DEFAULT_CONCURRENCY_LIMIT,
            None => prev_limit,
        };
        let new_run_id = format!("dwfrun-{}", self.shared.ids.uuid().replace(['-', ':'], ""));
        let tool_call_id = format!(
            "settings-{}",
            self.shared.ids.uuid().replace(['-', ':'], "")
        );
        let warm_cache = self.collect_cached_outputs(&request.run_id).await;
        let superseded_run_id = if prev_live && let Some(run) = predecessor {
            run.superseded_flag.store(true, Ordering::Release);
            {
                let mut state = run.mutable.lock().unwrap_or_else(PoisonError::into_inner);
                state.superseded_by = Some(new_run_id.clone());
            }
            run.cancel.cancel();
            Some(request.run_id.clone())
        } else {
            None
        };

        let compiled = parse_and_compile(&prev_script)
            .map_err(|error| WorkflowEngineError::with_message(error.code, error.message))?;
        let mut started = self
            .launch_compiled(
                new_run_id,
                parent,
                cwd,
                tool_call_id,
                prev_script,
                compiled,
                json!({}),
                prev_name.clone(),
                Some(next_limit),
                next_model.clone(),
                Some(request.run_id.clone()),
                warm_cache,
                None,
            )
            .await?;

        amend_meta.insert("predecessorRunId".to_owned(), json!(request.run_id));
        if request.subagent_model.is_some() {
            amend_meta.insert(
                "subagentModel".to_owned(),
                json!({ "from": prev_model, "to": next_model }),
            );
        }
        if request.max_concurrency.is_some() {
            amend_meta.insert(
                "maxConcurrency".to_owned(),
                json!({ "from": prev_limit, "to": next_limit }),
            );
            amend_meta.insert("ceiling".to_owned(), json!(DEFAULT_CONCURRENCY_LIMIT));
        }
        started.superseded_run_id = superseded_run_id;
        started.settings_turn = Some(WorkflowSettingsTurn {
            name: prev_name,
            amend: Value::Object(amend_meta),
        });
        Ok(started)
    }

    async fn cancel(&self, run_id: &str) -> Result<(), WorkflowEngineError> {
        let Some(run) = self
            .shared
            .runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(run_id)
            .cloned()
        else {
            return Err(WorkflowEngineError::with_message(
                "run_not_found",
                format!("Unknown workflow run `{run_id}`."),
            ));
        };
        run.cancel.cancel();
        Ok(())
    }

    async fn fill_target(&self, run_id: &str) -> Result<WorkflowFillTarget, WorkflowEngineError> {
        let Some(run) = self
            .shared
            .runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(run_id)
            .cloned()
        else {
            return Err(WorkflowEngineError::with_message(
                "run_not_found",
                format!("Unknown workflow run `{run_id}`."),
            ));
        };
        let snap = run.snapshot();
        Ok(WorkflowFillTarget {
            name: snap.name,
            draft_path: snap.draft_path,
            status: snap.status,
            stop_reason: snap.stop_reason,
            holes: snap.holes,
        })
    }

    async fn fill_hole(
        &self,
        session: &SessionId,
        run_id: &str,
        hole_id: &str,
        body: &str,
    ) -> Result<WorkflowFillOutcome, WorkflowEngineError> {
        let Some(run) = self
            .shared
            .runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(run_id)
            .cloned()
        else {
            return Ok(WorkflowFillOutcome::Refused {
                reason: "run_not_found".to_owned(),
                message: format!("Unknown workflow run `{run_id}`."),
                diagnostics: Vec::new(),
            });
        };
        // 与 resolve_question 同规：仅允许发起该 run 的父会话补全留白，阻断跨会话注入。
        if &run.parent != session {
            return Ok(WorkflowFillOutcome::Refused {
                reason: "run_not_found".to_owned(),
                message: format!("Workflow run `{run_id}` does not belong to this session."),
                diagnostics: Vec::new(),
            });
        }
        let trimmed = body.trim();
        if trimmed.is_empty() {
            return Ok(WorkflowFillOutcome::Refused {
                reason: "compile_failed".to_owned(),
                message: "Hole fill body cannot be empty.".to_owned(),
                diagnostics: vec![WorkflowFillDiagnostic {
                    line: 1,
                    column: 1,
                    message: "Hole fill body cannot be empty.".to_owned(),
                    code: 9300,
                    in_fill: true,
                }],
            });
        }
        // 若补全内容看起来像 JSON 对象/数组但语法损坏，拒绝且保持留白继续等待（零副作用）。
        let mut phases_added = Vec::new();
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            match serde_json::from_str::<Value>(trimmed) {
                Ok(parsed) => {
                    if let Some(steps) = parsed.get("steps")
                        && steps.is_array()
                    {
                        match WorkflowSpec::from_json(&parsed)
                            .map_err(|e| SpecError::single("compile_failed", 9302, 1, e))
                            .and_then(compile_workflow_spec)
                        {
                            Ok(sub) => phases_added = sub.phase_names,
                            Err(error) => {
                                return Ok(WorkflowFillOutcome::Refused {
                                    reason: "compile_failed".to_owned(),
                                    message: error.message,
                                    diagnostics: error
                                        .diagnostics
                                        .into_iter()
                                        .map(|d| WorkflowFillDiagnostic {
                                            line: d.line,
                                            column: d.column,
                                            message: d.message,
                                            code: d.code,
                                            in_fill: true,
                                        })
                                        .collect(),
                                });
                            }
                        }
                    }
                }
                Err(error) => {
                    return Ok(WorkflowFillOutcome::Refused {
                        reason: "compile_failed".to_owned(),
                        message: format!("Invalid JSON in hole fill body: {error}"),
                        diagnostics: vec![WorkflowFillDiagnostic {
                            line: u64::try_from(error.line()).unwrap_or(1).max(1),
                            column: u64::try_from(error.column()).unwrap_or(1).max(1),
                            message: error.to_string(),
                            code: 9301,
                            in_fill: true,
                        }],
                    });
                }
            }
        }

        let (site_id, sender) = {
            let mut holes = run.holes.lock().unwrap_or_else(PoisonError::into_inner);
            let target_key = holes
                .iter()
                .find(|(key, entry)| key.as_str() == hole_id || entry.step_id == hole_id)
                .map(|(key, _)| key.clone());
            let Some(key) = target_key else {
                return Ok(WorkflowFillOutcome::Refused {
                    reason: "hole_not_waiting".to_owned(),
                    message: format!("Hole `{hole_id}` is not waiting in run `{run_id}`."),
                    diagnostics: Vec::new(),
                });
            };
            let Some(entry) = holes.get_mut(&key) else {
                return Ok(WorkflowFillOutcome::Refused {
                    reason: "hole_not_waiting".to_owned(),
                    message: format!("Hole `{hole_id}` is not waiting in run `{run_id}`."),
                    diagnostics: Vec::new(),
                });
            };
            if entry.filled || entry.sender.is_none() {
                return Ok(WorkflowFillOutcome::Refused {
                    reason: "hole_not_waiting".to_owned(),
                    message: format!("Hole `{hole_id}` is already filled in run `{run_id}`."),
                    diagnostics: Vec::new(),
                });
            }
            entry.filled = true;
            (entry.site_id.clone(), entry.sender.take())
        };
        let Some(sender) = sender else {
            return Ok(WorkflowFillOutcome::Refused {
                reason: "hole_not_waiting".to_owned(),
                message: format!("Hole `{hole_id}` has no active waiter."),
                diagnostics: Vec::new(),
            });
        };
        let _ = sender.send(trimmed.to_owned());

        let filled_at = self.shared.clock.now_ms();
        let script_text = {
            let state = run.mutable.lock().unwrap_or_else(PoisonError::into_inner);
            state.script_text.clone()
        };
        let mut fill_event = json!({
            "siteId": site_id,
            "filledAt": filled_at,
            "filledBy": session.as_str(),
        });
        if !phases_added.is_empty() {
            fill_event["phaseNames"] = json!(phases_added);
        }
        self.shared
            .emit(&run, "hole-filled", fill_event, None)
            .await;

        Ok(WorkflowFillOutcome::Filled {
            phases_added,
            script_path: run.draft_path.clone(),
            script_text,
        })
    }

    async fn author_prepare(
        &self,
        request: WorkflowAuthorRequest,
    ) -> Result<Value, WorkflowEngineError> {
        match request.tool.as_str() {
            "CreateWorkflow" => {
                let (_, compiled, mut resolved) = match self
                    .prepare_script_source(&request.input, &request.cwd, request.has_loaded_skill)
                    .await
                {
                    Ok(ok) => ok,
                    Err(err_reply) => return Ok(err_reply),
                };
                if let Some(model_ref) = resolved.get("subagent_model").and_then(Value::as_str) {
                    let canonical =
                        self.shared
                            .resolve_model(Some(model_ref))
                            .await
                            .map_err(|msg| {
                                WorkflowEngineError::with_message("model_unavailable", msg)
                            })?;
                    if let Some(canonical) = canonical
                        && let Some(obj) = resolved.as_object_mut()
                    {
                        obj.insert("subagent_model".to_owned(), json!(canonical));
                    }
                }
                let adjustable = self.adjustable_settings_block().await;
                if let Some(obj) = resolved.as_object_mut() {
                    obj.insert("adjustable_settings".to_owned(), adjustable.clone());
                }
                Ok(json!({
                    "ok": true,
                    "gate": "ask",
                    "input": resolved,
                    "display": compiled.display(),
                    "adjustable_settings": adjustable,
                }))
            }
            "AmendWorkflow" => {
                let run_id = request
                    .input
                    .get("run_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if run_id.trim().is_empty() {
                    return Ok(json!({
                        "ok": false,
                        "errorCode": 400,
                        "message": "`run_id` is required.",
                    }));
                }
                let has_new_script =
                    request.input.get("script").is_some() || request.input.get("path").is_some();
                if has_new_script && !request.has_loaded_skill {
                    return Ok(json!({
                        "ok": false,
                        "errorCode": 403,
                        "message": format!(
                            "Load the `{DYNAMIC_WORKFLOW_SKILL}` skill before revising a workflow script."
                        ),
                    }));
                }
                let (prev_script, _prev_name, _cwd, owner) =
                    self.read_script_for_amend(run_id).await.ok_or_else(|| {
                        WorkflowEngineError::with_message(
                            "run_not_found",
                            format!("Unknown workflow run `{run_id}`."),
                        )
                    })?;
                let script_text = if let Some(s) =
                    request.input.get("script").and_then(Value::as_str)
                {
                    s.to_owned()
                } else if let Some(p) = request.input.get("path").and_then(Value::as_str) {
                    let abs = resolve_safe_path(&request.cwd, p, true)
                        .await
                        .map_err(|msg| WorkflowEngineError::with_message("invalid_path", msg))?;
                    read_workflow_file_bounded(&abs)
                        .await
                        .map_err(|e| WorkflowEngineError::with_message("read_failed", e))?
                        .ok_or_else(|| {
                            WorkflowEngineError::with_message(
                                "not_found",
                                format!("Script file `{p}` not found."),
                            )
                        })?
                } else {
                    prev_script
                };
                let compiled = match parse_and_compile(&script_text) {
                    Ok(c) => c,
                    Err(error) => {
                        return Ok(json!({
                            "ok": false,
                            "errorCode": 400,
                            "message": error.message,
                            "display": {
                                "kind": "create_workflow",
                                "ok": false,
                                "errorCount": error.diagnostics.len(),
                                "diagnostics": diagnostics_to_json(&error.diagnostics),
                            },
                        }));
                    }
                };
                let mut resolved = request.input.clone();
                let owned = owner.as_str() == request.session;
                let stop_reason = self.run_snapshot(run_id).and_then(|snap| snap.stop_reason);
                let adjustable = self.adjustable_settings_block().await;
                if let Some(obj) = resolved.as_object_mut() {
                    let mut pred = json!({ "owned_by_this_session": owned });
                    if let Some(reason) = stop_reason {
                        pred["stop_reason"] = json!(reason);
                    }
                    obj.insert("predecessor".to_owned(), pred);
                    obj.insert("adjustable_settings".to_owned(), adjustable.clone());
                    if has_new_script {
                        obj.insert("_resolved_script".to_owned(), json!(script_text));
                    }
                }
                Ok(json!({
                    "ok": true,
                    "gate": "ask",
                    "input": resolved,
                    "display": compiled.display(),
                    "adjustable_settings": adjustable,
                }))
            }
            "SaveWorkflow" => {
                if !request.has_loaded_skill {
                    return Ok(json!({
                        "ok": false,
                        "errorCode": 403,
                        "message": format!(
                            "Load the `{DYNAMIC_WORKFLOW_SKILL}` skill before saving a workflow."
                        ),
                    }));
                }
                let name = request
                    .input
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if let Err(msg) = validate_workflow_name(name) {
                    return Ok(json!({ "ok": false, "errorCode": 400, "message": msg }));
                }
                let scope = request
                    .input
                    .get("scope")
                    .and_then(Value::as_str)
                    .unwrap_or("project");
                let dir = self.scope_dir(&request.cwd, scope)?;
                let target = dir.join(format!("{name}.dwf.json"));
                ensure_inside_dir(&dir, &target).await?;
                let overwrite = nibi_kernel_fs::is_file(&target).await;
                let mut resolved = request.input.clone();
                if let Some(obj) = resolved.as_object_mut() {
                    obj.insert("path".to_owned(), json!(target.to_string_lossy()));
                    obj.insert("overwrite".to_owned(), json!(overwrite));
                }
                Ok(json!({
                    "ok": true,
                    "gate": "ask",
                    "input": resolved,
                }))
            }
            "ListSavedWorkflows" => Ok(json!({
                "ok": true,
                "gate": "proceed",
                "input": request.input,
            })),
            "EvalWorkflowSnippet" => {
                if !request.has_loaded_skill {
                    return Ok(json!({
                        "ok": false,
                        "errorCode": 403,
                        "message": format!(
                            "Load the `{DYNAMIC_WORKFLOW_SKILL}` skill before evaluating a workflow snippet."
                        ),
                    }));
                }
                let code = if let Some(code) = request.input.get("code").and_then(Value::as_str) {
                    code.to_owned()
                } else if let Some(path) = request.input.get("path").and_then(Value::as_str) {
                    let abs = resolve_safe_path(&request.cwd, path, true)
                        .await
                        .map_err(|msg| WorkflowEngineError::with_message("invalid_path", msg))?;
                    read_workflow_file_bounded(&abs)
                        .await
                        .map_err(|e| WorkflowEngineError::with_message("read_failed", e))?
                        .ok_or_else(|| {
                            WorkflowEngineError::with_message(
                                "not_found",
                                format!("File `{path}` not found."),
                            )
                        })?
                } else {
                    return Ok(json!({
                        "ok": false,
                        "errorCode": 400,
                        "message": "Provide `code` or `path`.",
                    }));
                };
                match parse_and_compile(&code) {
                    Ok(compiled) => Ok(json!({
                        "ok": true,
                        "gate": "proceed",
                        "input": request.input,
                        "display": compiled.display(),
                    })),
                    Err(error) => Ok(json!({
                        "ok": false,
                        "errorCode": 400,
                        "message": error.message,
                        "display": {
                            "kind": "create_workflow",
                            "ok": false,
                            "errorCount": error.diagnostics.len(),
                            "diagnostics": diagnostics_to_json(&error.diagnostics),
                        },
                    })),
                }
            }
            "ResumeWorkflowRun" => Ok(json!({
                "ok": true,
                "gate": "proceed",
                "input": request.input,
            })),
            other => Err(WorkflowEngineError::with_message(
                "authoring_unavailable",
                format!("Unsupported workflow authoring tool `{other}`."),
            )),
        }
    }

    async fn author_execute(
        &self,
        request: WorkflowAuthorRequest,
    ) -> Result<Value, WorkflowEngineError> {
        match request.tool.as_str() {
            "CreateWorkflow" => {
                let script_text = if let Some(s) = request
                    .input
                    .get("_resolved_script")
                    .and_then(Value::as_str)
                {
                    s.to_owned()
                } else if let Some(s) = request.input.get("script").and_then(Value::as_str) {
                    s.to_owned()
                } else if let Some(p) = request.input.get("path").and_then(Value::as_str) {
                    let abs = resolve_safe_path(&request.cwd, p, true)
                        .await
                        .map_err(|msg| WorkflowEngineError::with_message("invalid_path", msg))?;
                    read_workflow_file_bounded(&abs)
                        .await
                        .map_err(|e| WorkflowEngineError::with_message("read_failed", e))?
                        .ok_or_else(|| {
                            WorkflowEngineError::with_message(
                                "not_found",
                                format!("File `{p}` not found."),
                            )
                        })?
                } else if let Some(saved) = request.input.get("saved").and_then(Value::as_object) {
                    let name = saved
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let scope = saved
                        .get("scope")
                        .and_then(Value::as_str)
                        .unwrap_or("project");
                    self.read_saved_entry(&request.cwd, name, scope).await?.2
                } else {
                    return Ok(json!({ "ok": false, "message": "Missing workflow source." }));
                };
                let compiled = match parse_and_compile(&script_text) {
                    Ok(c) => c,
                    Err(error) => {
                        return Ok(json!({
                            "ok": true,
                            "isError": true,
                            "content": error.message,
                            "display": {
                                "kind": "create_workflow",
                                "ok": false,
                                "errorCount": error.diagnostics.len(),
                                "diagnostics": diagnostics_to_json(&error.diagnostics),
                            },
                        }));
                    }
                };
                let display = compiled.display();
                let run_id = format!("dwfrun-{}", self.shared.ids.uuid().replace(['-', ':'], ""));
                let args = request
                    .input
                    .get("args")
                    .or_else(|| request.input.get("saved").and_then(|s| s.get("args")))
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let name = request
                    .input
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let concurrency = request.input.get("max_concurrency").and_then(Value::as_u64);
                let model = match request.input.get("subagent_model").and_then(Value::as_str) {
                    Some(m) => self.shared.resolve_model(Some(m)).await.map_err(|msg| {
                        WorkflowEngineError::with_message("model_unavailable", msg)
                    })?,
                    None => self
                        .shared
                        .resolve_model(compiled.spec.subagent_model.as_deref())
                        .await
                        .map_err(|msg| {
                            WorkflowEngineError::with_message("model_unavailable", msg)
                        })?,
                };
                let started = self
                    .launch_compiled(
                        run_id.clone(),
                        SessionId::new(request.session),
                        request.cwd,
                        request.tool_call,
                        script_text,
                        compiled,
                        args,
                        name,
                        concurrency,
                        model,
                        None,
                        HashMap::new(),
                        None,
                    )
                    .await?;
                Ok(json!({
                    "ok": true,
                    "isError": false,
                    "content": format!(
                        "Workflow run `{}` started in the background (pure-Rust engine). You will be notified when it settles.",
                        started.run_id
                    ),
                    "display": display,
                }))
            }
            "AmendWorkflow" => {
                let run_id = request
                    .input
                    .get("run_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let new_script = request
                    .input
                    .get("_resolved_script")
                    .or_else(|| request.input.get("script"))
                    .and_then(Value::as_str);
                if let Some(script_text) = new_script {
                    let compiled = match parse_and_compile(script_text) {
                        Ok(c) => c,
                        Err(error) => {
                            return Ok(json!({
                                "ok": true,
                                "isError": true,
                                "content": error.message,
                                "display": {
                                    "kind": "create_workflow",
                                    "ok": false,
                                    "errorCount": error.diagnostics.len(),
                                    "diagnostics": diagnostics_to_json(&error.diagnostics),
                                },
                            }));
                        }
                    };
                    let display = compiled.display();
                    let warm_cache = self.collect_cached_outputs(run_id).await;
                    let (_old_script, old_name, cwd, parent) =
                        self.read_script_for_amend(run_id).await.ok_or_else(|| {
                            WorkflowEngineError::with_message(
                                "run_not_found",
                                format!("Unknown workflow run `{run_id}`."),
                            )
                        })?;
                    let new_run_id =
                        format!("dwfrun-{}", self.shared.ids.uuid().replace(['-', ':'], ""));
                    if let Some(old) = self
                        .shared
                        .runs
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .get(run_id)
                        .cloned()
                    {
                        old.superseded_flag.store(true, Ordering::Release);
                        {
                            let mut st = old.mutable.lock().unwrap_or_else(PoisonError::into_inner);
                            st.superseded_by = Some(new_run_id.clone());
                        }
                        old.cancel.cancel();
                    }
                    let model = match request.input.get("subagent_model") {
                        Some(Value::Null) => None,
                        Some(Value::String(s)) => {
                            self.shared.resolve_model(Some(s)).await.map_err(|msg| {
                                WorkflowEngineError::with_message("model_unavailable", msg)
                            })?
                        }
                        _ => None,
                    };
                    let concurrency = request.input.get("max_concurrency").and_then(Value::as_u64);
                    let started = self
                        .launch_compiled(
                            new_run_id,
                            parent,
                            cwd,
                            request.tool_call,
                            script_text.to_owned(),
                            compiled,
                            json!({}),
                            request
                                .input
                                .get("name")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                                .or(old_name),
                            concurrency,
                            model,
                            Some(run_id.to_owned()),
                            warm_cache,
                            None,
                        )
                        .await?;
                    return Ok(json!({
                        "ok": true,
                        "isError": false,
                        "content": format!(
                            "Amended workflow run `{run_id}` with revised run `{}` (reusing completed steps).",
                            started.run_id
                        ),
                        "display": display,
                    }));
                }

                let amend = WorkflowAmend {
                    run_id: run_id.to_owned(),
                    subagent_model: match request.input.get("subagent_model") {
                        Some(Value::Null) => Some(None),
                        Some(Value::String(s)) => Some(Some(s.clone())),
                        _ => None,
                    },
                    max_concurrency: match request.input.get("max_concurrency") {
                        Some(Value::Null) => Some(None),
                        Some(v) => v.as_u64().map(Some),
                        None => None,
                    },
                };
                let started = self.amend(amend).await?;
                let msg = if started.run_id == run_id {
                    format!("Updated settings in place for workflow run `{run_id}`.")
                } else {
                    format!(
                        "Amended workflow run `{run_id}` with successor `{}`.",
                        started.run_id
                    )
                };
                Ok(json!({
                    "ok": true,
                    "isError": false,
                    "content": msg,
                }))
            }
            "SaveWorkflow" => {
                let name = request
                    .input
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let scope = request
                    .input
                    .get("scope")
                    .and_then(Value::as_str)
                    .unwrap_or("project");
                validate_workflow_name(name)
                    .map_err(|msg| WorkflowEngineError::with_message("invalid_name", msg))?;
                let script_text = if let Some(s) =
                    request.input.get("script").and_then(Value::as_str)
                {
                    s.to_owned()
                } else if let Some(p) = request.input.get("script_path").and_then(Value::as_str) {
                    let abs = resolve_safe_path(&request.cwd, p, true)
                        .await
                        .map_err(|msg| WorkflowEngineError::with_message("invalid_path", msg))?;
                    read_workflow_file_bounded(&abs)
                        .await
                        .map_err(|e| WorkflowEngineError::with_message("read_failed", e))?
                        .ok_or_else(|| {
                            WorkflowEngineError::with_message(
                                "not_found",
                                format!("File `{p}` not found."),
                            )
                        })?
                } else {
                    return Ok(
                        json!({ "ok": false, "message": "Provide `script` or `script_path`." }),
                    );
                };
                let mut spec = parse_workflow_spec(&script_text).map_err(|error| {
                    WorkflowEngineError::with_message(error.code, error.message)
                })?;
                spec.name = Some(name.to_owned());
                if let Some(desc) = request.input.get("description").and_then(Value::as_str) {
                    spec.description = Some(desc.to_owned());
                }
                if let Some(when) = request.input.get("whenToUse").and_then(Value::as_str) {
                    spec.when_to_use = Some(when.to_owned());
                }
                if let Some(args) = request.input.get("args") {
                    spec.args = Some(args.clone());
                }
                let _ = compile_workflow_spec(spec.clone()).map_err(|error| {
                    WorkflowEngineError::with_message(error.code, error.message)
                })?;
                let dir = self.scope_dir(&request.cwd, scope)?;
                let target = dir.join(format!("{name}.dwf.json"));
                ensure_inside_dir(&dir, &target).await?;
                let bytes = spec
                    .to_pretty_bytes()
                    .map_err(|e| WorkflowEngineError::with_message("save_failed", e))?;
                nibi_kernel_fs::atomic_write(
                    &target,
                    &bytes,
                    WriteOptions {
                        mode: FileMode::Default,
                        temp_name: TempName::Visible,
                        parent: ParentDir::Create,
                        rename_retry: NODE_RENAME_RETRY,
                    },
                )
                .await
                .map_err(|e| WorkflowEngineError::with_message("save_failed", e.to_string()))?;
                Ok(json!({
                    "ok": true,
                    "isError": false,
                    "content": format!("Saved workflow `{name}` to {}.", target.to_string_lossy()),
                }))
            }
            "ListSavedWorkflows" => {
                let project_dir = self.scope_dir(&request.cwd, "project")?;
                let (mut entries, mut invalid) =
                    self.list_saved_in_dir(&project_dir, "project").await;
                let global_dir = self.scope_dir(&request.cwd, "global")?;
                let (global_entries, global_invalid) =
                    self.list_saved_in_dir(&global_dir, "global").await;
                entries.extend(global_entries);
                invalid.extend(global_invalid);
                let text = serde_json::to_string_pretty(&json!({
                    "workflows": entries,
                    "invalid": invalid,
                }))
                .unwrap_or_else(|_| "{}".to_owned());
                Ok(json!({
                    "ok": true,
                    "isError": false,
                    "content": text,
                }))
            }
            "EvalWorkflowSnippet" => {
                let code = if let Some(code) = request.input.get("code").and_then(Value::as_str) {
                    code.to_owned()
                } else if let Some(path) = request.input.get("path").and_then(Value::as_str) {
                    let abs = resolve_safe_path(&request.cwd, path, true)
                        .await
                        .map_err(|msg| WorkflowEngineError::with_message("invalid_path", msg))?;
                    read_workflow_file_bounded(&abs)
                        .await
                        .map_err(|e| WorkflowEngineError::with_message("read_failed", e))?
                        .ok_or_else(|| {
                            WorkflowEngineError::with_message(
                                "not_found",
                                format!("File `{path}` not found."),
                            )
                        })?
                } else {
                    return Ok(json!({ "ok": false, "message": "Provide `code` or `path`." }));
                };
                match parse_and_compile(&code) {
                    Ok(compiled) => Ok(json!({
                        "ok": true,
                        "isError": false,
                        "content": serde_json::to_string_pretty(&json!({
                            "ok": true,
                            "steps": compiled.spec.steps.len(),
                            "phases": compiled.phase_names,
                            "edges": compiled.causal_edges.len(),
                            "order": compiled.topo_order.iter().map(|&i| compiled.spec.steps[i].id.clone()).collect::<Vec<_>>(),
                        })).unwrap_or_default(),
                        "display": compiled.display(),
                    })),
                    Err(error) => Ok(json!({
                        "ok": true,
                        "isError": true,
                        "content": error.message,
                        "display": {
                            "kind": "create_workflow",
                            "ok": false,
                            "errorCount": error.diagnostics.len(),
                            "diagnostics": diagnostics_to_json(&error.diagnostics),
                        },
                    })),
                }
            }
            "ResumeWorkflowRun" => {
                let run_id = request
                    .input
                    .get("run_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let started = self.resume(run_id, None).await?;
                Ok(json!({
                    "ok": true,
                    "isError": false,
                    "content": format!("Resumed workflow run `{}` in the background.", started.run_id),
                }))
            }
            other => Err(WorkflowEngineError::with_message(
                "authoring_unavailable",
                format!("Unsupported workflow authoring tool `{other}`."),
            )),
        }
    }

    async fn hub_list_saved_workflows(
        &self,
        workspace_path: &str,
        scope: &str,
    ) -> Result<Value, WorkflowEngineError> {
        let dir = self.scope_dir(workspace_path, scope)?;
        let (entries, invalid) = self.list_saved_in_dir(&dir, scope).await;
        Ok(json!({ "ok": true, "entries": entries, "invalid": invalid }))
    }

    async fn hub_get_saved_workflow(
        &self,
        workspace_path: &str,
        name: &str,
        scope: &str,
    ) -> Result<Value, WorkflowEngineError> {
        match self.read_saved_entry(workspace_path, name, scope).await {
            Ok((path, spec, script)) => Ok(json!({
                "ok": true,
                "name": name,
                "scope": scope,
                "path": path.to_string_lossy(),
                "description": spec.description,
                "whenToUse": spec.when_to_use,
                "args": spec.args,
                "script": script,
            })),
            Err(error) => Ok(json!({
                "ok": false,
                "reason": error.reason,
                "message": error.message.unwrap_or_default(),
            })),
        }
    }

    async fn hub_save_workflow_from_run(
        &self,
        workspace_path: &str,
        run_id: &str,
        name: &str,
        meta: Value,
        scope: &str,
        overwrite: bool,
    ) -> Result<Value, WorkflowEngineError> {
        validate_workflow_name(name)
            .map_err(|msg| WorkflowEngineError::with_message("invalid_name", msg))?;
        let Some((script_text, _, _, _)) = self.read_script_for_amend(run_id).await else {
            return Ok(json!({
                "ok": false,
                "reason": "run_not_found",
                "message": format!("Unknown workflow run `{run_id}`."),
            }));
        };
        let mut spec = parse_workflow_spec(&script_text)
            .map_err(|error| WorkflowEngineError::with_message(error.code, error.message))?;
        spec.name = Some(name.to_owned());
        if let Some(desc) = meta.get("description").and_then(Value::as_str) {
            spec.description = Some(desc.to_owned());
        }
        if let Some(when) = meta.get("whenToUse").and_then(Value::as_str) {
            spec.when_to_use = Some(when.to_owned());
        }
        if let Some(args) = meta.get("args") {
            spec.args = Some(args.clone());
        }
        let dir = self.scope_dir(workspace_path, scope)?;
        let target = dir.join(format!("{name}.dwf.json"));
        ensure_inside_dir(&dir, &target).await?;
        if !overwrite && nibi_kernel_fs::is_file(&target).await {
            return Ok(json!({
                "ok": false,
                "reason": "already_exists",
                "message": format!("Saved workflow `{name}` already exists in `{scope}`."),
            }));
        }
        let bytes = spec
            .to_pretty_bytes()
            .map_err(|e| WorkflowEngineError::with_message("save_failed", e))?;
        nibi_kernel_fs::atomic_write(
            &target,
            &bytes,
            WriteOptions {
                mode: FileMode::Default,
                temp_name: TempName::Visible,
                parent: ParentDir::Create,
                rename_retry: NODE_RENAME_RETRY,
            },
        )
        .await
        .map_err(|e| WorkflowEngineError::with_message("save_failed", e.to_string()))?;
        Ok(json!({
            "ok": true,
            "name": name,
            "scope": scope,
            "path": target.to_string_lossy(),
        }))
    }

    async fn hub_update_saved_workflow_meta(
        &self,
        workspace_path: &str,
        name: &str,
        meta: Value,
        scope: &str,
    ) -> Result<Value, WorkflowEngineError> {
        let (path, mut spec, _) = self.read_saved_entry(workspace_path, name, scope).await?;
        if let Some(desc) = meta.get("description") {
            spec.description = desc.as_str().map(str::to_owned);
        }
        if let Some(when) = meta.get("whenToUse") {
            spec.when_to_use = when.as_str().map(str::to_owned);
        }
        if let Some(args) = meta.get("args") {
            spec.args = if args.is_null() {
                None
            } else {
                Some(args.clone())
            };
        }
        let bytes = spec
            .to_pretty_bytes()
            .map_err(|e| WorkflowEngineError::with_message("save_failed", e))?;
        nibi_kernel_fs::atomic_write(
            &path,
            &bytes,
            WriteOptions {
                mode: FileMode::Default,
                temp_name: TempName::Visible,
                parent: ParentDir::Create,
                rename_retry: NODE_RENAME_RETRY,
            },
        )
        .await
        .map_err(|e| WorkflowEngineError::with_message("save_failed", e.to_string()))?;
        Ok(json!({
            "ok": true,
            "name": name,
            "scope": scope,
            "path": path.to_string_lossy(),
        }))
    }

    async fn hub_delete_saved_workflow(
        &self,
        workspace_path: &str,
        name: &str,
        scope: &str,
    ) -> Result<Value, WorkflowEngineError> {
        validate_workflow_name(name)
            .map_err(|msg| WorkflowEngineError::with_message("invalid_name", msg))?;
        let dir = self.scope_dir(workspace_path, scope)?;
        let mut removed = false;
        for ext in ["dwf.json", "json", "dwf.dsl", "dwf.ts"] {
            let path = dir.join(format!("{name}.{ext}"));
            ensure_inside_dir(&dir, &path).await?;
            if nibi_kernel_fs::is_file(&path).await {
                nibi_kernel_fs::remove_optional(&path).await.map_err(|e| {
                    WorkflowEngineError::with_message("delete_failed", e.to_string())
                })?;
                removed = true;
            }
        }
        Ok(json!({ "ok": removed }))
    }

    async fn hub_move_saved_workflow(
        &self,
        workspace_path: &str,
        name: &str,
    ) -> Result<Value, WorkflowEngineError> {
        let (src, spec, _) = self
            .read_saved_entry(workspace_path, name, "global")
            .await?;
        let dst_dir = self.scope_dir(workspace_path, "project")?;
        let dst = dst_dir.join(format!("{name}.dwf.json"));
        ensure_inside_dir(&dst_dir, &dst).await?;
        let bytes = spec
            .to_pretty_bytes()
            .map_err(|e| WorkflowEngineError::with_message("move_failed", e))?;
        nibi_kernel_fs::atomic_write(
            &dst,
            &bytes,
            WriteOptions {
                mode: FileMode::Default,
                temp_name: TempName::Visible,
                parent: ParentDir::Create,
                rename_retry: NODE_RENAME_RETRY,
            },
        )
        .await
        .map_err(|e| WorkflowEngineError::with_message("move_failed", e.to_string()))?;
        nibi_kernel_fs::remove_optional(&src)
            .await
            .map_err(|e| WorkflowEngineError::with_message("move_failed", e.to_string()))?;
        Ok(json!({
            "ok": true,
            "name": name,
            "scope": "project",
            "path": dst.to_string_lossy(),
        }))
    }

    async fn hub_find_saved_workflow_for_run(
        &self,
        workspace_path: &str,
        run_id: &str,
        candidates: Value,
    ) -> Result<Value, WorkflowEngineError> {
        let project_dir = self.scope_dir(workspace_path, "project")?;
        let global_dir = self.scope_dir(workspace_path, "global")?;
        let (mut entries, _) = self.list_saved_in_dir(&project_dir, "project").await;
        let (global_entries, _) = self.list_saved_in_dir(&global_dir, "global").await;
        entries.extend(global_entries);

        // 规则 1：显式候选名匹配。
        if let Some(list) = candidates.as_array() {
            for cand in list.iter().filter_map(Value::as_str) {
                if let Some(entry) = entries.iter().find(|e| e["name"].as_str() == Some(cand)) {
                    return Ok(json!({ "entry": entry, "match": "candidate" }));
                }
            }
        }
        // 规则 2 & 3：脚本字节相同 → run 名等于定义名。
        if let Some((script_text, run_name, _, _)) = self.read_script_for_amend(run_id).await {
            for entry in &entries {
                if let (Some(name), Some(scope)) = (entry["name"].as_str(), entry["scope"].as_str())
                    && let Ok((_, _, saved_text)) =
                        self.read_saved_entry(workspace_path, name, scope).await
                    && saved_text == script_text
                {
                    return Ok(json!({ "entry": entry, "match": "script" }));
                }
            }
            if let Some(run_name) = run_name
                && let Some(entry) = entries
                    .iter()
                    .find(|e| e["name"].as_str() == Some(run_name.as_str()))
            {
                return Ok(json!({ "entry": entry, "match": "name" }));
            }
        }
        Ok(json!({}))
    }
}

// ————————————————————————————————————————————————————————————————
// 纯函数工具（路径校验、模板插值、模型解析、截断）
// ————————————————————————————————————————————————————————————————

fn clamp_concurrency(value: u64) -> u64 {
    value.clamp(1, MAX_CONCURRENCY_LIMIT)
}

fn is_safe_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID_CHARS
        && value != "."
        && value != ".."
        && !value.contains('/')
        && !value.contains('\\')
        && !value.contains('\0')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

const MAX_WORKFLOW_FILE_BYTES: u64 = 4 * 1024 * 1024;

fn is_windows_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub(crate) fn validate_workflow_name(name: &str) -> Result<(), String> {
    if !is_safe_identifier(name) || name.ends_with('.') || is_windows_reserved_device_name(name) {
        return Err(format!(
            "Invalid workflow name `{name}`: use 1-64 ASCII letters, digits, `.`, `_`, or `-` without path separators, trailing dots, or reserved device names."
        ));
    }
    Ok(())
}

fn strip_workflow_extension(file_name: &str) -> Option<&str> {
    file_name
        .strip_suffix(".dwf.json")
        .or_else(|| file_name.strip_suffix(".dwf.dsl"))
        .or_else(|| file_name.strip_suffix(".dwf.ts"))
        .or_else(|| file_name.strip_suffix(".json"))
}

/// 词法检查 `candidate` 相对 `base` 的路径深度（不触碰文件系统，阻止 `dir/missing/../../evil`）。
fn lexical_is_inside(base: &Path, candidate: &Path) -> bool {
    let Ok(rel) = candidate.strip_prefix(base) else {
        return false;
    };
    let mut depth: isize = 0;
    for component in rel.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            std::path::Component::Normal(name) => {
                let s = name.to_string_lossy();
                if s.contains('/') || s.contains('\\') || s.contains('\0') {
                    return false;
                }
                depth += 1;
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => return false,
        }
    }
    depth >= 1
}

/// 校验路径位于 `canon_root` 内：拒绝悬空符号链接与任何指向根目录外的已存在祖先目录。
async fn check_ancestors_confined(canon_root: &Path, candidate: &Path) -> Result<(), String> {
    if nibi_kernel_fs::is_symlink(candidate).await.unwrap_or(false)
        && nibi_kernel_fs::canonicalize(candidate).await.is_none()
    {
        return Err("workflow path is a dangling symlink".to_owned());
    }
    if let Some(canon_target) = nibi_kernel_fs::canonicalize(candidate).await {
        if !canon_target.starts_with(canon_root) {
            return Err("workflow path escapes target directory via symlink".to_owned());
        }
        return Ok(());
    }
    let mut cursor = candidate.parent();
    while let Some(ancestor) = cursor {
        if nibi_kernel_fs::is_symlink(ancestor).await.unwrap_or(false)
            && nibi_kernel_fs::canonicalize(ancestor).await.is_none()
        {
            return Err("workflow ancestor path is a dangling symlink".to_owned());
        }
        if let Some(canon_ancestor) = nibi_kernel_fs::canonicalize(ancestor).await {
            if !canon_ancestor.starts_with(canon_root) {
                return Err(
                    "workflow path escapes target directory via ancestor symlink".to_owned(),
                );
            }
            return Ok(());
        }
        cursor = ancestor.parent();
    }
    Ok(())
}

async fn ensure_inside_dir(dir: &Path, candidate: &Path) -> Result<(), WorkflowEngineError> {
    if !lexical_is_inside(dir, candidate) {
        return Err(WorkflowEngineError::with_message(
            "invalid_path",
            "workflow path escapes target directory",
        ));
    }
    let Some(canon_dir) = nibi_kernel_fs::canonicalize(dir).await else {
        return Ok(());
    };
    check_ancestors_confined(&canon_dir, candidate)
        .await
        .map_err(|msg| WorkflowEngineError::with_message("invalid_path", msg))
}

async fn resolve_safe_path(
    cwd: &str,
    raw_path: &str,
    confine_to_workspace: bool,
) -> Result<PathBuf, String> {
    if raw_path.contains('\0') || raw_path.trim().is_empty() {
        return Err("Workflow file path must be non-empty and contain no NUL bytes.".to_owned());
    }
    let base = PathBuf::from(cwd);
    let is_abs = Path::new(raw_path).is_absolute()
        || (raw_path.len() >= 3
            && raw_path.as_bytes()[0].is_ascii_alphabetic()
            && raw_path.as_bytes()[1] == b':'
            && matches!(raw_path.as_bytes()[2], b'/' | b'\\'));
    let joined = if is_abs {
        if !confine_to_workspace {
            return Ok(PathBuf::from(raw_path));
        }
        PathBuf::from(raw_path)
    } else {
        let normalized = raw_path.replace('\\', "/");
        if confine_to_workspace {
            let mut depth: isize = 0;
            for segment in normalized.split('/') {
                match segment {
                    "" | "." => {}
                    ".." => {
                        depth -= 1;
                        if depth < 0 {
                            return Err(format!(
                                "Relative workflow path `{raw_path}` escapes workspace root."
                            ));
                        }
                    }
                    _ => depth += 1,
                }
            }
        }
        base.join(&normalized)
    };
    if confine_to_workspace {
        if is_abs && !lexical_is_inside(&base, &joined) {
            // 也允许绝对路径指向 base 的 canonical 形式（例如 macOS /var -> /private/var）。
            let Some(canon_base) = nibi_kernel_fs::canonicalize(&base).await else {
                return Err(format!(
                    "Workflow path `{raw_path}` escapes workspace root."
                ));
            };
            if !lexical_is_inside(&canon_base, &joined) {
                return Err(format!(
                    "Workflow path `{raw_path}` escapes workspace root."
                ));
            }
        }
        if let Some(canon_base) = nibi_kernel_fs::canonicalize(&base).await {
            check_ancestors_confined(&canon_base, &joined).await?;
        }
    }
    Ok(joined)
}

/// 读取工作流文件并施加常规文件与 4 MiB 上界限制，防止大文件或 FIFO/设备引发 OOM。
async fn read_workflow_file_bounded(path: &Path) -> Result<Option<String>, String> {
    use tokio::io::AsyncReadExt;

    let file = match nibi_kernel_fs::open_read(path).await {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let metadata = file.metadata().await.map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err(format!("`{}` is not a regular file.", path.display()));
    }
    if metadata.len() > MAX_WORKFLOW_FILE_BYTES {
        return Err(format!(
            "Workflow file `{}` exceeds {} byte limit.",
            path.display(),
            MAX_WORKFLOW_FILE_BYTES
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_WORKFLOW_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| error.to_string())?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_WORKFLOW_FILE_BYTES {
        return Err(format!(
            "Workflow file `{}` exceeds {} byte limit.",
            path.display(),
            MAX_WORKFLOW_FILE_BYTES
        ));
    }
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

fn interpolate_template(
    template: &str,
    args: &Value,
    steps: &HashMap<String, Value>,
    holes: &HashMap<String, String>,
    questions: &HashMap<String, String>,
) -> String {
    let mut out = String::with_capacity(template.len());
    let mut cursor = template;
    while let Some(start) = cursor.find("{{") {
        out.push_str(&cursor[..start]);
        let after_open = &cursor[start + 2..];
        let Some(end) = after_open.find("}}") else {
            out.push_str(&cursor[start..]);
            return out;
        };
        let expr = after_open[..end].trim();
        if let Some(key) = expr.strip_prefix("args.") {
            if let Some(value) = lookup_json_path(args, key) {
                out.push_str(&value_to_text(value));
            } else {
                out.push_str("{{");
                out.push_str(expr);
                out.push_str("}}");
            }
        } else if let Some(rest) = expr.strip_prefix("steps.") {
            let (step_id, field) = rest.split_once('.').unwrap_or((rest, ""));
            if let Some(value) = steps.get(step_id) {
                if field.is_empty() || field == "text" {
                    out.push_str(&value_to_text(value));
                } else if let Some(nested) = lookup_json_path(value, field) {
                    out.push_str(&value_to_text(nested));
                }
            } else {
                out.push_str("{{");
                out.push_str(expr);
                out.push_str("}}");
            }
        } else if let Some(hole_id) = expr.strip_prefix("holes.") {
            if let Some(fill) = holes.get(hole_id) {
                out.push_str(fill);
            } else {
                out.push_str("{{");
                out.push_str(expr);
                out.push_str("}}");
            }
        } else if let Some(q_id) = expr.strip_prefix("questions.") {
            if let Some(answer) = questions.get(q_id) {
                out.push_str(answer);
            } else {
                out.push_str("{{");
                out.push_str(expr);
                out.push_str("}}");
            }
        } else {
            out.push_str("{{");
            out.push_str(expr);
            out.push_str("}}");
        }
        cursor = &after_open[end + 2..];
    }
    out.push_str(cursor);
    out
}

fn lookup_json_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cursor = value;
    for segment in path.split('.') {
        match cursor {
            Value::Object(map) => cursor = map.get(segment)?,
            Value::Array(items) => {
                let idx = segment.parse::<usize>().ok()?;
                cursor = items.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(cursor)
}

fn value_to_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn parse_canonical_model_selection(canonical: &str) -> Option<ModelSelection> {
    let (base, reasoning) = match canonical.split_once('$') {
        Some((base, level)) => (base, Some(level.to_owned())),
        None => (canonical, None),
    };
    let (provider, model) = base.split_once('/')?;
    if provider.is_empty() || model.is_empty() {
        return None;
    }
    Some(ModelSelection {
        provider: provider.to_owned(),
        model: model.to_owned(),
        reasoning,
        connection: None,
    })
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        text.chars().take(max).collect()
    }
}

fn escape_xml_attr(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

async fn is_executable_file(path: &Path) -> bool {
    if !nibi_kernel_fs::is_file(path).await {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Ok(file) = nibi_kernel_fs::open_read(path).await else {
            return false;
        };
        let Ok(meta) = file.metadata().await else {
            return false;
        };
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// 判断外部 `NIBI_DWF_ENGINE_CMD` 配置的命令是否在当前环境真实可用（含绝对/相对路径与 PATH 搜索）。
pub(crate) async fn command_is_available(command: &str, env_path: Option<&str>) -> bool {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return false;
    }
    let path = Path::new(trimmed);
    let has_separator = trimmed.contains('/') || trimmed.contains('\\');
    if path.is_absolute() || has_separator {
        return is_executable_file(path).await;
    }
    let Some(path_var) = env_path else {
        return false;
    };
    let exts: &[&str] = if cfg!(windows) {
        &["", ".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    for dir in std::env::split_paths(path_var) {
        for ext in exts {
            let candidate = dir.join(format!("{trimmed}{ext}"));
            if is_executable_file(&candidate).await {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
#[path = "dwf_rust_engine_tests.rs"]
mod tests;
