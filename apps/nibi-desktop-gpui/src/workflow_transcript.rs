//! 会话内动态工作流（DWF）行渲染（W2-05）。
//!
//! 把内核 V4 行里的工作流结构化载荷投影成聊天区可读的 Markdown：
//! - 后台工作流通知轮（`origin=backgroundResult` + `originMeta.backgroundSource=workflow`）：
//!   `workflowNotification`（terminal / escalation / hole / stall）与 `workflowBlocked` 提醒；
//! - 中枢直接启动/设置调整轮（`origin=workflowLaunch` + `workflowLaunch`）：启动卡与
//!   `amend` 设置变化；
//! - authoring / 观察工具卡（`CreateWorkflow`、`AmendWorkflow`、`SaveWorkflow`、
//!   `FillWorkflowHole`、`ResolveWorkflowQuestion`、`EvalWorkflowSnippet`、`ResumeWorkflowRun`、
//!   `ListSavedWorkflows`、`GetWorkflowRun`、`ListWorkflowRuns`）：名称/来源/实参/设置/脚本
//!   摘要、`display` 诊断与因果图摘要、权限确认窗的结构化说明。
//!
//! 渲染只读行载荷，不解析模型面通知正文（`<task-notification>` 等 XML 只给模型看）；
//! 记不到的字段就省略，不猜测。所有文本有界截断，避免大脚本/长报告撑爆聊天区。

use std::fmt::Write as _;

use serde_json::Value;

use crate::model::{tool_output_text, truncate_chars};

/// 若该行属于工作流呈现范围，返回完整 Markdown 片段；否则 `None` 交给通用渲染。
pub(crate) fn render_workflow_row(row: &Value) -> Option<String> {
    match row["kind"].as_str().unwrap_or_default() {
        "userInput" => render_user_input(row),
        "toolCall" => render_tool_call(row),
        _ => None,
    }
}

fn render_user_input(row: &Value) -> Option<String> {
    if row["origin"].as_str() == Some("backgroundResult")
        && row["originMeta"]["backgroundSource"].as_str() == Some("workflow")
    {
        return Some(render_background_result(row));
    }
    if let Some(launch) = row.get("workflowLaunch").filter(|value| value.is_object()) {
        return Some(render_launch_row(launch));
    }
    if row["origin"].as_str() == Some("workflowLaunch") {
        return Some("### 工作流\n\n> 已记录工作流轮次。\n\n".to_owned());
    }
    None
}

fn render_background_result(row: &Value) -> String {
    let origin_meta = &row["originMeta"];
    let title = origin_meta["title"]
        .as_str()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .or_else(|| {
            origin_meta["workId"]
                .as_str()
                .map(str::trim)
                .filter(|id| !id.is_empty())
        })
        .unwrap_or("工作流");
    let notification = &origin_meta["workflowNotification"];
    if notification.is_object() {
        let mut out = render_notification(title, notification);
        out.push('\n');
        return out;
    }
    if origin_meta["workflowBlocked"].is_object() {
        let mut out = render_blocked(title, &origin_meta["workflowBlocked"]);
        out.push('\n');
        return out;
    }
    // 批量轮 / 旧转录：载荷缺席时退成裸标题行（不把模型面 XML 当用户气泡显示）。
    let mut out = String::new();
    let _ = writeln!(out, "> **工作流通知** · {title}\n");
    out
}

fn render_notification(run_name: &str, notification: &Value) -> String {
    match notification["kind"].as_str().unwrap_or_default() {
        "terminal" => render_terminal_notification(run_name, notification),
        "escalation" => render_escalation_notification(run_name, notification),
        "hole" => render_hole_notification(run_name, notification),
        "stall" => render_stall_notification(run_name, notification),
        _ => format!("> **工作流通知** · {run_name}\n"),
    }
}

fn render_terminal_notification(run_name: &str, notification: &Value) -> String {
    let status = notification["status"].as_str().unwrap_or_default();
    let kind_label = match status {
        "completed" => "工作流已完成".to_owned(),
        "errored" => "工作流出错".to_owned(),
        "stopped" => {
            let reason = stop_reason_label(notification["stopReason"].as_str());
            if reason.is_empty() {
                "工作流已停止".to_owned()
            } else {
                format!("工作流已停止 · {reason}")
            }
        }
        other if !other.is_empty() => format!("工作流（{other}）"),
        _ => "工作流".to_owned(),
    };
    let mut out = String::new();
    let _ = writeln!(out, "> **{kind_label}** · {run_name}");
    if let Some(summary) = notification["summary"]
        .as_str()
        .map(str::trim)
        .filter(|summary| !summary.is_empty())
    {
        let _ = writeln!(out, "> {summary}");
    }
    if let Some(duration) = notification["durationMs"].as_u64() {
        let _ = writeln!(out, "> 耗时：{}", format_duration_ms(duration));
    }
    if let Some(error) = notification["error"]
        .as_str()
        .map(str::trim)
        .filter(|error| !error.is_empty())
    {
        let _ = writeln!(out, "> 错误：{}", truncate_chars(error, 800));
    }
    if let Some(result) = notification["result"].as_str().map(str::trim) {
        let result = if notification["resultForm"].as_str() == Some("json") {
            serde_json::from_str::<Value>(result)
                .ok()
                .and_then(|value| serde_json::to_string_pretty(&value).ok())
                .unwrap_or_else(|| result.to_owned())
        } else {
            result.to_owned()
        };
        if !result.is_empty() {
            let truncated = notification["resultTruncated"].as_bool() == Some(true);
            let preview = truncate_chars(&result, 1_200);
            let suffix = if truncated {
                "（已截断，完整值见运行详情）"
            } else {
                ""
            };
            let _ = write_multiline_quote(&mut out, &format!("结果{suffix}："), &preview);
        }
    }
    if let Some(reports) = notification
        .get("reports")
        .filter(|value| value.is_object())
    {
        let count = reports["count"].as_u64().unwrap_or(0);
        let shown = reports["shown"].as_u64().unwrap_or(0);
        if count > 0 || shown > 0 {
            let _ = writeln!(out, "> 报告：共 {count} 条（预览 {shown} 条）");
            if let Some(preview) = reports["preview"].as_array() {
                for item in preview.iter().filter_map(Value::as_str) {
                    let _ = writeln!(out, "> - {}", truncate_chars(item.trim(), 200));
                }
            }
        }
    }
    if let Some(artifacts) = notification["artifacts"].as_array()
        && !artifacts.is_empty()
    {
        let mut listed = 0usize;
        for artifact in artifacts {
            let id = artifact["id"].as_str().unwrap_or_default();
            let title = artifact["title"]
                .as_str()
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .unwrap_or(id);
            let kind = artifact["kind"].as_str().unwrap_or("file");
            let version = artifact["version"].as_u64().unwrap_or(1);
            let mut detail = format!("{kind} · v{version}");
            if artifact["primary"].as_bool() == Some(true) {
                detail.push_str(" · 交付物");
            }
            let _ = write!(out, "> - 产物：{title}（{detail}）");
            if let Some(description) = artifact["description"]
                .as_str()
                .map(str::trim)
                .filter(|description| !description.is_empty())
            {
                let _ = write!(out, " — {}", truncate_chars(description, 240));
            }
            out.push('\n');
            listed += 1;
        }
        if notification["artifactsTruncated"].as_bool() == Some(true) && listed > 0 {
            let _ = writeln!(out, "> - 其余产物见运行详情");
        }
    }
    out
}

fn render_escalation_notification(run_name: &str, notification: &Value) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "> **子代理提出了问题** · {run_name}");
    if let Some(actor) = notification["actor"]
        .as_str()
        .map(str::trim)
        .filter(|actor| !actor.is_empty())
    {
        let _ = writeln!(out, "> 子代理：{actor}");
    }
    if let Some(question) = notification["question"].as_str().map(str::trim) {
        let _ = write_multiline_quote(&mut out, "问题：", &truncate_chars(question, 1_200));
    }
    if let Some(context) = notification["context"]
        .as_str()
        .map(str::trim)
        .filter(|context| !context.is_empty())
    {
        let _ = write_multiline_quote(&mut out, "背景：", &truncate_chars(context, 800));
    }
    if let Some(qid) = notification["qid"].as_str().filter(|qid| !qid.is_empty()) {
        let _ = writeln!(out, "> 问题 ID：{qid}");
    }
    out
}

fn render_hole_notification(run_name: &str, notification: &Value) -> String {
    let name = notification["name"].as_str().unwrap_or("留白");
    let mut out = String::new();
    let _ = writeln!(out, "> **工作流留白** · {run_name} · {name}");
    if let Some(kind) = notification["type"]
        .as_str()
        .map(str::trim)
        .filter(|kind| !kind.is_empty())
    {
        let _ = writeln!(out, "> 类型：{kind}");
    }
    if let Some(prompt) = notification["prompt"]
        .as_str()
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
    {
        let _ = write_multiline_quote(&mut out, "说明：", &truncate_chars(prompt, 1_200));
    }
    let before = notification["before"].as_str().unwrap_or_default();
    let after = notification["after"].as_str().unwrap_or_default();
    if !before.is_empty() || !after.is_empty() {
        let _ = writeln!(
            out,
            "> 位置：{} → {}",
            if before.is_empty() { "开始" } else { before },
            if after.is_empty() { "结束" } else { after }
        );
    }
    if let Some(path) = notification["draftPath"]
        .as_str()
        .map(str::trim)
        .filter(|path| !path.is_empty())
    {
        match notification["line"].as_u64() {
            Some(line) => {
                let _ = writeln!(out, "> 草稿：{path}:{line}");
            }
            None => {
                let _ = writeln!(out, "> 草稿：{path}");
            }
        }
    }
    if let Some(site) = notification["siteId"]
        .as_str()
        .filter(|site| !site.is_empty())
    {
        let ordinal = notification["ordinal"].as_u64().unwrap_or(0);
        let _ = writeln!(out, "> 站点：{site}@{ordinal}");
    }
    out
}

fn render_stall_notification(run_name: &str, notification: &Value) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "> **工作流等待模型** · {run_name}");
    if let Some(since) = notification["sinceMs"].as_u64() {
        let _ = writeln!(out, "> 已等待：{}", format_duration_ms(since));
    }
    if let Some(reason) = notification["reason"]
        .as_str()
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
    {
        let _ = writeln!(out, "> 原因：{reason}");
    }
    if let Some(cap) = notification["cap"].as_u64() {
        let _ = writeln!(out, "> 最大并发数：{cap}");
    }
    out
}

fn render_blocked(run_name: &str, blocked: &Value) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "> **工作流等待主代理** · {run_name}");
    let questions = blocked["questions"].as_u64().unwrap_or(0);
    let holes = blocked["holes"].as_u64().unwrap_or(0);
    let mut parts: Vec<String> = Vec::new();
    if questions > 0 {
        parts.push(format!("{questions} 个问题"));
    }
    if holes > 0 {
        parts.push(format!("{holes} 处留白"));
    }
    if let Some(since) = blocked["sinceMs"].as_u64() {
        parts.push(format!("已等待 {}", format_duration_ms(since)));
    }
    if !parts.is_empty() {
        let _ = writeln!(out, "> {}", parts.join(" · "));
    }
    out
}

fn render_launch_row(launch: &Value) -> String {
    let name = launch["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("未命名工作流");
    let mut out = String::new();
    if let Some(amend) = launch.get("amend").filter(|value| value.is_object()) {
        let _ = writeln!(out, "### 工作流设置调整 · {name}\n");
        if let Some(predecessor) = amend["predecessorRunId"]
            .as_str()
            .filter(|id| !id.is_empty())
        {
            let _ = writeln!(out, "- 前驱运行：{predecessor}");
        }
        if let Some(model) = amend.get("subagentModel").filter(|value| value.is_object()) {
            let from = model["from"]
                .as_str()
                .filter(|value| !value.is_empty())
                .unwrap_or("默认");
            let to = model["to"]
                .as_str()
                .filter(|value| !value.is_empty())
                .unwrap_or("默认");
            let _ = writeln!(out, "- 子代理模型：{from} → {to}");
        }
        if let Some(concurrency) = amend
            .get("maxConcurrency")
            .filter(|value| value.is_object())
        {
            let from = concurrency["from"]
                .as_u64()
                .map(|value| value.to_string())
                .unwrap_or_else(|| "默认".to_owned());
            let to = concurrency["to"]
                .as_u64()
                .map(|value| value.to_string())
                .unwrap_or_else(|| "默认".to_owned());
            let mut line = format!("- 并发上限：{from} → {to}");
            if let Some(ceiling) = amend["ceiling"].as_u64() {
                line.push_str(&format!("（默认并发 {ceiling}）"));
            }
            let _ = writeln!(out, "{line}");
        }
        if amend.get("predecessorRunId").is_none()
            && amend.get("subagentModel").is_none()
            && amend.get("maxConcurrency").is_none()
        {
            let _ = writeln!(out, "- 就地调整运行设置");
        }
        out.push('\n');
        return out;
    }
    let _ = writeln!(out, "### 工作流启动 · {name}\n");
    if let Some(description) = launch["description"]
        .as_str()
        .map(str::trim)
        .filter(|description| !description.is_empty())
    {
        let _ = writeln!(out, "{description}\n");
    }
    if let Some(scope) = launch["scope"].as_str() {
        let label = if scope == "global" {
            "全局"
        } else {
            "项目"
        };
        let _ = writeln!(out, "- 范围：{label}");
    }
    if let Some(path) = launch["path"]
        .as_str()
        .map(str::trim)
        .filter(|path| !path.is_empty())
    {
        let _ = writeln!(out, "- 脚本路径：`{path}`");
    }
    if let Some(args) = launch.get("args").filter(|value| value.is_object())
        && !args.as_object().is_some_and(serde_json::Map::is_empty)
    {
        let text = serde_json::to_string(args).unwrap_or_default();
        let _ = writeln!(out, "- 实参：`{}`", truncate_chars(&text, 600));
    }
    if let Some(script) = launch["script"].as_str()
        && !script.trim().is_empty()
    {
        let preview = truncate_chars(script.trim(), 1_000);
        let _ = writeln!(out, "\n```ts\n{preview}\n```\n");
    }
    if let Some(display) = launch.get("display").filter(|value| value.is_object()) {
        for line in render_workflow_display(display) {
            let _ = writeln!(out, "- {line}");
        }
    }
    out.push('\n');
    out
}

fn render_tool_call(row: &Value) -> Option<String> {
    let tool_name = row["toolName"].as_str().unwrap_or_default();
    if !is_workflow_tool(tool_name) {
        return None;
    }
    let status = tool_status_label(row["status"].as_str().unwrap_or_default());
    let input = row
        .get("input")
        .filter(|value| value.is_object())
        .cloned()
        .or_else(|| {
            row["inputText"]
                .as_str()
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .filter(|value| value.is_object())
        })
        .unwrap_or(Value::Null);
    let mut out = String::new();
    let _ = writeln!(out, "> **工具 · {tool_name}** · {status}");
    if let Some(message) = row["error"]["message"]
        .as_str()
        .map(str::trim)
        .filter(|message| !message.is_empty())
    {
        let _ = writeln!(out, "> 错误：{}", truncate_chars(message, 500));
    }
    for line in workflow_tool_summary(tool_name, &input) {
        let _ = writeln!(out, "> {line}");
    }
    if let Some(display) = row.get("display").filter(|value| value.is_object()) {
        for line in render_workflow_display(display) {
            let _ = writeln!(out, "> {line}");
        }
    }
    if let Some(text) = tool_output_text(row)
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        let _ = write_multiline_quote(&mut out, "输出：", &truncate_chars(text, 500));
    }
    out.push('\n');
    Some(out)
}

fn is_workflow_tool(name: &str) -> bool {
    matches!(
        name,
        "CreateWorkflow"
            | "AmendWorkflow"
            | "SaveWorkflow"
            | "FillWorkflowHole"
            | "ResolveWorkflowQuestion"
            | "EvalWorkflowSnippet"
            | "ResumeWorkflowRun"
            | "ListSavedWorkflows"
            | "GetWorkflowRun"
            | "ListWorkflowRuns"
    )
}

fn workflow_tool_summary(tool_name: &str, input: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    match tool_name {
        "CreateWorkflow" => {
            if let Some(name) = non_empty_str(&input["name"]) {
                lines.push(format!("名称：{name}"));
            }
            if let Some(saved) = input.get("saved").filter(|value| value.is_object()) {
                let saved_name = saved["name"].as_str().unwrap_or("未命名");
                let scope = saved["scope"]
                    .as_str()
                    .map(|value| {
                        if value == "global" {
                            "全局"
                        } else {
                            "项目"
                        }
                    })
                    .unwrap_or("项目");
                let mut line = format!("来源：已保存工作流 {saved_name}（{scope}）");
                if let Some(path) = non_empty_str(&saved["path"]) {
                    line.push_str(&format!(" · {path}"));
                }
                if let Some(args) = saved.get("args").filter(|value| value.is_object())
                    && !args.as_object().is_some_and(serde_json::Map::is_empty)
                {
                    let text = serde_json::to_string(args).unwrap_or_default();
                    line.push_str(&format!(" · 实参 {}", truncate_chars(&text, 240)));
                }
                lines.push(line);
            } else if let Some(path) = non_empty_str(&input["path"]) {
                lines.push(format!("来源：脚本文件 {path}"));
            } else if let Some(script) = input["script"].as_str() {
                lines.push(format!("来源：内联脚本（{} 字符）", script.chars().count()));
            }
            if let Some(args) = input.get("args").filter(|value| value.is_object())
                && !args.as_object().is_some_and(serde_json::Map::is_empty)
            {
                let text = serde_json::to_string(args).unwrap_or_default();
                lines.push(format!("实参：{}", truncate_chars(&text, 300)));
            }
            if let Some(limit) = input["max_concurrency"].as_u64() {
                lines.push(format!("并发上限：{limit}"));
            }
            if let Some(model) = non_empty_str(&input["subagent_model"]) {
                lines.push(format!("子代理模型：{model}"));
            }
            if let Some(script) = input["script"].as_str()
                && !script.trim().is_empty()
            {
                let preview = truncate_chars(
                    script
                        .trim()
                        .lines()
                        .take(6)
                        .collect::<Vec<_>>()
                        .join("\n")
                        .as_str(),
                    320,
                );
                lines.push(format!("脚本预览：`{}`", preview.replace('\n', " ⏎ ")));
            }
        }
        "AmendWorkflow" => {
            if let Some(run_id) = non_empty_str(&input["run_id"]) {
                lines.push(format!("运行：{run_id}"));
            }
            if let Some(name) = non_empty_str(&input["name"]) {
                lines.push(format!("名称：{name}"));
            }
            if let Some(script) = input["script"].as_str() {
                lines.push(format!("脚本：内联（{} 字符）", script.chars().count()));
            } else if let Some(path) = non_empty_str(&input["path"]) {
                lines.push(format!("脚本：文件 {path}"));
            } else if input.is_object() {
                lines.push("脚本：沿用前驱".to_owned());
            }
            match input.get("max_concurrency") {
                Some(Value::Null) => lines.push("并发上限：回到默认".to_owned()),
                Some(value) => {
                    if let Some(limit) = value.as_u64() {
                        lines.push(format!("并发上限：{limit}"));
                    }
                }
                None => {}
            }
            match input.get("subagent_model") {
                Some(Value::Null) => lines.push("子代理模型：回到默认".to_owned()),
                Some(value) => {
                    if let Some(model) = value.as_str().filter(|model| !model.is_empty()) {
                        lines.push(format!("子代理模型：{model}"));
                    }
                }
                None => {}
            }
        }
        "SaveWorkflow" => {
            if let Some(name) = non_empty_str(&input["name"]) {
                lines.push(format!("名称：{name}"));
            }
            if let Some(scope) = input["scope"].as_str() {
                lines.push(format!(
                    "范围：{}",
                    if scope == "global" {
                        "全局"
                    } else {
                        "项目"
                    }
                ));
            }
            if let Some(description) = non_empty_str(&input["description"]) {
                lines.push(format!("说明：{}", truncate_chars(description, 240)));
            }
            if let Some(when_to_use) = non_empty_str(&input["whenToUse"]) {
                lines.push(format!("适用场景：{}", truncate_chars(when_to_use, 200)));
            }
            if let Some(args) = input["args"].as_object()
                && !args.is_empty()
            {
                let names: Vec<String> = args
                    .iter()
                    .map(|(name, spec)| {
                        let kind = spec["type"].as_str().unwrap_or("string");
                        let required = spec["required"].as_bool() == Some(true);
                        if required {
                            format!("{name}:{kind}*")
                        } else {
                            format!("{name}:{kind}")
                        }
                    })
                    .collect();
                lines.push(format!("实参声明：{}", names.join("、")));
            }
            if let Some(run_id) = non_empty_str(&input["run_id"]) {
                lines.push(format!("来源运行：{run_id}"));
            }
            if let Some(script) = input
                .get("script")
                .and_then(Value::as_str)
                .filter(|script| !script.is_empty())
            {
                lines.push(format!("脚本：内联（{} 字符）", script.chars().count()));
            }
            if input["overwrite"].as_bool() == Some(true) {
                lines.push("覆盖同名工作流：是".to_owned());
            }
            if input["shadowing"].as_bool() == Some(true) {
                lines.push("创建同名遮蔽：是".to_owned());
            }
        }
        "FillWorkflowHole" => {
            if let Some(run_id) = non_empty_str(&input["run_id"]) {
                lines.push(format!("运行：{run_id}"));
            }
            if let Some(hole_id) = non_empty_str(&input["hole_id"]) {
                lines.push(format!("留白：{hole_id}"));
            }
            if let Some(path) = non_empty_str(&input["path"]) {
                lines.push(format!("补全代码文件：{path}"));
            } else if let Some(script) = input["script"].as_str() {
                let preview = truncate_chars(script.trim(), 280);
                lines.push(format!("补全代码：`{}`", preview.replace('\n', " ⏎ ")));
            }
        }
        "ResolveWorkflowQuestion" => {
            if let Some(qid) = non_empty_str(&input["question_id"]) {
                lines.push(format!("问题：{qid}"));
            }
            if let Some(answer) = non_empty_str(&input["answer"]) {
                lines.push(format!("回答：{}", truncate_chars(answer, 400)));
            }
        }
        "EvalWorkflowSnippet" => {
            if let Some(path) = non_empty_str(&input["path"]) {
                lines.push(format!("代码文件：{path}"));
            } else if let Some(code) = input["code"].as_str() {
                lines.push(format!("内联代码（{} 字符）", code.chars().count()));
                let preview = truncate_chars(code.trim(), 280);
                if !preview.is_empty() {
                    lines.push(format!("代码预览：`{}`", preview.replace('\n', " ⏎ ")));
                }
            }
            if let Some(timeout) = input["timeoutMs"].as_u64() {
                lines.push(format!("超时：{timeout} ms"));
            }
        }
        "ResumeWorkflowRun" => {
            if let Some(run_id) = non_empty_str(&input["run_id"]) {
                lines.push(format!("运行：{run_id}"));
            }
        }
        "GetWorkflowRun" => {
            if let Some(run_id) = non_empty_str(&input["run_id"]) {
                lines.push(format!("运行：{run_id}"));
            }
            if let Some(tail) = input["log_tail"]
                .as_u64()
                .or_else(|| input["logTail"].as_u64())
            {
                lines.push(format!("日志尾部：{tail}"));
            }
        }
        "ListWorkflowRuns" => {
            if let Some(limit) = input["limit"].as_u64() {
                lines.push(format!("上限：{limit}"));
            }
            if let Some(statuses) = input["statuses"].as_array()
                && !statuses.is_empty()
            {
                let list: Vec<&str> = statuses.iter().filter_map(Value::as_str).collect();
                if !list.is_empty() {
                    lines.push(format!("状态过滤：{}", list.join("、")));
                }
            }
        }
        _ => {}
    }
    lines
}

/// `display`（`kind:"create_workflow"` 或观察类）摘要：诊断与因果图计数/阶段/留白。
fn render_workflow_display(display: &Value) -> Vec<String> {
    if display["kind"].as_str() != Some("create_workflow") {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let diagnostics = display["diagnostics"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let error_count = display["errorCount"].as_u64().unwrap_or(0);
    if !diagnostics.is_empty() || error_count > 0 {
        lines.push(format!(
            "诊断：{error_count} 个错误 / 共 {} 条",
            diagnostics.len()
        ));
        for diagnostic in diagnostics.iter().take(8) {
            let line = diagnostic["line"].as_u64().unwrap_or(0);
            let column = diagnostic["column"].as_u64().unwrap_or(0);
            let code = diagnostic["code"].as_u64().unwrap_or(0);
            let message = diagnostic["message"].as_str().unwrap_or_default().trim();
            if message.is_empty() {
                continue;
            }
            lines.push(format!(
                "行{line}:{column} [{code}] {}",
                truncate_chars(message, 200)
            ));
        }
        if diagnostics.len() > 8 {
            lines.push(format!("…其余 {} 条诊断见运行详情", diagnostics.len() - 8));
        }
    }
    if let Some(graph) = display
        .get("causalityGraph")
        .filter(|value| value.is_object())
    {
        let steps = graph["steps"].as_array().map_or(0, Vec::len);
        let participants = graph["participants"].as_array().map_or(0, Vec::len);
        let handoffs = graph["handoffs"].as_array().map_or(0, Vec::len);
        let phases = graph["phases"].as_array().cloned().unwrap_or_default();
        let holes = graph["holes"].as_array().cloned().unwrap_or_default();
        if steps > 0 || !phases.is_empty() || participants > 0 {
            let mut line = format!("因果图：{steps} 步 · {participants} 参与者 · {handoffs} 交接");
            if !phases.is_empty() {
                let names: Vec<String> = phases
                    .iter()
                    .map(|phase| {
                        phase["name"]
                            .as_str()
                            .map(str::trim)
                            .filter(|name| !name.is_empty())
                            .unwrap_or("未分组")
                            .to_owned()
                    })
                    .collect();
                line.push_str(&format!(" · 阶段：{}", names.join(" → ")));
            }
            if graph["truncated"].as_bool() == Some(true) {
                line.push_str("（截断）");
            }
            lines.push(line);
        }
        if !holes.is_empty() {
            let list: Vec<String> = holes
                .iter()
                .filter_map(|hole| {
                    let name = hole["name"].as_str()?.trim();
                    let kind = hole["type"].as_str().unwrap_or_default();
                    Some(format!("{name}（{kind}）"))
                })
                .take(6)
                .collect();
            if !list.is_empty() {
                lines.push(format!("留白：{}", list.join("、")));
            }
        }
    }
    if let Some(display_fill) = display.get("fill").filter(|value| value.is_object()) {
        let name = display_fill["name"].as_str().unwrap_or("留白");
        let site_id = display_fill["siteId"].as_str().unwrap_or_default();
        lines.push(format!("补全留白：{name}（{site_id}）"));
    }
    lines
}

/// 工作流 authoring / 留白工具的权限确认窗说明。非工作流工具返回 `None`。
pub(crate) fn format_workflow_permission_detail(tool: &str, detail: &Value) -> Option<String> {
    if !is_workflow_tool(tool) || !detail.is_object() {
        return None;
    }
    let mut lines = workflow_tool_summary(tool, detail);
    if let Some(script) = detail["script"]
        .as_str()
        .map(str::trim)
        .filter(|script| !script.is_empty())
    {
        let preview = truncate_chars(script, 600);
        lines.push(format!("脚本预览：\n{preview}"));
        if script.chars().count() > 600 {
            lines.push("…（脚本已截断，完整内容以执行时入参为准）".to_owned());
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(truncate_chars(&lines.join("\n"), 1_800))
}

fn tool_status_label(status: &str) -> &'static str {
    match status {
        "inputStreaming" => "准备中",
        "pendingApproval" => "等待确认",
        "running" => "运行中",
        "success" => "成功",
        "error" => "失败",
        "cancelled" => "已取消",
        _ => "未知状态",
    }
}

fn stop_reason_label(reason: Option<&str>) -> &str {
    match reason {
        Some("user") => "用户停止",
        Some("model") => "模型停止",
        Some("provider") => "接口错误",
        Some("interrupted") => "进程已退出",
        Some("superseded") => "被替代",
        Some(other) => other,
        None => "",
    }
}

fn non_empty_str(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        return format!("{ms}ms");
    }
    let seconds = ms / 1_000;
    if seconds < 60 {
        return format!("{seconds} 秒");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        let rest = seconds % 60;
        return if rest == 0 {
            format!("{minutes} 分")
        } else {
            format!("{minutes} 分 {rest} 秒")
        };
    }
    let hours = minutes / 60;
    let rest = minutes % 60;
    if rest == 0 {
        format!("{hours} 小时")
    } else {
        format!("{hours} 小时 {rest} 分")
    }
}

fn write_multiline_quote(out: &mut String, label: &str, text: &str) -> std::fmt::Result {
    if text.trim().is_empty() {
        return Ok(());
    }
    let mut first = true;
    for line in text.lines() {
        if first {
            writeln!(out, "> {label}{line}")?;
            first = false;
        } else {
            writeln!(out, "> {line}")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn terminal_notification_renders_result_artifacts_and_not_user_bubble() {
        let row = json!({
            "rowId": 1,
            "kind": "userInput",
            "origin": "backgroundResult",
            "text": "<task-notification>raw xml</task-notification>",
            "originMeta": {
                "backgroundSource": "workflow",
                "workId": "run_1",
                "title": "数据分析",
                "workflowNotification": {
                    "kind": "terminal",
                    "status": "completed",
                    "summary": "Workflow \"数据分析\" completed.",
                    "result": "{\"ok\":true}",
                    "resultForm": "json",
                    "durationMs": 65_000,
                    "reports": {"count": 3, "shown": 1, "preview": ["结论一"]},
                    "artifacts": [
                        {"id": "a1", "kind": "markdown", "title": "报告", "version": 2, "primary": true, "description": "完整报告"},
                        {"id": "a2", "kind": "chart", "title": "趋势图", "version": 1}
                    ]
                }
            }
        });
        let rendered = render_workflow_row(&row).expect("workflow row");
        assert!(!rendered.contains("### 你"));
        assert!(!rendered.contains("<task-notification>"));
        assert!(rendered.contains("工作流已完成"));
        assert!(rendered.contains("数据分析"));
        assert!(rendered.contains("1 分 5 秒"));
        assert!(rendered.contains("\"ok\": true"));
        assert!(rendered.contains("报告"));
        assert!(rendered.contains("交付物"));
        assert!(rendered.contains("趋势图"));
        assert!(rendered.contains("预览 1 条"));
    }

    #[test]
    fn escalation_hole_stall_and_blocked_rows_render_payload_fields() {
        let escalation = json!({
            "kind": "userInput",
            "origin": "backgroundResult",
            "originMeta": {
                "backgroundSource": "workflow",
                "title": "调研",
                "workflowNotification": {
                    "kind": "escalation",
                    "qid": "q1",
                    "actor": "研究员1",
                    "question": "选哪个数据源？",
                    "context": "两个候选"
                }
            }
        });
        let rendered = render_workflow_row(&escalation).expect("escalation");
        assert!(rendered.contains("子代理提出了问题"));
        assert!(rendered.contains("研究员1"));
        assert!(rendered.contains("选哪个数据源？"));

        let hole = json!({
            "kind": "userInput",
            "origin": "backgroundResult",
            "originMeta": {
                "backgroundSource": "workflow",
                "title": "生成报告",
                "workflowNotification": {
                    "kind": "hole",
                    "siteId": "hole#1",
                    "ordinal": 2,
                    "name": "结论段",
                    "type": "string",
                    "prompt": "写结论",
                    "draftPath": "draft.ts",
                    "line": 12,
                    "before": "分析",
                    "after": "汇总"
                }
            }
        });
        let rendered = render_workflow_row(&hole).expect("hole");
        assert!(rendered.contains("工作流留白"));
        assert!(rendered.contains("结论段"));
        assert!(rendered.contains("draft.ts:12"));
        assert!(rendered.contains("分析 → 汇总"));

        let stall = json!({
            "kind": "userInput",
            "origin": "backgroundResult",
            "originMeta": {
                "backgroundSource": "workflow",
                "title": "批量",
                "workflowNotification": {
                    "kind": "stall",
                    "sinceMs": 1_200_000,
                    "reason": "provider_error",
                    "cap": 4
                }
            }
        });
        let rendered = render_workflow_row(&stall).expect("stall");
        assert!(rendered.contains("工作流等待模型"));
        assert!(rendered.contains("20 分"));
        assert!(rendered.contains("provider_error"));
        assert!(rendered.contains("最大并发数：4"));

        let blocked = json!({
            "kind": "userInput",
            "origin": "backgroundResult",
            "originMeta": {
                "backgroundSource": "workflow",
                "title": "长任务",
                "workflowBlocked": {"questions": 2, "holes": 1, "sinceMs": 900_000}
            }
        });
        let rendered = render_workflow_row(&blocked).expect("blocked");
        assert!(rendered.contains("工作流等待主代理"));
        assert!(rendered.contains("2 个问题 · 1 处留白"));
        assert!(rendered.contains("15 分"));
    }

    #[test]
    fn workflow_launch_and_amend_rows_render_cards_without_bubble() {
        let launch = json!({
            "kind": "userInput",
            "origin": "workflowLaunch",
            "text": "started workflow",
            "workflowLaunch": {
                "runId": "run_1",
                "toolCallId": "launch-1",
                "name": "周报生成",
                "description": "汇总本周提交",
                "scope": "project",
                "args": {"week": 50},
                "script": "export default async function() { return 1 }",
                "display": {
                    "kind": "create_workflow",
                    "ok": true,
                    "errorCount": 0,
                    "diagnostics": [],
                    "causalityGraph": {
                        "steps": [{"id": "s1"}],
                        "lanes": [],
                        "participants": [{"id": "p1"}],
                        "handoffs": [],
                        "phases": [{"id": "ph1", "name": "收集"}, {"id": "ph2", "name": "汇总"}],
                        "holes": []
                    }
                }
            }
        });
        let rendered = render_workflow_row(&launch).expect("launch");
        assert!(!rendered.contains("### 你"));
        assert!(rendered.contains("工作流启动 · 周报生成"));
        assert!(rendered.contains("汇总本周提交"));
        assert!(rendered.contains("```ts"));
        assert!(rendered.contains("阶段：收集 → 汇总"));

        let amend = json!({
            "kind": "userInput",
            "origin": "workflowLaunch",
            "workflowLaunch": {
                "runId": "run_2",
                "toolCallId": "settings-1",
                "name": "周报生成",
                "amend": {
                    "predecessorRunId": "run_1",
                    "subagentModel": {"from": "p/m1", "to": "p/m2"},
                    "maxConcurrency": {"from": 4, "to": 2},
                    "ceiling": 8
                }
            }
        });
        let rendered = render_workflow_row(&amend).expect("amend");
        assert!(rendered.contains("工作流设置调整"));
        assert!(rendered.contains("p/m1 → p/m2"));
        assert!(rendered.contains("4 → 2"));
        assert!(rendered.contains("默认并发 8"));
    }

    #[test]
    fn authoring_tool_rows_render_settings_display_and_diagnostics() {
        let create = json!({
            "kind": "toolCall",
            "toolName": "CreateWorkflow",
            "status": "success",
            "input": {
                "name": "竞品调研",
                "saved": {"name": "research", "scope": "project", "args": {"topic": "ai"}},
                "max_concurrency": 3,
                "subagent_model": "provider/model"
            },
            "display": {
                "kind": "create_workflow",
                "ok": true,
                "errorCount": 0,
                "diagnostics": [{"line": 4, "column": 1, "code": 1001, "message": "提示信息"}],
                "causalityGraph": {
                    "steps": [{"id": "s1"}, {"id": "s2"}],
                    "lanes": [],
                    "participants": [{"id": "p1"}],
                    "handoffs": [],
                    "phases": [{"id": "ph1", "name": "检索"}],
                    "holes": [{"siteId": "hole#1", "name": "结论", "type": "string"}]
                }
            },
            "output": {"text": "started run dwfrun-1"}
        });
        let rendered = render_workflow_row(&create).expect("create row");
        assert!(rendered.contains("工具 · CreateWorkflow"));
        assert!(rendered.contains("已保存工作流 research"));
        assert!(rendered.contains("并发上限：3"));
        assert!(rendered.contains("行4:1 [1001] 提示信息"));
        assert!(rendered.contains("因果图：2 步 · 1 参与者"));
        assert!(rendered.contains("留白：结论（string）"));
        assert!(rendered.contains("started run dwfrun-1"));

        let fill = json!({
            "kind": "toolCall",
            "toolName": "FillWorkflowHole",
            "status": "pendingApproval",
            "input": {"run_id": "run_1", "hole_id": "hole#1", "script": "return 'x'"},
            "display": {"kind": "create_workflow", "ok": true, "errorCount": 0, "diagnostics": [], "fill": {"siteId": "hole#1", "name": "结论"}}
        });
        let rendered = render_workflow_row(&fill).expect("fill row");
        assert!(rendered.contains("等待确认"));
        assert!(rendered.contains("留白：hole#1"));
        assert!(rendered.contains("补全留白：结论"));
    }

    #[test]
    fn permission_detail_formats_authoring_inputs_and_ignores_other_tools() {
        let detail = json!({
            "name": "竞品调研",
            "saved": {"name": "research", "scope": "project", "args": {"topic": "ai"}},
            "max_concurrency": 3,
            "subagent_model": "provider/model",
            "script": "export default async function() { return 1 }"
        });
        let text = format_workflow_permission_detail("CreateWorkflow", &detail).expect("detail");
        assert!(text.contains("已保存工作流 research"));
        assert!(text.contains("并发上限：3"));
        assert!(text.contains("子代理模型：provider/model"));
        assert!(text.contains("脚本预览"));

        let amend = json!({
            "run_id": "run_1",
            "max_concurrency": null,
            "subagent_model": null
        });
        let text = format_workflow_permission_detail("AmendWorkflow", &amend).expect("amend");
        assert!(text.contains("沿用前驱"));
        assert!(text.contains("并发上限：回到默认"));
        assert!(text.contains("子代理模型：回到默认"));

        let save = json!({
            "name": "周报",
            "scope": "global",
            "description": "生成周报",
            "args": {"week": {"type": "number", "required": true}},
            "run_id": "run_1"
        });
        let text = format_workflow_permission_detail("SaveWorkflow", &save).expect("save");
        assert!(text.contains("范围：全局"));
        assert!(text.contains("week:number*"));
        assert!(text.contains("来源运行：run_1"));

        assert!(format_workflow_permission_detail("Bash", &detail).is_none());
    }
}
