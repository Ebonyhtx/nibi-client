//! 任务通知编排（W2-01）：终态进展、阻塞交互、去重、声音路由与聚焦抑制。
//!
//! 事实源仍是 `sessions-index` 与 conversation snapshot；这里只把已观察边沿翻译为
//! 展示意图。去重窗口 3 秒、最多保留 100 个活动通知；系统通知在任意应用窗口聚焦时
//! 抑制，但声音照播；通知总开关关闭时两者都不发生。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::i18n::{Locale, format, t};

pub const TASK_NOTIFICATION_DEDUPE_WINDOW: Duration = Duration::from_millis(3000);
pub const MAX_ACTIVE_TASK_NOTIFICATIONS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaskNotificationStatus {
    Completed,
    Failed,
    PermissionRequest,
    ElicitationRequest,
    #[allow(dead_code, reason = "反馈更新通知状态保留在模型里，当前无发送方")]
    FeedbackUpdate,
}

impl TaskNotificationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::PermissionRequest => "permission_request",
            Self::ElicitationRequest => "elicitation_request",
            Self::FeedbackUpdate => "feedback_update",
        }
    }

    pub fn sound(self) -> Option<NotificationSound> {
        match self {
            Self::Completed => Some(NotificationSound::Chirp),
            Self::PermissionRequest | Self::ElicitationRequest => {
                Some(NotificationSound::ConfirmChime)
            }
            Self::Failed => Some(NotificationSound::ErrorFeather),
            Self::FeedbackUpdate => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NotificationSound {
    Chirp,
    ConfirmChime,
    ErrorFeather,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskNotification {
    pub task_id: String,
    pub status: TaskNotificationStatus,
    pub request_id: Option<String>,
    pub title: String,
    pub body: String,
}

impl TaskNotification {
    pub fn has_localized_copy(&self) -> bool {
        !self.title.trim().is_empty() && !self.body.trim().is_empty()
    }
}

fn task_title_body(title: &str, fallback_key: &'static str, locale: Locale) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        t(locale, fallback_key).to_owned()
    } else {
        format(locale, "notification.taskWithTitle", &[("title", trimmed)])
    }
}

fn terminal_status_for_phase(phase: &str) -> Option<TaskNotificationStatus> {
    match phase {
        "completedSuccess" | "completedInterrupted" => Some(TaskNotificationStatus::Completed),
        "error" => Some(TaskNotificationStatus::Failed),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPhaseSnapshot {
    pub session_id: String,
    pub title: String,
    pub phase: String,
}

/// 终态通知：只对已有基线的会话，在终态状态变化时产出（首次 live 快照只建立基线）。
pub fn collect_terminal_notifications(
    previous_by_session: &BTreeMap<String, SessionPhaseSnapshot>,
    sessions: &[SessionPhaseSnapshot],
    locale: Locale,
) -> Vec<TaskNotification> {
    let mut payloads = Vec::new();
    for session in sessions {
        let Some(status) = terminal_status_for_phase(&session.phase) else {
            continue;
        };
        let Some(previous) = previous_by_session.get(&session.session_id) else {
            continue;
        };
        let previous_status = terminal_status_for_phase(&previous.phase);
        if previous_status == Some(status) {
            continue;
        }
        let (title, body) = match status {
            TaskNotificationStatus::Completed => (
                t(locale, "notification.completed").to_owned(),
                task_title_body(&session.title, "notification.completedBody", locale),
            ),
            TaskNotificationStatus::Failed => (
                t(locale, "notification.error").to_owned(),
                task_title_body(&session.title, "notification.error", locale),
            ),
            _ => continue,
        };
        payloads.push(TaskNotification {
            task_id: session.session_id.clone(),
            status,
            request_id: None,
            title,
            body,
        });
    }
    payloads
}

fn plain_payload(interaction: &Value) -> Option<&Value> {
    interaction
        .get("payload")
        .filter(|value| value.is_object())
        .or(Some(interaction))
        .filter(|value| value.is_object())
}

fn interaction_kind<'a>(interaction: &'a Value, payload: &'a Value) -> Option<&'a str> {
    payload
        .get("kind")
        .and_then(Value::as_str)
        .or_else(|| interaction.get("kind").and_then(Value::as_str))
}

fn is_plan_approval_interaction(payload: &Value) -> bool {
    if payload.get("toolName").and_then(Value::as_str) == Some("ExitPlanMode") {
        return true;
    }
    let Some(schema) = payload.get("schema").filter(|schema| schema.is_object()) else {
        return false;
    };
    schema.get("interaction").and_then(Value::as_str) == Some("plan_approval")
        || schema.get("toolName").and_then(Value::as_str) == Some("ExitPlanMode")
}

fn pending_interaction_payload(
    session_id: &str,
    session_title: &str,
    interaction: &Value,
    locale: Locale,
) -> Option<TaskNotification> {
    let payload = plain_payload(interaction)?;
    let request_id = interaction
        .get("interactionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)?;
    match interaction_kind(interaction, payload) {
        Some("workspaceHookReview") => None,
        Some("permission") => {
            let summary = payload
                .get("summary")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            let body = summary.unwrap_or_else(|| {
                task_title_body(session_title, "notification.permissionRequired", locale)
            });
            Some(TaskNotification {
                task_id: session_id.to_owned(),
                status: TaskNotificationStatus::PermissionRequest,
                request_id: Some(request_id),
                title: t(locale, "notification.permissionRequired").to_owned(),
                body,
            })
        }
        _ if is_plan_approval_interaction(payload) => Some(TaskNotification {
            task_id: session_id.to_owned(),
            status: TaskNotificationStatus::ElicitationRequest,
            request_id: Some(request_id),
            title: t(locale, "notification.planApprovalRequired").to_owned(),
            body: t(locale, "notification.planApprovalBody").to_owned(),
        }),
        _ => {
            let prompt = payload
                .get("prompt")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            let body = prompt.unwrap_or_else(|| {
                task_title_body(session_title, "notification.inputRequired", locale)
            });
            Some(TaskNotification {
                task_id: session_id.to_owned(),
                status: TaskNotificationStatus::ElicitationRequest,
                request_id: Some(request_id),
                title: t(locale, "notification.inputRequired").to_owned(),
                body,
            })
        }
    }
}

#[derive(Debug, Default)]
pub struct PendingInteractionTracker {
    session_id: Option<String>,
    seen_request_ids: HashSet<String>,
}

impl PendingInteractionTracker {
    pub fn reset(&mut self) {
        self.session_id = None;
        self.seen_request_ids.clear();
    }

    /// 首个快照只建立基线；同一会话后续新增 interactionId 才产出通知。
    pub fn collect_new(
        &mut self,
        session_id: &str,
        session_title: &str,
        pending_interactions: &[Value],
        locale: Locale,
    ) -> Vec<TaskNotification> {
        let current_ids: Vec<String> = pending_interactions
            .iter()
            .filter_map(|interaction| {
                interaction
                    .get("interactionId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
            })
            .collect();
        if self.session_id.as_deref() != Some(session_id) {
            self.session_id = Some(session_id.to_owned());
            self.seen_request_ids = current_ids.into_iter().collect();
            return Vec::new();
        }
        let payloads: Vec<TaskNotification> = pending_interactions
            .iter()
            .filter(|interaction| {
                let Some(request_id) = interaction.get("interactionId").and_then(Value::as_str)
                else {
                    return false;
                };
                !self.seen_request_ids.contains(request_id.trim())
            })
            .filter_map(|interaction| {
                pending_interaction_payload(session_id, session_title, interaction, locale)
            })
            .collect();
        self.seen_request_ids.extend(current_ids);
        payloads
    }
}

#[derive(Debug, Default)]
pub struct NotificationDeduper {
    recent: HashMap<String, Instant>,
}

impl NotificationDeduper {
    pub fn should_suppress(
        &mut self,
        task_id: &str,
        status: TaskNotificationStatus,
        request_id: Option<&str>,
        now: Instant,
    ) -> bool {
        let window = TASK_NOTIFICATION_DEDUPE_WINDOW;
        self.recent
            .retain(|_, timestamp| now.saturating_duration_since(*timestamp) <= window);
        let dedupe_target = if matches!(
            status,
            TaskNotificationStatus::PermissionRequest | TaskNotificationStatus::ElicitationRequest
        ) {
            request_id
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(task_id)
        } else {
            task_id
        };
        let key = format!("{}:{dedupe_target}", status.as_str());
        if let Some(timestamp) = self.recent.get(&key)
            && now.saturating_duration_since(*timestamp) < window
        {
            return true;
        }
        self.recent.insert(key, now);
        false
    }

    pub fn clear(&mut self) {
        self.recent.clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotificationPreferences {
    pub enabled: bool,
    pub sound_enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotificationDispatch {
    pub play_sound: Option<NotificationSound>,
    pub show_system_notification: bool,
}

/// 展示判定：总开关关闭 → 全部不发；声音子开关独立；窗口聚焦抑制系统通知但不抑制声音。
pub fn resolve_dispatch(
    preferences: NotificationPreferences,
    status: TaskNotificationStatus,
    any_app_window_focused: bool,
) -> NotificationDispatch {
    if !preferences.enabled {
        return NotificationDispatch {
            play_sound: None,
            show_system_notification: false,
        };
    }
    NotificationDispatch {
        play_sound: preferences.sound_enabled.then(|| status.sound()).flatten(),
        show_system_notification: !any_app_window_focused,
    }
}

/// 非阻塞播放系统提示音（不引入音频解码依赖）：
/// Windows 用 `MessageBeep`，macOS 用 `afplay` 系统音，Linux 尝试 `canberra-gtk-play`。
pub fn play_notification_sound(sound: NotificationSound) {
    #[cfg(windows)]
    {
        use windows::Win32::System::Diagnostics::Debug::MessageBeep;
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONASTERISK, MB_ICONHAND, MB_OK};
        let beep_type = match sound {
            NotificationSound::Chirp => MB_OK,
            NotificationSound::ConfirmChime => MB_ICONASTERISK,
            NotificationSound::ErrorFeather => MB_ICONHAND,
        };
        // SAFETY: MessageBeep 无指针参数，失败只返回 false，不影响通知主链路。
        let _ = unsafe { MessageBeep(beep_type) };
    }
    #[cfg(target_os = "macos")]
    {
        let name = match sound {
            NotificationSound::Chirp => "Glass",
            NotificationSound::ConfirmChime => "Ping",
            NotificationSound::ErrorFeather => "Basso",
        };
        let _ = std::process::Command::new("afplay")
            .arg(format!("/System/Library/Sounds/{name}.aiff"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let event_id = match sound {
            NotificationSound::Chirp => "complete",
            NotificationSound::ConfirmChime => "message",
            NotificationSound::ErrorFeather => "dialog-error",
        };
        let _ = std::process::Command::new("canberra-gtk-play")
            .arg("-i")
            .arg(event_id)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    #[cfg(not(any(windows, target_os = "macos", all(unix, not(target_os = "macos")))))]
    {
        let _ = sound;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot(id: &str, title: &str, phase: &str) -> SessionPhaseSnapshot {
        SessionPhaseSnapshot {
            session_id: id.to_owned(),
            title: title.to_owned(),
            phase: phase.to_owned(),
        }
    }

    #[test]
    fn terminal_notifications_only_fire_on_changed_terminal_status() {
        let mut previous = BTreeMap::new();
        previous.insert("a".to_owned(), snapshot("a", "修复登录", "running"));
        previous.insert("b".to_owned(), snapshot("b", "", "completedSuccess"));
        previous.insert("c".to_owned(), snapshot("c", "旧任务", "running"));
        let sessions = vec![
            snapshot("a", "修复登录", "completedSuccess"),
            snapshot("b", "已完成", "completedSuccess"),
            snapshot("c", "旧任务", "error"),
            snapshot("d", "新会话", "completedSuccess"),
        ];
        let payloads = collect_terminal_notifications(&previous, &sessions, Locale::ZhCn);
        assert_eq!(payloads.len(), 2);
        assert_eq!(payloads[0].task_id, "a");
        assert_eq!(payloads[0].status, TaskNotificationStatus::Completed);
        assert_eq!(payloads[0].title, "任务已完成");
        assert_eq!(payloads[0].body, "任务：修复登录");
        assert_eq!(payloads[1].task_id, "c");
        assert_eq!(payloads[1].status, TaskNotificationStatus::Failed);
        assert_eq!(payloads[1].title, "任务出错");
        assert_eq!(payloads[1].body, "任务：旧任务");

        let interrupted = collect_terminal_notifications(
            &previous,
            &[snapshot("a", "修复登录", "completedInterrupted")],
            Locale::EnUs,
        );
        assert_eq!(interrupted.len(), 1);
        assert_eq!(interrupted[0].status, TaskNotificationStatus::Completed);
        assert_eq!(interrupted[0].title, "Task completed");
        assert_eq!(interrupted[0].body, "Task: 修复登录");
    }

    #[test]
    fn pending_interactions_baseline_then_new_ids_only() {
        let mut tracker = PendingInteractionTracker::default();
        let initial = vec![json!({
            "interactionId": "req_1",
            "payload": {"kind": "permission", "summary": "允许运行命令"}
        })];
        assert!(
            tracker
                .collect_new("s1", "任务", &initial, Locale::ZhCn)
                .is_empty()
        );

        let next = vec![
            json!({
                "interactionId": "req_1",
                "payload": {"kind": "permission", "summary": "允许运行命令"}
            }),
            json!({
                "interactionId": "req_2",
                "kind": "userInput",
                "payload": {"kind": "userInput", "prompt": "  请选择方案  "}
            }),
            json!({
                "interactionId": "req_3",
                "payload": {"kind": "workspaceHookReview"}
            }),
        ];
        let payloads = tracker.collect_new("s1", "任务", &next, Locale::ZhCn);
        assert_eq!(payloads.len(), 1);
        assert_eq!(
            payloads[0].status,
            TaskNotificationStatus::ElicitationRequest
        );
        assert_eq!(payloads[0].request_id.as_deref(), Some("req_2"));
        assert_eq!(payloads[0].title, "需要你的回复");
        assert_eq!(payloads[0].body, "请选择方案");

        // 重复 pending 不重复通知
        assert!(
            tracker
                .collect_new("s1", "任务", &next, Locale::ZhCn)
                .is_empty()
        );

        // 切换会话重建基线
        assert!(
            tracker
                .collect_new("s2", "另一任务", &next, Locale::ZhCn)
                .is_empty()
        );
        let new_plan = vec![json!({
            "interactionId": "req_4",
            "payload": {"kind": "userInput", "toolName": "ExitPlanMode"}
        })];
        let plan = tracker.collect_new("s2", "另一任务", &new_plan, Locale::ZhCn);
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].title, "计划等待确认");
        assert_eq!(plan[0].body, "请确认计划后继续执行");
    }

    #[test]
    fn permission_and_plan_approval_copy_and_fallbacks() {
        let mut tracker = PendingInteractionTracker::default();
        tracker.collect_new("s1", "", &[], Locale::EnUs);
        let payloads = tracker.collect_new(
            "s1",
            "Task A",
            &[
                json!({"interactionId": "p1", "kind": "permission", "payload": {"kind": "permission"}}),
                json!({"interactionId": "p2", "payload": {"kind": "userInput", "prompt": ""}}),
                json!({"interactionId": "p3", "payload": {"kind": "userInput", "schema": {"interaction": "plan_approval"}}}),
            ],
            Locale::EnUs,
        );
        assert_eq!(payloads.len(), 3);
        assert_eq!(
            payloads[0].status,
            TaskNotificationStatus::PermissionRequest
        );
        assert_eq!(payloads[0].body, "Task: Task A");
        assert_eq!(payloads[1].body, "Task: Task A");
        assert_eq!(payloads[2].title, "Plan awaiting approval");
        assert_eq!(payloads[2].body, "Review the plan to continue.");
    }

    #[test]
    fn deduplicates_within_three_seconds_and_scopes_requests() {
        let mut deduper = NotificationDeduper::default();
        let start = Instant::now();
        assert!(!deduper.should_suppress("task", TaskNotificationStatus::Completed, None, start));
        assert!(deduper.should_suppress(
            "task",
            TaskNotificationStatus::Completed,
            None,
            start + Duration::from_millis(1500)
        ));
        assert!(!deduper.should_suppress(
            "task",
            TaskNotificationStatus::Completed,
            None,
            start + Duration::from_millis(3001)
        ));
        assert!(!deduper.should_suppress(
            "task",
            TaskNotificationStatus::PermissionRequest,
            Some("req_a"),
            start
        ));
        assert!(!deduper.should_suppress(
            "task",
            TaskNotificationStatus::PermissionRequest,
            Some("req_b"),
            start
        ));
        assert!(deduper.should_suppress(
            "task",
            TaskNotificationStatus::PermissionRequest,
            Some("req_a"),
            start + Duration::from_millis(100)
        ));
    }

    #[test]
    fn dispatch_respects_preferences_and_focus_suppression() {
        let prefs = NotificationPreferences {
            enabled: true,
            sound_enabled: true,
        };
        assert_eq!(
            resolve_dispatch(prefs, TaskNotificationStatus::Completed, false),
            NotificationDispatch {
                play_sound: Some(NotificationSound::Chirp),
                show_system_notification: true,
            }
        );
        assert_eq!(
            resolve_dispatch(prefs, TaskNotificationStatus::Failed, true),
            NotificationDispatch {
                play_sound: Some(NotificationSound::ErrorFeather),
                show_system_notification: false,
            }
        );
        assert_eq!(
            resolve_dispatch(
                NotificationPreferences {
                    enabled: true,
                    sound_enabled: false,
                },
                TaskNotificationStatus::PermissionRequest,
                false
            ),
            NotificationDispatch {
                play_sound: None,
                show_system_notification: true,
            }
        );
        assert_eq!(
            resolve_dispatch(
                NotificationPreferences {
                    enabled: false,
                    sound_enabled: true,
                },
                TaskNotificationStatus::Completed,
                false
            ),
            NotificationDispatch {
                play_sound: None,
                show_system_notification: false,
            }
        );
        assert_eq!(TaskNotificationStatus::FeedbackUpdate.sound(), None);
    }

    #[test]
    fn notifications_localize_across_all_ten_locales_with_fallback() {
        for locale in Locale::ALL {
            let mut previous = BTreeMap::new();
            previous.insert("t1".to_owned(), snapshot("t1", "Build", "running"));
            previous.insert("t2".to_owned(), snapshot("t2", "", "running"));
            let terminal = collect_terminal_notifications(
                &previous,
                &[
                    snapshot("t1", "Build", "completedSuccess"),
                    snapshot("t2", "", "error"),
                ],
                locale,
            );
            assert_eq!(terminal.len(), 2);
            for payload in &terminal {
                assert!(
                    payload.has_localized_copy(),
                    "{locale:?} empty terminal notification"
                );
                assert!(
                    !payload.title.starts_with("notification.")
                        && !payload.body.starts_with("notification."),
                    "{locale:?} leaked notification key: {payload:?}"
                );
            }

            let mut tracker = PendingInteractionTracker::default();
            tracker.collect_new("s1", "Build", &[], locale);
            let pending = tracker.collect_new(
                "s1",
                "Build",
                &[
                    json!({"interactionId": "i1", "kind": "permission", "payload": {"kind": "permission"}}),
                    json!({"interactionId": "i2", "payload": {"kind": "userInput", "prompt": ""}}),
                    json!({"interactionId": "i3", "payload": {"kind": "userInput", "toolName": "ExitPlanMode"}}),
                ],
                locale,
            );
            assert_eq!(pending.len(), 3);
            for payload in &pending {
                assert!(
                    payload.has_localized_copy(),
                    "{locale:?} empty pending notification"
                );
                assert!(
                    !payload.title.starts_with("notification.")
                        && !payload.body.starts_with("notification."),
                    "{locale:?} leaked pending notification key: {payload:?}"
                );
            }
        }

        let mut prev = BTreeMap::new();
        prev.insert("j1".to_owned(), snapshot("j1", "Demo", "running"));
        let ja = collect_terminal_notifications(
            &prev,
            &[snapshot("j1", "Demo", "completedSuccess")],
            Locale::JaJp,
        );
        assert_eq!(ja[0].title, "タスク完了");
    }
}
