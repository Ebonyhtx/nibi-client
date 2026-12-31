//! 会话运行实例生命周期与订阅可靠性纯逻辑（W1-11）。
//!
//! - 重连水位：保留被选中会话的 `logEpoch + seq`，重连后以 `base` 续订。
//! - idle 回收：离开后的空闲会话若未在跑/无待交互/无后台工作，定时释放运行实例。
//! - 未读联动：后台完成写未读；前台完成在离开窗口/切换任务时补记，回到原任务时按精确 marker 清除。

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use crate::model::SessionSummary;
use crate::notifications::LifecycleSnapshot;

/// 与内核常驻池默认空闲阈值一致（2 分钟）；壳侧兜底释放未选中的空闲会话。
pub const SESSION_IDLE_RECLAIM_DELAY: Duration = Duration::from_secs(2 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeWatermark {
    pub session_id: String,
    pub log_epoch: String,
    pub seq: u64,
}

impl ResumeWatermark {
    pub fn from_state(session_id: Option<&str>, log_epoch: Option<&str>, seq: u64) -> Option<Self> {
        let session_id = session_id?.trim();
        let log_epoch = log_epoch?.trim();
        if session_id.is_empty() || log_epoch.is_empty() || seq == 0 {
            return None;
        }
        Some(Self {
            session_id: session_id.to_owned(),
            log_epoch: log_epoch.to_owned(),
            seq,
        })
    }

    pub fn base_for(&self, session_id: &str) -> Option<(&str, u64)> {
        (self.session_id == session_id).then_some((self.log_epoch.as_str(), self.seq))
    }
}

/// 离开的会话是否满足壳侧 idle 回收条件。运行中、待交互、有后台工作或仍是当前选中时跳过。
pub fn should_reclaim_idle_session(
    session_id: &str,
    selected_session: Option<&str>,
    draft_mode: bool,
    sessions: &[SessionSummary],
) -> bool {
    if draft_mode || selected_session == Some(session_id) {
        return false;
    }
    let Some(session) = sessions.iter().find(|session| session.id == session_id) else {
        return false;
    };
    !session.is_running()
        && session.pending_kind.is_none()
        && !session.has_background_work
        && session.phase != "draft"
}

/// 只有观察到的「非终态 → 终态」实时跃迁才算后台完成，历史快照/重复 upsert 不制造未读。
pub fn is_completion_transition(previous: Option<&SessionSummary>, next: &SessionSummary) -> bool {
    let Some(previous) = previous else {
        return false;
    };
    !previous.is_terminal_phase() && next.is_terminal_phase()
}

/// 会话运行实例是否仍可能占用资源、需要查询/释放。
pub fn lifecycle_needs_stop(snapshot: &LifecycleSnapshot) -> bool {
    snapshot.is_ready()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnreadEffect {
    MarkUnread {
        session_id: String,
        /// 用户在窗口隐藏期间仍停在该任务时，写回 marker 用于返回时精确 CAS 清除。
        clear_on_return: bool,
    },
    ClearUnread {
        session_id: String,
        expected_marker: i64,
    },
}

/// 任务未读联动状态机：不直接 IO，只产出需要写入/清除的副作用，便于单测。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SessionUnreadTracker {
    concealed: bool,
    pending_foreground: BTreeSet<String>,
    foreground_markers: BTreeMap<String, i64>,
}

impl SessionUnreadTracker {
    pub fn new(window_active: bool, window_visible: bool) -> Self {
        Self {
            concealed: !(window_active && window_visible),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub fn pending_foreground_len(&self) -> usize {
        self.pending_foreground.len()
    }

    /// 窗口激活/可见性变化：离开时补记前台完成；返回且仍停在原任务时按精确 marker 清除。
    pub fn window_state_changed(
        &mut self,
        active: bool,
        visible: bool,
        selected_session: Option<&str>,
        draft_mode: bool,
    ) -> Vec<UnreadEffect> {
        let viewing = active && visible;
        if viewing && self.concealed {
            self.concealed = false;
            let mut effects = Vec::new();
            let selected = selected_session.filter(|_| !draft_mode);
            if let Some(selected) = selected
                && let Some(marker) = self.foreground_markers.remove(selected)
            {
                effects.push(UnreadEffect::ClearUnread {
                    session_id: selected.to_owned(),
                    expected_marker: marker,
                });
            }
            // 返回时已不在原任务面前：保留其未读，但不再自动清除。
            self.foreground_markers
                .retain(|session_id, _| selected == Some(session_id.as_str()));
            return effects;
        }
        if !viewing && !self.concealed {
            self.concealed = true;
            let pending: Vec<String> = std::mem::take(&mut self.pending_foreground)
                .into_iter()
                .collect();
            return pending
                .into_iter()
                .map(|session_id| UnreadEffect::MarkUnread {
                    clear_on_return: !draft_mode && selected_session == Some(session_id.as_str()),
                    session_id,
                })
                .collect();
        }
        Vec::new()
    }

    /// 观察到的会话终态跃迁。已未读时不重复写 marker；前台查看时延后到离开/隐形补记。
    pub fn session_completed(
        &mut self,
        session_id: &str,
        selected_session: Option<&str>,
        draft_mode: bool,
        already_unread: bool,
    ) -> Vec<UnreadEffect> {
        if already_unread {
            return Vec::new();
        }
        let selected = !draft_mode && selected_session == Some(session_id);
        if !self.concealed && selected {
            self.pending_foreground.insert(session_id.to_owned());
            return Vec::new();
        }
        vec![UnreadEffect::MarkUnread {
            session_id: session_id.to_owned(),
            clear_on_return: selected,
        }]
    }

    /// 用户手动切换未读/已读：显式意图覆盖此前的自动补记与自动清除记录。
    pub fn user_toggled_unread(&mut self, session_id: &str) {
        self.pending_foreground.remove(session_id);
        self.foreground_markers.remove(session_id);
    }

    /// 用户切换到其他任务：离开前把前台完成的延时补记落成未读。
    pub fn session_left(&mut self, session_id: &str) -> Vec<UnreadEffect> {
        self.foreground_markers.remove(session_id);
        if self.pending_foreground.remove(session_id) {
            vec![UnreadEffect::MarkUnread {
                session_id: session_id.to_owned(),
                clear_on_return: false,
            }]
        } else {
            Vec::new()
        }
    }

    /// 进入任务：调用方会按任务索引清除未读；这里丢弃该任务的自动清除记录。
    pub fn session_selected(&mut self, session_id: &str) {
        self.pending_foreground.remove(session_id);
        self.foreground_markers.remove(session_id);
    }

    pub fn record_marker(&mut self, session_id: &str, marker: i64, clear_on_return: bool) {
        if clear_on_return {
            self.foreground_markers
                .insert(session_id.to_owned(), marker);
        }
    }

    pub fn remove_session(&mut self, session_id: &str) {
        self.pending_foreground.remove(session_id);
        self.foreground_markers.remove(session_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(id: &str, phase: &str) -> SessionSummary {
        SessionSummary {
            id: id.to_owned(),
            title: id.to_owned(),
            phase: phase.to_owned(),
            pending_kind: None,
            pending_tool: None,
            has_background_work: false,
            last_activity_at: 1,
        }
    }

    #[test]
    fn resume_watermark_requires_epoch_and_positive_seq() {
        let watermark =
            ResumeWatermark::from_state(Some("s1"), Some("epoch-1"), 42).expect("watermark");
        assert_eq!(watermark.base_for("s1"), Some(("epoch-1", 42)));
        assert_eq!(watermark.base_for("s2"), None);
        assert!(ResumeWatermark::from_state(None, Some("epoch-1"), 42).is_none());
        assert!(ResumeWatermark::from_state(Some("s1"), Some(""), 42).is_none());
        assert!(ResumeWatermark::from_state(Some("s1"), Some("epoch-1"), 0).is_none());
    }

    #[test]
    fn reclaim_skips_selected_draft_running_pending_and_background_sessions() {
        let mut sessions = vec![
            summary("idle", "completedSuccess"),
            summary("running", "running"),
            summary("pending", "completedSuccess"),
            summary("background", "completedSuccess"),
        ];
        sessions[2].pending_kind = Some("permission".to_owned());
        sessions[3].has_background_work = true;
        assert!(should_reclaim_idle_session(
            "idle",
            Some("other"),
            false,
            &sessions
        ));
        assert!(!should_reclaim_idle_session(
            "idle",
            Some("idle"),
            false,
            &sessions
        ));
        assert!(!should_reclaim_idle_session("idle", None, true, &sessions));
        assert!(!should_reclaim_idle_session(
            "running",
            Some("other"),
            false,
            &sessions
        ));
        assert!(!should_reclaim_idle_session(
            "pending",
            Some("other"),
            false,
            &sessions
        ));
        assert!(!should_reclaim_idle_session(
            "background",
            Some("other"),
            false,
            &sessions
        ));
        assert!(!should_reclaim_idle_session(
            "missing",
            Some("other"),
            false,
            &sessions
        ));
        assert!(!lifecycle_needs_stop(&LifecycleSnapshot {
            session_id: "idle".to_owned(),
            state: "unloaded".to_owned(),
            generation: 1,
            revision: 2,
            last_error: None,
        }));
    }

    #[test]
    fn completion_transition_only_fires_on_terminal_edge() {
        let running = summary("s1", "running");
        let done = summary("s1", "completedSuccess");
        let error = summary("s1", "error");
        let idle = summary("s1", "idle");
        assert!(!is_completion_transition(None, &done));
        assert!(!is_completion_transition(Some(&done), &done));
        assert!(!is_completion_transition(Some(&done), &error));
        assert!(is_completion_transition(Some(&running), &done));
        assert!(is_completion_transition(Some(&running), &error));
        assert!(is_completion_transition(Some(&idle), &done));
    }

    #[test]
    fn unread_marks_background_completion_and_skips_existing_unread() {
        let mut tracker = SessionUnreadTracker::new(true, true);
        let effects = tracker.session_completed("bg", Some("selected"), false, false);
        assert_eq!(
            effects,
            vec![UnreadEffect::MarkUnread {
                session_id: "bg".to_owned(),
                clear_on_return: false
            }]
        );
        assert!(
            tracker
                .session_completed("bg", Some("selected"), false, true)
                .is_empty()
        );
        // 前台已完成但已有未读（如手动标记）时也不进入自动清除流程。
        assert!(
            tracker
                .session_completed("current", Some("current"), false, true)
                .is_empty()
        );
        assert_eq!(tracker.pending_foreground_len(), 0);
    }

    #[test]
    fn manual_unread_toggle_discards_pending_completion_and_auto_clear_marker() {
        let mut tracker = SessionUnreadTracker::new(true, true);
        assert!(
            tracker
                .session_completed("current", Some("current"), false, false)
                .is_empty()
        );
        assert_eq!(tracker.pending_foreground_len(), 1);
        tracker.user_toggled_unread("current");
        assert_eq!(tracker.pending_foreground_len(), 0);
        assert!(tracker.session_left("current").is_empty());

        let hidden = tracker.window_state_changed(false, true, Some("current"), false);
        assert!(hidden.is_empty());
        tracker.record_marker("current", 12, true);
        tracker.user_toggled_unread("current");
        assert!(
            tracker
                .window_state_changed(true, true, Some("current"), false)
                .is_empty()
        );
    }

    #[test]
    fn unread_defers_foreground_completion_until_leave_then_shows() {
        let mut tracker = SessionUnreadTracker::new(true, true);
        let effects = tracker.session_completed("current", Some("current"), false, false);
        assert!(effects.is_empty());
        assert_eq!(tracker.pending_foreground_len(), 1);

        let leaving = tracker.session_left("current");
        assert_eq!(
            leaving,
            vec![UnreadEffect::MarkUnread {
                session_id: "current".to_owned(),
                clear_on_return: false
            }]
        );
        assert_eq!(tracker.pending_foreground_len(), 0);

        // 离开窗口（失焦/隐藏）时补记，并记住 marker 以便回到窗口且仍在该任务时清除。
        let effects = tracker.session_completed("current", Some("current"), false, false);
        assert!(effects.is_empty());
        let concealed = tracker.window_state_changed(false, true, Some("current"), false);
        assert_eq!(
            concealed,
            vec![UnreadEffect::MarkUnread {
                session_id: "current".to_owned(),
                clear_on_return: true
            }]
        );
        tracker.record_marker("current", 77, true);
        let returned = tracker.window_state_changed(true, true, Some("current"), false);
        assert_eq!(
            returned,
            vec![UnreadEffect::ClearUnread {
                session_id: "current".to_owned(),
                expected_marker: 77
            }]
        );
        assert!(tracker.foreground_markers.is_empty());
    }

    #[test]
    fn unread_keeps_marker_when_user_returns_to_another_task() {
        let mut tracker = SessionUnreadTracker::new(true, true);
        let _ = tracker.session_completed("current", Some("current"), false, false);
        let _ = tracker.window_state_changed(false, false, Some("current"), false);
        tracker.record_marker("current", 9, true);
        let effects = tracker.window_state_changed(true, true, Some("other"), false);
        assert!(effects.is_empty());
        // 记录已清掉自动清除；未读本身由任务索引保留。
        assert!(tracker.foreground_markers.is_empty());
        let removed = tracker.session_left("current");
        assert!(removed.is_empty());
    }
}
