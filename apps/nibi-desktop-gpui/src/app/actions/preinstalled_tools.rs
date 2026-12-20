//! 预装工具浮层动作（W2-09 / AC-P1-15）：状态读取、安装/更新顺序事务、移除确认与进度回传。
//!
//! 下载/解包/运行检查在后台线程执行；UI 线程只消费事件通道，不阻塞渲染。所有权威状态
//! 仍来自磁盘上的 `<dataRoot>/preinstalled-tools/<release>/catalog.json`。

use crate::app::*;
use crate::paths::ShellPaths;
use crate::preinstalled_tools::{
    self, CurlDownloadTransport, DownloadTransport, InstallOptions, Release, ShimSource, ToolsState,
};

#[derive(Debug, Clone)]
pub(in crate::app) enum PreinstalledToolsTaskEvent {
    Progress(Value),
    Finished(Result<PreinstalledTaskResult, String>),
}

#[derive(Debug, Clone)]
pub(in crate::app) enum PreinstalledTaskResult {
    Install { response: Value },
    Remove { tool_id: String, response: Value },
}

struct PreinstalledContext {
    data_root: PathBuf,
    release: Release,
    env: Vec<(String, String)>,
}

fn preinstalled_context() -> Result<PreinstalledContext, String> {
    let paths = ShellPaths::resolve()
        .ok_or_else(|| "无法解析用户目录（HOME/USERPROFILE 未设置）".to_owned())?;
    let env = preinstalled_tools::current_env_pairs();
    let release = preinstalled_tools::resolve_release_from_env(&env);
    Ok(PreinstalledContext {
        data_root: paths.nibi_data_root(),
        release,
        env,
    })
}

fn load_preinstalled_state() -> Result<ToolsState, String> {
    let context = preinstalled_context()?;
    preinstalled_tools::read_state_with_env(
        &context.data_root,
        context.release,
        &context.env,
        preinstalled_tools::host_platform(),
        preinstalled_tools::host_arch(),
    )
}

fn run_install_sequence(
    tool_ids: &[String],
    sender: &smol::channel::Sender<PreinstalledToolsTaskEvent>,
) -> Result<PreinstalledTaskResult, String> {
    let context = preinstalled_context()?;
    let data_root = context.data_root;
    let release = context.release;
    let env = context.env;
    let platform = preinstalled_tools::host_platform();
    let arch = preinstalled_tools::host_arch();
    let transport = CurlDownloadTransport;
    let mut results = Vec::new();
    for tool_id in tool_ids {
        let mut on_progress = |event: Value| {
            let _ = sender.try_send(PreinstalledToolsTaskEvent::Progress(event));
        };
        let response = preinstalled_tools::install_preinstalled_tool(InstallOptions {
            data_root: &data_root,
            release,
            tool_id,
            env: &env,
            platform,
            arch,
            shim_source: ShimSource::Auto,
            transport: &transport as &dyn DownloadTransport,
            progress: &mut on_progress,
        });
        if response["status"].as_str() == Some("ok") {
            results.push(json!({
                "toolId": tool_id,
                "result": response.get("result").cloned().unwrap_or(Value::Null),
            }));
        } else {
            return Ok(PreinstalledTaskResult::Install {
                response: json!({
                    "status": "failed",
                    "toolId": tool_id,
                    "failure": response.get("failure").cloned().unwrap_or(response),
                    "completed": results,
                }),
            });
        }
    }
    Ok(PreinstalledTaskResult::Install {
        response: json!({"status": "ok", "results": results}),
    })
}

fn run_remove(
    tool_id: &str,
    sender: &smol::channel::Sender<PreinstalledToolsTaskEvent>,
) -> Result<PreinstalledTaskResult, String> {
    let context = preinstalled_context()?;
    let response = preinstalled_tools::remove_tool_entries(
        &context.data_root,
        context.release,
        tool_id,
        preinstalled_tools::host_platform(),
    )?;
    let _ = sender;
    Ok(PreinstalledTaskResult::Remove {
        tool_id: tool_id.to_owned(),
        response,
    })
}

impl NibiDesktopApp {
    pub(in crate::app) fn open_preinstalled_tools(&mut self, cx: &mut Context<Self>) {
        self.preinstalled_tools_open = true;
        self.preinstalled_tools_error = None;
        self.preinstalled_tools_notice = None;
        self.preinstalled_tools_remove_confirm = None;
        self.preinstalled_tools_task_errors.clear();
        self.refresh_preinstalled_tools(cx);
        cx.notify();
    }

    pub(in crate::app) fn close_preinstalled_tools(&mut self, cx: &mut Context<Self>) {
        if self.preinstalled_tools_busy.is_some() {
            return;
        }
        self.preinstalled_tools_open = false;
        self.preinstalled_tools_remove_confirm = None;
        self.preinstalled_tools_task_errors.clear();
        cx.notify();
    }

    pub(in crate::app) fn refresh_preinstalled_tools(&mut self, cx: &mut Context<Self>) {
        let generation = self.preinstalled_tools_generation.wrapping_add(1);
        self.preinstalled_tools_generation = generation;
        self.preinstalled_tools_loading = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_preinstalled_state() })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.preinstalled_tools_generation != generation {
                    return;
                }
                app.preinstalled_tools_loading = false;
                match result {
                    Ok(state) => {
                        app.preinstalled_tools_state = Some(state);
                        app.preinstalled_tools_error = None;
                    }
                    Err(error) => {
                        app.preinstalled_tools_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn start_preinstalled_task<F>(&mut self, busy_key: String, cx: &mut Context<Self>, work: F)
    where
        F: FnOnce(
                &smol::channel::Sender<PreinstalledToolsTaskEvent>,
            ) -> Result<PreinstalledTaskResult, String>
            + Send
            + 'static,
    {
        if self.preinstalled_tools_busy.is_some() {
            return;
        }
        self.preinstalled_tools_busy = Some(busy_key);
        self.preinstalled_tools_progress = None;
        self.preinstalled_tools_notice = None;
        self.preinstalled_tools_error = None;
        self.preinstalled_tools_remove_confirm = None;
        let (sender, receiver) = smol::channel::unbounded();
        let thread_sender = sender.clone();
        let spawn_result = std::thread::Builder::new()
            .name("nibi-preinstalled-tools".to_owned())
            .spawn(move || {
                let outcome = work(&thread_sender);
                let _ = thread_sender.try_send(PreinstalledToolsTaskEvent::Finished(outcome));
            });
        if let Err(error) = spawn_result {
            self.preinstalled_tools_busy = None;
            self.preinstalled_tools_error = Some(format!("启动预装工具后台任务失败：{error}"));
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                let Some(entity) = this.upgrade() else {
                    break;
                };
                let mut finished = false;
                entity.update(cx, |app, cx| match event {
                    PreinstalledToolsTaskEvent::Progress(progress) => {
                        app.preinstalled_tools_progress = Some(progress);
                        cx.notify();
                    }
                    PreinstalledToolsTaskEvent::Finished(outcome) => {
                        finished = true;
                        app.finish_preinstalled_task(outcome, cx);
                    }
                });
                if finished {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn finish_preinstalled_task(
        &mut self,
        outcome: Result<PreinstalledTaskResult, String>,
        cx: &mut Context<Self>,
    ) {
        self.preinstalled_tools_busy = None;
        self.preinstalled_tools_progress = None;
        match outcome {
            Ok(PreinstalledTaskResult::Install { response }) => {
                if response["status"].as_str() == Some("ok") {
                    self.preinstalled_tools_notice = Some("已安装所选预装工具".to_owned());
                    self.preinstalled_tools_task_errors.clear();
                    self.preinstalled_tools_error = None;
                } else {
                    let tool_id = response["toolId"].as_str().unwrap_or_default().to_owned();
                    let failure = response
                        .get("failure")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let message = failure["message"].as_str().unwrap_or("安装失败").to_owned();
                    if !tool_id.is_empty() {
                        self.preinstalled_tools_task_errors
                            .insert(tool_id.clone(), message.clone());
                    }
                    let completed = response["completed"].as_array().map(Vec::len).unwrap_or(0);
                    self.preinstalled_tools_error = Some(if completed > 0 {
                        format!("{tool_id} 安装失败（此前已完成 {completed} 项）：{message}")
                    } else if tool_id.is_empty() {
                        format!("安装失败：{message}")
                    } else {
                        format!("{tool_id} 安装失败：{message}")
                    });
                    self.preinstalled_tools_notice = None;
                }
            }
            Ok(PreinstalledTaskResult::Remove { tool_id, response }) => {
                let removed = response["removedEntryNames"]
                    .as_array()
                    .map(Vec::len)
                    .unwrap_or(0);
                self.preinstalled_tools_notice =
                    Some(format!("已移除 {tool_id} 的 {removed} 个入口"));
                self.preinstalled_tools_error = None;
                self.preinstalled_tools_task_errors.remove(&tool_id);
            }
            Err(error) => {
                self.preinstalled_tools_error = Some(error);
                self.preinstalled_tools_notice = None;
            }
        }
        // 线程已完成，刷新磁盘权威状态（新 generation 会令更早的加载结果失效）。
        self.refresh_preinstalled_tools(cx);
        cx.notify();
    }

    pub(in crate::app) fn install_preinstalled_group_action(
        &mut self,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.preinstalled_tools_state.as_ref() else {
            return;
        };
        let tool_ids: Vec<String> = state
            .installable
            .iter()
            .filter(|tool| {
                let in_group = match group_id {
                    "documents" => {
                        preinstalled_tools::DOCUMENT_TOOL_IDS.contains(&tool.tool_id.as_str())
                    }
                    "math" => preinstalled_tools::MATH_TOOL_IDS.contains(&tool.tool_id.as_str()),
                    _ => {
                        !preinstalled_tools::DOCUMENT_TOOL_IDS.contains(&tool.tool_id.as_str())
                            && !preinstalled_tools::MATH_TOOL_IDS.contains(&tool.tool_id.as_str())
                    }
                };
                in_group && tool.status != "upToDate"
            })
            .map(|tool| tool.tool_id.clone())
            .collect();
        if tool_ids.is_empty() {
            return;
        }
        self.start_preinstalled_task(format!("group:{group_id}"), cx, move |sender| {
            run_install_sequence(&tool_ids, sender)
        });
    }

    pub(in crate::app) fn install_single_preinstalled_tool_action(
        &mut self,
        tool_id: &str,
        cx: &mut Context<Self>,
    ) {
        let tool_id = tool_id.to_owned();
        let owned = tool_id.clone();
        self.start_preinstalled_task(format!("install:{tool_id}"), cx, move |sender| {
            run_install_sequence(std::slice::from_ref(&owned), sender)
        });
    }

    pub(in crate::app) fn remove_preinstalled_tool_action(
        &mut self,
        tool_id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.preinstalled_tools_remove_confirm.as_deref() != Some(tool_id) {
            self.preinstalled_tools_remove_confirm = Some(tool_id.to_owned());
            self.preinstalled_tools_notice = None;
            self.preinstalled_tools_error = None;
            cx.notify();
            return;
        }
        let tool_id = tool_id.to_owned();
        let owned = tool_id.clone();
        self.start_preinstalled_task(format!("remove:{tool_id}"), cx, move |sender| {
            run_remove(&owned, sender)
        });
    }

    pub(in crate::app) fn retry_failed_preinstalled_tools_action(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        if self.preinstalled_tools_task_errors.len() != 1 {
            return;
        }
        let tool_id = self
            .preinstalled_tools_task_errors
            .keys()
            .next()
            .cloned()
            .unwrap_or_default();
        if tool_id.is_empty() {
            return;
        }
        self.preinstalled_tools_task_errors.remove(&tool_id);
        let owned = tool_id.clone();
        self.start_preinstalled_task(format!("install:{tool_id}"), cx, move |sender| {
            run_install_sequence(std::slice::from_ref(&owned), sender)
        });
    }

    pub(in crate::app) fn toggle_preinstalled_tools_diagnostics(&mut self, cx: &mut Context<Self>) {
        self.preinstalled_tools_show_diagnostics = !self.preinstalled_tools_show_diagnostics;
        cx.notify();
    }

    pub(in crate::app) fn toggle_preinstalled_tools_licenses(&mut self, cx: &mut Context<Self>) {
        self.preinstalled_tools_show_licenses = !self.preinstalled_tools_show_licenses;
        cx.notify();
    }
}
