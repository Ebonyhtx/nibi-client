//! 会话分享动作（W2-07 / H13）：发布预检/投影/准备/上传/确认，以及 `.nibi-share` 导入
//! （手工分享码输入与深链 `nibi://share/import?code=` 队列）与继续对话。
//!
//! 网络与完整性引擎在 `crate::share`；内核权威仍是 `nibi-rs`：导入会话走 legacy
//! `session/create` 的 `importedHistory.source = "sharedContext"` + 完整 provenance，
//! 首条消息由内核 `context_refs` 附加为只给模型看的 Meta 消息。

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::app::*;
use crate::http::CurlTransport;
use crate::share::{
    AccessMode, ArtifactBytesReader, LocalExportFormat, ShareApi, ShareError, SharePublishLimits,
    ShareRecord, available_product_turns, build_public_projection, cleanup_failed_import,
    complete_share_import, export_projection_html, export_projection_markdown,
    publish_projection_with_progress, resolve_share_api_origin, resolve_share_web_origin,
    stage_share_import, valid_share_code, write_local_share_export,
};

const SHARE_IMPORT_CHUNK_BYTES: u64 = 512 * 1024;
const SHARE_MAX_LOCAL_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024;

/// 生产 `ArtifactBytesReader`：attachment 走内核 `v4/conversation/attachmentRead` 分块读取；
/// artifact row 的 `ref` 是工作区路径，按 canonical 路径校验必须落在工作区内。
struct KernelShareReader {
    client: Arc<KernelClient>,
    session_id: String,
    workspace: PathBuf,
}

impl ArtifactBytesReader for KernelShareReader {
    fn read_attachment(
        &mut self,
        row: &Value,
        attachment: &Value,
        index: usize,
    ) -> Result<Vec<u8>, String> {
        let row_id = row["rowId"]
            .as_u64()
            .ok_or_else(|| "附件所在行缺少 rowId。".to_owned())?;
        let entity_id = row["entityId"]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "附件所在行缺少 entityId。".to_owned())?;
        let reference = attachment["previewRef"]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or_else(|| attachment["ref"].as_str().map(str::trim))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "附件缺少引用。".to_owned())?;
        let mut offset = 0u64;
        let mut data: Vec<u8> = Vec::new();
        let mut total_bytes = 0u64;
        loop {
            let response = self
                .client
                .conversation_attachment_read(
                    &self.session_id,
                    (row_id, entity_id),
                    index,
                    reference,
                    offset,
                    SHARE_IMPORT_CHUNK_BYTES,
                )
                .map_err(|error| format!("读取附件失败：{error}"))?;
            total_bytes = response["totalBytes"].as_u64().unwrap_or(total_bytes);
            if total_bytes > SHARE_MAX_LOCAL_ARTIFACT_BYTES {
                return Err("附件超过分享体积上限。".to_owned());
            }
            let encoded = response["dataBase64"]
                .as_str()
                .ok_or_else(|| "读取附件失败：响应缺少 dataBase64。".to_owned())?;
            let chunk = STANDARD
                .decode(encoded)
                .map_err(|error| format!("读取附件失败：无效的 base64（{error}）。"))?;
            data.extend_from_slice(&chunk);
            if data.len() as u64 > SHARE_MAX_LOCAL_ARTIFACT_BYTES {
                return Err("附件超过分享体积上限。".to_owned());
            }
            match response.get("nextOffset").and_then(Value::as_u64) {
                Some(next) if next > offset && !chunk.is_empty() => {
                    if total_bytes > 0 && next >= total_bytes {
                        break;
                    }
                    offset = next;
                }
                _ => break,
            }
        }
        if total_bytes > 0 && data.len() as u64 != total_bytes {
            return Err("附件读取不完整。".to_owned());
        }
        if data.is_empty() {
            return Err("附件内容为空。".to_owned());
        }
        Ok(data)
    }

    fn read_artifact(&mut self, row: &Value) -> Result<Vec<u8>, String> {
        let reference = row["ref"]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "会话产物缺少本地路径引用。".to_owned())?;
        if reference.contains("://") {
            return Err("会话产物只能从工作区本地路径读取。".to_owned());
        }
        let root = std::fs::canonicalize(&self.workspace)
            .map_err(|error| format!("读取工作区失败：{error}"))?;
        let requested = if Path::new(reference).is_absolute() {
            PathBuf::from(reference)
        } else {
            self.workspace.join(reference)
        };
        let target = std::fs::canonicalize(&requested)
            .map_err(|error| format!("读取会话产物失败：{error}"))?;
        if !target.starts_with(&root) {
            return Err("会话产物不在当前工作区内。".to_owned());
        }
        let metadata =
            std::fs::metadata(&target).map_err(|error| format!("读取会话产物失败：{error}"))?;
        if !metadata.is_file() {
            return Err("会话产物不是可读文件。".to_owned());
        }
        if metadata.len() > SHARE_MAX_LOCAL_ARTIFACT_BYTES {
            return Err("会话产物超过分享体积上限。".to_owned());
        }
        std::fs::read(&target).map_err(|error| format!("读取会话产物失败：{error}"))
    }
}

/// 从分享面板输入（裸分享码或链接）提取分享码。
pub(crate) fn extract_share_code(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if let Some(rest) = trimmed.strip_prefix("nibi://") {
        let (_, query) = rest.split_once('?')?;
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix("code=").map(percent_decode))?
    } else if let Some((_, rest)) = trimmed.split_once("://") {
        let (path, _) = rest.split_once('?').unwrap_or((rest, ""));
        let path = path.split('#').next().unwrap_or(path);
        let path = path.trim_end_matches('/');
        let marker = "/share/";
        let code = path
            .rfind(marker)
            .map(|index| &path[index + marker.len()..])
            .unwrap_or("");
        if code.is_empty() {
            return None;
        }
        percent_decode(code)
    } else {
        trimmed.to_owned()
    };
    let candidate = candidate.trim().to_owned();
    valid_share_code(&candidate).then_some(candidate)
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
            if let Some(byte) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn format_share_error(error: &ShareError) -> String {
    if let Some(code) = error.code {
        format!("{}（{}，code {code}）", error.message, error.kind)
    } else if let Some(status) = error.status {
        format!("{}（{}，HTTP {status}）", error.message, error.kind)
    } else {
        format!("{}（{}）", error.message, error.kind)
    }
}

fn truncate_label(text: &str, max_chars: usize) -> String {
    let cleaned: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.chars().count() <= max_chars {
        cleaned
    } else {
        let mut short: String = cleaned.chars().take(max_chars).collect();
        short.push('…');
        short
    }
}

impl NibiDesktopApp {
    /// 打开分享面板：只列已完成轮次，默认选中最近一轮；标题默认当前会话标题。
    pub(in crate::app) fn open_share_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft_mode || self.selected_session.is_none() {
            self.status_notice = Some("请先打开一个会话再分享。".to_owned());
            cx.notify();
            return;
        }
        let rows: Vec<Value> = self.conversation_state.rows.values().cloned().collect();
        let turn_ids = available_product_turns(&rows);
        let mut choices: Vec<ShareTurnChoice> = Vec::new();
        for (index, turn_id) in turn_ids.iter().enumerate() {
            let mut label = format!("第 {} 轮", index + 1);
            if let Some(ended) = rows
                .iter()
                .find(|row| {
                    row["kind"].as_str() == Some("turnHeader")
                        && row["productTurnId"].as_str() == Some(turn_id.as_str())
                })
                .and_then(|row| row["endedAt"].as_str())
                .filter(|value| !value.is_empty())
            {
                label.push_str(&format!(" · {ended}"));
            }
            if let Some(text) = rows
                .iter()
                .find(|row| {
                    row["kind"].as_str() == Some("userInput")
                        && row["productTurnId"].as_str() == Some(turn_id.as_str())
                })
                .and_then(|row| row["text"].as_str())
                .filter(|text| !text.trim().is_empty())
            {
                label.push_str(&format!(" · {}", truncate_label(text, 32)));
            }
            choices.push(ShareTurnChoice {
                id: turn_id.clone(),
                label,
            });
        }
        self.share_selected_turns.clear();
        if let Some(last) = choices.last() {
            self.share_selected_turns.insert(last.id.clone());
        }
        self.share_turns = choices;
        self.share_access_mode = AccessMode::Private;
        self.share_busy = false;
        self.share_phase = None;
        self.share_error = None;
        self.share_notice = None;
        self.share_result = None;
        self.share_capabilities = None;
        self.share_import_error = None;
        self.share_import_notice = None;
        let title = if !self.conversation_state.title.trim().is_empty() {
            self.conversation_state.title.clone()
        } else {
            self.selected_session
                .as_ref()
                .and_then(|id| self.sessions.iter().find(|session| &session.id == id))
                .map(|session| session.title.clone())
                .unwrap_or_default()
        };
        self.share_title_input
            .update(cx, |state, cx| state.set_value(title, window, cx));
        self.share_panel_open = true;
        if self.share_turns.is_empty() {
            self.share_error = Some("当前会话没有已完成的轮次可用于分享。".to_owned());
        }
        cx.notify();
    }

    pub(in crate::app) fn close_share_panel(&mut self, cx: &mut Context<Self>) {
        if self.share_busy || self.share_import_busy {
            return;
        }
        self.share_panel_open = false;
        cx.notify();
    }

    pub(in crate::app) fn toggle_share_turn(&mut self, turn_id: String, cx: &mut Context<Self>) {
        if self.share_busy {
            return;
        }
        if !self.share_selected_turns.remove(&turn_id) {
            self.share_selected_turns.insert(turn_id);
        }
        self.share_error = None;
        cx.notify();
    }

    pub(in crate::app) fn cycle_share_access_mode(&mut self, cx: &mut Context<Self>) {
        if self.share_busy {
            return;
        }
        let allowed: Vec<AccessMode> = self
            .share_capabilities
            .as_ref()
            .map(|capabilities| capabilities.access_modes.clone())
            .filter(|modes| !modes.is_empty())
            .unwrap_or_else(|| AccessMode::ALL.to_vec());
        let current = allowed
            .iter()
            .position(|mode| *mode == self.share_access_mode)
            .unwrap_or(0);
        if let Some(next) = allowed.get((current + 1) % allowed.len()) {
            self.share_access_mode = *next;
        }
        cx.notify();
    }

    /// 本地独立单文件导出（HTML / Markdown）：开源版默认分享路径，零账号、零远端请求。
    pub(in crate::app) fn export_current_share_local(
        &mut self,
        format: LocalExportFormat,
        cx: &mut Context<Self>,
    ) {
        if self.share_busy {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.share_error = Some("Rust 内核未连接，无法读取会话内容。".to_owned());
            cx.notify();
            return;
        };
        let Some(session_id) = self.selected_session.clone() else {
            self.share_error = Some("请先打开一个会话再导出。".to_owned());
            cx.notify();
            return;
        };
        if self.share_selected_turns.is_empty() {
            self.share_error = Some("至少选择一个已完成的轮次。".to_owned());
            cx.notify();
            return;
        }
        let rows: Vec<Value> = self.conversation_state.rows.values().cloned().collect();
        let selected_turns: Vec<String> = self.share_selected_turns.iter().cloned().collect();
        let title = {
            let typed = self.share_title_input.read(cx).value().trim().to_owned();
            if typed.is_empty() {
                self.conversation_state.title.trim().to_owned()
            } else {
                typed
            }
        };
        let title = if title.is_empty() {
            "NIBI Conversation".to_owned()
        } else {
            title
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        self.share_busy = true;
        self.share_phase = Some("正在生成脱敏投影并写入本地文件…".to_owned());
        self.share_error = None;
        self.share_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let limits = SharePublishLimits::default();
                    let mut reader = KernelShareReader {
                        client,
                        session_id,
                        workspace: workspace.clone(),
                    };
                    let projection =
                        build_public_projection(&rows, &selected_turns, &mut reader, &limits)
                            .map_err(|error| format_share_error(&error))?;
                    let content = match format {
                        LocalExportFormat::Html => export_projection_html(&title, &projection),
                        LocalExportFormat::Markdown => {
                            export_projection_markdown(&title, &projection)
                        }
                    };
                    write_local_share_export(&workspace, &title, format, &content)
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.kernel_generation != generation {
                    return;
                }
                app.share_busy = false;
                app.share_phase = None;
                match result {
                    Ok(path) => {
                        let path_text = path.display().to_string();
                        cx.write_to_clipboard(ClipboardItem::new_string(path_text.clone()));
                        app.share_error = None;
                        app.share_notice = Some(format!("已导出到本地并复制路径：{path_text}"));
                    }
                    Err(error) => {
                        app.share_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn open_local_share_exports_dir(&mut self, cx: &mut Context<Self>) {
        let dir = self.workspace.join("nibi-exports");
        let _ = std::fs::create_dir_all(&dir);
        if let Err(error) = crate::platform::reveal_in_file_manager(&dir) {
            self.share_error = Some(format!("打开导出目录失败：{error}"));
        } else {
            self.share_error = None;
        }
        cx.notify();
    }

    pub(in crate::app) fn publish_current_share(&mut self, cx: &mut Context<Self>) {
        if self.share_busy {
            return;
        }
        let api_origin = resolve_share_api_origin();
        if api_origin.is_empty() {
            self.share_error = Some(
                "未配置自建在线分享服务，请使用「导出独立 HTML / Markdown」，或配置 NIBI_SHARE_API_ORIGIN。".to_owned(),
            );
            cx.notify();
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.share_error = Some("Rust 内核未连接，无法读取会话内容。".to_owned());
            cx.notify();
            return;
        };
        let Some(session_id) = self.selected_session.clone() else {
            self.share_error = Some("请先打开一个会话再分享。".to_owned());
            cx.notify();
            return;
        };
        if self.share_selected_turns.is_empty() {
            self.share_error = Some("至少选择一个已完成的轮次。".to_owned());
            cx.notify();
            return;
        }
        let rows: Vec<Value> = self.conversation_state.rows.values().cloned().collect();
        let selected_turns: Vec<String> = self.share_selected_turns.iter().cloned().collect();
        let title = {
            let typed = self.share_title_input.read(cx).value().trim().to_owned();
            if typed.is_empty() {
                self.conversation_state.title.trim().to_owned()
            } else {
                typed
            }
        };
        if title.is_empty() {
            self.share_error = Some("分享标题不能为空。".to_owned());
            cx.notify();
            return;
        }
        let access_mode = self.share_access_mode;
        let workspace = self.workspace.clone();
        let token = match crate::credentials::load_credential("oauth:nibi:access_token") {
            Ok(value) => value
                .map(|value| value.trim().to_owned())
                .filter(|v| !v.is_empty()),
            Err(error) => {
                self.share_error = Some(format!("读取登录凭据失败：{error}"));
                cx.notify();
                return;
            }
        };
        let Some(token) = token else {
            self.share_error = Some("需要登录 NIBI 账号后才能发布分享。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.share_busy = true;
        self.share_phase = Some("正在预检会话快照并生成公开投影…".to_owned());
        self.share_error = None;
        self.share_notice = None;
        self.share_result = None;
        let (phase_tx, phase_rx) = smol::channel::unbounded::<String>();
        cx.spawn(async move |this, cx| {
            while let Ok(phase) = phase_rx.recv().await {
                let Some(entity) = this.upgrade() else {
                    break;
                };
                entity.update(cx, |app, cx| {
                    if app.kernel_generation == generation && app.share_busy {
                        app.share_phase = Some(phase);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let transport = CurlTransport;
                    let api = ShareApi::new(&transport, api_origin, Some(token));
                    let _ = phase_tx.try_send("正在读取分享能力…".to_owned());
                    let capabilities = api.capabilities().map_err(|error| {
                        format!("读取分享能力失败：{}", format_share_error(&error))
                    })?;
                    let limits = SharePublishLimits::from(&capabilities);
                    let mut reader = KernelShareReader {
                        client,
                        session_id,
                        workspace,
                    };
                    let _ = phase_tx.try_send("正在预检并生成公开投影…".to_owned());
                    let projection =
                        build_public_projection(&rows, &selected_turns, &mut reader, &limits)
                            .map_err(|error| format_share_error(&error))?;
                    let record = publish_projection_with_progress(
                        &api,
                        &title,
                        access_mode,
                        &projection,
                        &limits,
                        crate::share::now_ms(),
                        &mut |stage| {
                            let _ = phase_tx.try_send(stage.to_owned());
                        },
                    )
                    .map_err(|error| format_share_error(&error))?;
                    Ok::<(ShareRecord, crate::share::ShareCapabilities, Vec<String>), String>((
                        record,
                        capabilities,
                        projection.warnings,
                    ))
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.kernel_generation != generation {
                    return;
                }
                app.share_busy = false;
                app.share_phase = None;
                match result {
                    Ok((record, capabilities, warnings)) => {
                        app.share_capabilities = Some(capabilities);
                        app.share_result = Some(record);
                        app.share_error = None;
                        app.share_notice = Some(if warnings.is_empty() {
                            "分享已发布。".to_owned()
                        } else {
                            format!("分享已发布（{} 条提示）。", warnings.len())
                        });
                    }
                    Err(error) => {
                        app.share_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn publish_share_from_input(&mut self, cx: &mut Context<Self>) {
        self.publish_current_share(cx);
    }

    pub(in crate::app) fn import_share_from_input(&mut self, cx: &mut Context<Self>) {
        let raw = self.share_import_code_input.read(cx).value();
        match extract_share_code(&raw) {
            Some(code) => self.start_share_import(code, cx),
            None => {
                self.share_import_error = Some("请输入有效的分享码或分享链接。".to_owned());
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn start_share_import(&mut self, code: String, cx: &mut Context<Self>) {
        if self.share_import_busy {
            return;
        }
        let api_origin = resolve_share_api_origin();
        if api_origin.is_empty() {
            self.share_import_error = Some(
                "未配置自建在线分享服务（NIBI_SHARE_API_ORIGIN），无法通过分享码拉取远端会话。"
                    .to_owned(),
            );
            cx.notify();
            return;
        }
        let share_web_origin = resolve_share_web_origin();
        let Some(client) = self.kernel.clone() else {
            self.share_import_error = Some("Rust 内核未连接，无法导入分享。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let zh = self.locale == crate::i18n::Locale::ZhCn;
        let token = match crate::credentials::load_credential("oauth:nibi:access_token") {
            Ok(value) => value,
            Err(error) => {
                self.share_import_error = Some(format!("读取登录凭据失败：{error}"));
                cx.notify();
                return;
            }
        };
        let generation = self.kernel_generation;
        self.share_import_busy = true;
        self.share_import_error = None;
        self.share_import_notice = Some(format!("正在导入分享 {code}…"));
        let workspace_display = workspace.to_string_lossy().into_owned();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let transport = CurlTransport;
                    let api = ShareApi::new(&transport, api_origin, token);
                    let request_id = format!("nibi-desktop-gpui-{}", crate::share::now_ms());
                    let staged = stage_share_import(
                        &api,
                        &code,
                        &workspace,
                        &request_id,
                        &share_web_origin,
                    )
                    .map_err(|error| format!("拉取分享失败：{}", format_share_error(&error)))?;
                    let params = staged.import_create_params(&workspace_display, "", zh);
                    let outcome = (|| -> Result<(String, String, String, usize), String> {
                        let result = client
                            .request_with_timeout(
                                "session/create",
                                params,
                                Duration::from_secs(60),
                            )
                            .map_err(|error| format!("创建导入会话失败：{error}"))?;
                        let session_id = result["session"]["sessionId"]
                            .as_str()
                            .map(str::trim)
                            .filter(|id| !id.is_empty())
                            .ok_or_else(|| "内核响应缺少 sessionId".to_owned())?
                            .to_owned();
                        complete_share_import(&workspace, &staged, &session_id)
                            .map_err(|error| format!("写入分享导入记录失败：{error}"))?;
                        let title = result["session"]["title"]
                            .as_str()
                            .map(str::trim)
                            .filter(|title| !title.is_empty())
                            .map(str::to_owned)
                            .unwrap_or_else(|| {
                                if zh {
                                    format!("来自分享：{}", staged.title)
                                } else {
                                    format!("From Share: {}", staged.title)
                                }
                            });
                        Ok((
                            session_id,
                            title,
                            staged.share_id.clone(),
                            staged.unsupported_row_count,
                        ))
                    })();
                    if outcome.is_err() {
                        cleanup_failed_import(&staged);
                    }
                    outcome
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.share_import_busy = false;
                    match result {
                        Ok((session_id, title, share_id, unsupported_rows)) => {
                            app.share_import_error = None;
                            app.share_import_notice = Some(format!("已导入分享会话：{title}"));
                            app.share_panel_open = false;
                            let entry_absent =
                                !app.sessions.iter().any(|session| session.id == session_id);
                            if entry_absent {
                                app.sessions.insert(
                                    0,
                                    SessionSummary {
                                        id: session_id.clone(),
                                        title: title.clone(),
                                        phase: "idle".to_owned(),
                                        pending_kind: None,
                                        pending_tool: None,
                                        has_background_work: false,
                                        last_activity_at: now_millis(),
                                    },
                                );
                                app.sync_task_index();
                            }
                            app.activate_session(session_id, cx);
                            app.status_notice = Some(if unsupported_rows > 0 {
                                format!(
                                    "已导入分享会话（{share_id}；{unsupported_rows} 行未知内容已忽略）。"
                                )
                            } else {
                                format!("已导入分享会话（{share_id}），发送首条消息时附加共享上下文。")
                            });
                        }
                        Err(error) => {
                            app.share_import_error = Some(error.clone());
                            app.share_import_notice = None;
                            app.share_panel_open = true;
                            app.status_notice = Some(format!("导入分享失败：{error}"));
                        }
                    }
                    cx.notify();
                    if !app.share_import_busy && !app.pending_share_imports.is_empty() {
                        app.consume_pending_share_imports(cx);
                    }
                });
        })
        .detach();
        cx.notify();
    }

    /// 消费深链暂存的分享导入码（一次导入一条，失败保留错误在分享面板可见）。
    pub(in crate::app) fn consume_pending_share_imports(&mut self, cx: &mut Context<Self>) {
        if self.share_import_busy || self.pending_share_imports.is_empty() {
            return;
        }
        // 内核尚未就绪时保留队列，等待 handle_sessions_loaded 再消费。
        if self.kernel.is_none() {
            return;
        }
        let code = self.pending_share_imports.remove(0);
        self.start_share_import(code, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::extract_share_code;

    #[test]
    fn extracts_share_code_from_links_and_deep_links() {
        assert_eq!(extract_share_code("Ab_1-2.~").as_deref(), Some("Ab_1-2.~"));
        assert_eq!(
            extract_share_code("https://share.example.com/cn/share/Ab_1-2?x=1").as_deref(),
            Some("Ab_1-2")
        );
        assert_eq!(
            extract_share_code("https://share.example.com/share/code%5F1#frag").as_deref(),
            Some("code_1")
        );
        assert_eq!(
            extract_share_code("nibi://share/import?code=code_2").as_deref(),
            Some("code_2")
        );
        assert_eq!(extract_share_code("bad/code"), None);
        assert_eq!(extract_share_code(""), None);
        assert_eq!(extract_share_code("https://example.com/other/abc"), None);
    }
}
