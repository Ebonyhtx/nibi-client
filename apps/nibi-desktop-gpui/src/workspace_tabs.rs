//! 多工作区标签协调、退出屏障、隐藏态降频与内核崩溃恢复策略（W3-06）。
//!
//! 关键不变式：
//! - 身份 key 严格遵循 `workspaceIdentity?.trim() || workspacePath`；本地与远程工作区
//!   即使路径相同也不会合并或串态；
//! - 任务栏/Dock 未读角标复用 [`crate::native_shell::max_window_unread_count`] 口径：
//!   同一 `(workspace_key, session_id)` 只计一次，多窗口/多工作区取 `max` 不求和；
//! - 任一标签存在创建中 worktree（或挂起的远端 Source Server 清理）即触发 [`QuitBarrier::Blocked`]；
//! - 窗口隐藏时输出 [`RenderCadence::Paused`]，保留 `(log_epoch, last_seq)` 水位并标记待合并刷新帧；
//! - [`KernelRecoveryPolicy`] 执行 `1s → 2s → 4s → 8s → 16s → max 30s` 指数退避与滑窗熔断。

use std::collections::{BTreeMap, BTreeSet};

use crate::native_shell::max_window_unread_count;

pub const DEFAULT_RECOVERY_BASE_DELAY_MS: u64 = 1_000;
pub const DEFAULT_RECOVERY_MAX_DELAY_MS: u64 = 30_000;
pub const DEFAULT_RECOVERY_WINDOW_MS: u64 = 5 * 60 * 1_000;
pub const DEFAULT_RECOVERY_MAX_CRASHES: usize = 5;

/// 统一工作区身份 key：`workspaceIdentity?.trim() || workspacePath`。
pub fn resolve_workspace_key(workspace_identity: Option<&str>, workspace_path: &str) -> String {
    workspace_identity
        .map(str::trim)
        .filter(|identity| !identity.is_empty())
        .unwrap_or_else(|| workspace_path.trim())
        .to_owned()
}

/// 窗口或全局渲染节拍。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderCadence {
    Active,
    Paused,
}

/// 退出屏障判定结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuitBarrier {
    Clear,
    Blocked {
        worktree_creating_count: usize,
        remote_cleanup_pending: usize,
        blocking_workspaces: Vec<String>,
    },
}

impl QuitBarrier {
    pub fn is_blocked(&self) -> bool {
        matches!(self, Self::Blocked { .. })
    }
}

/// 单个工作区标签的协调状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceTabState {
    pub workspace_key: String,
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
    pub window_id: Option<String>,
    pub active_session_id: Option<String>,
    pub unread_by_session: BTreeMap<String, usize>,
    pub direct_unread: usize,
    pub active_worktree_ops: BTreeSet<String>,
    pub remote_cleanup_pending: usize,
    pub hidden: bool,
    pub log_epoch: u64,
    pub last_seq: u64,
    pub has_pending_flush: bool,
}

impl WorkspaceTabState {
    pub fn is_creating_worktree(&self) -> bool {
        !self.active_worktree_ops.is_empty()
    }

    pub fn unread_count(&self) -> usize {
        let by_session: usize = self
            .unread_by_session
            .values()
            .copied()
            .fold(0usize, usize::saturating_add);
        by_session.max(self.direct_unread)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowCoordinationState {
    pub window_id: String,
    pub hidden: bool,
    pub active_tab_key: Option<String>,
    pub cadence: RenderCadence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControllerTabProjection {
    pub workspace_key: String,
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
    pub window_id: Option<String>,
    pub active_session_id: Option<String>,
    pub unread_count: usize,
    pub creating_worktree: bool,
    pub hidden: bool,
    pub log_epoch: u64,
    pub last_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControllerProjection {
    pub tabs: Vec<ControllerTabProjection>,
    pub active_tabs_by_window: BTreeMap<String, String>,
    pub global_unread_badge: usize,
    pub quit_barrier: QuitBarrier,
    pub global_cadence: RenderCadence,
}

/// 多工作区标签注册表与窗口协调器。
#[derive(Debug, Default)]
pub struct WorkspaceTabRegistry {
    tabs: BTreeMap<String, WorkspaceTabState>,
    windows: BTreeMap<String, WindowCoordinationState>,
    /// 跨窗口按 `(workspace_key, session_id)` 去重的会话未读计数。
    session_unread_index: BTreeMap<(String, String), usize>,
}

impl WorkspaceTabRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 新增或更新标签，严格按 `workspaceIdentity?.trim() || workspacePath` 去重隔离。
    pub fn upsert_tab(
        &mut self,
        workspace_identity: Option<&str>,
        workspace_path: &str,
        window_id: Option<&str>,
    ) -> Result<String, String> {
        let key = resolve_workspace_key(workspace_identity, workspace_path);
        if key.is_empty() {
            return Err("工作区身份 key 不能为空".to_owned());
        }
        let normalized_identity = workspace_identity
            .map(str::trim)
            .filter(|identity| !identity.is_empty())
            .map(str::to_owned);
        let normalized_window = window_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        if let Some(id) = &normalized_window {
            self.windows
                .entry(id.clone())
                .or_insert_with(|| WindowCoordinationState {
                    window_id: id.clone(),
                    hidden: false,
                    active_tab_key: None,
                    cadence: RenderCadence::Active,
                });
        }
        let entry = self
            .tabs
            .entry(key.clone())
            .or_insert_with(|| WorkspaceTabState {
                workspace_key: key.clone(),
                workspace_path: workspace_path.to_owned(),
                workspace_identity: normalized_identity.clone(),
                window_id: normalized_window.clone(),
                active_session_id: None,
                unread_by_session: BTreeMap::new(),
                direct_unread: 0,
                active_worktree_ops: BTreeSet::new(),
                remote_cleanup_pending: 0,
                hidden: false,
                log_epoch: 0,
                last_seq: 0,
                has_pending_flush: false,
            });
        if !workspace_path.trim().is_empty() {
            entry.workspace_path = workspace_path.to_owned();
        }
        if normalized_identity.is_some() {
            entry.workspace_identity = normalized_identity;
        }
        if normalized_window.is_some() {
            entry.window_id = normalized_window;
        }
        Ok(key)
    }

    pub fn remove_tab(&mut self, workspace_key: &str) -> Option<WorkspaceTabState> {
        let removed = self.tabs.remove(workspace_key)?;
        self.session_unread_index
            .retain(|(key, _), _| key != workspace_key);
        for window in self.windows.values_mut() {
            if window.active_tab_key.as_deref() == Some(workspace_key) {
                window.active_tab_key = None;
            }
        }
        Some(removed)
    }

    pub fn get(&self, workspace_key: &str) -> Option<&WorkspaceTabState> {
        self.tabs.get(workspace_key)
    }

    pub fn tabs(&self) -> impl Iterator<Item = &WorkspaceTabState> {
        self.tabs.values()
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn active_tab_key(&self, window_id: &str) -> Option<&str> {
        self.windows
            .get(window_id.trim())
            .and_then(|window| window.active_tab_key.as_deref())
    }

    pub fn can_close_tab(&self, workspace_key: &str) -> bool {
        self.tabs.len() > 1 && self.tabs.contains_key(workspace_key)
    }

    /// 关闭目标标签时挑选相邻标签（优先前一个，否则后一个）；仅剩一个标签或不存在时返回 `None`。
    pub fn adjacent_tab_key(&self, closing_key: &str) -> Option<String> {
        if self.tabs.len() <= 1 || !self.tabs.contains_key(closing_key) {
            return None;
        }
        let keys: Vec<&String> = self.tabs.keys().collect();
        let idx = keys.iter().position(|key| key.as_str() == closing_key)?;
        if idx > 0 {
            Some(keys[idx - 1].clone())
        } else {
            keys.get(idx + 1).cloned().cloned()
        }
    }

    pub fn set_active_tab(&mut self, window_id: &str, workspace_key: &str) -> Result<(), String> {
        if !self.tabs.contains_key(workspace_key) {
            return Err("目标工作区标签不存在".to_owned());
        }
        let window_id = window_id.trim();
        if window_id.is_empty() {
            return Err("窗口 ID 不能为空".to_owned());
        }
        let window =
            self.windows
                .entry(window_id.to_owned())
                .or_insert_with(|| WindowCoordinationState {
                    window_id: window_id.to_owned(),
                    hidden: false,
                    active_tab_key: None,
                    cadence: RenderCadence::Active,
                });
        window.active_tab_key = Some(workspace_key.to_owned());
        if let Some(tab) = self.tabs.get_mut(workspace_key) {
            tab.window_id = Some(window_id.to_owned());
        }
        Ok(())
    }

    pub fn set_active_session(
        &mut self,
        workspace_key: &str,
        session_id: Option<&str>,
    ) -> Result<(), String> {
        let tab = self
            .tabs
            .get_mut(workspace_key)
            .ok_or_else(|| "目标工作区标签不存在".to_owned())?;
        tab.active_session_id = session_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        Ok(())
    }

    /// 幂等写入会话未读计数（覆盖而非累加，防止多标签/重推重复计数）。
    pub fn set_session_unread(
        &mut self,
        workspace_key: &str,
        session_id: &str,
        count: usize,
    ) -> Result<(), String> {
        let session_id = session_id.trim();
        if session_id.is_empty() {
            return Err("会话 ID 不能为空".to_owned());
        }
        let tab = self
            .tabs
            .get_mut(workspace_key)
            .ok_or_else(|| "目标工作区标签不存在".to_owned())?;
        if count == 0 {
            tab.unread_by_session.remove(session_id);
            self.session_unread_index
                .remove(&(workspace_key.to_owned(), session_id.to_owned()));
        } else {
            tab.unread_by_session.insert(session_id.to_owned(), count);
            self.session_unread_index
                .insert((workspace_key.to_owned(), session_id.to_owned()), count);
        }
        Ok(())
    }

    pub fn mark_session_read(&mut self, workspace_key: &str, session_id: &str) {
        let _ = self.set_session_unread(workspace_key, session_id, 0);
    }

    pub fn set_workspace_unread(
        &mut self,
        workspace_key: &str,
        count: usize,
    ) -> Result<(), String> {
        let tab = self
            .tabs
            .get_mut(workspace_key)
            .ok_or_else(|| "目标工作区标签不存在".to_owned())?;
        tab.direct_unread = count;
        Ok(())
    }

    pub fn begin_worktree_creation(
        &mut self,
        workspace_key: &str,
        op_id: &str,
    ) -> Result<(), String> {
        let op_id = op_id.trim();
        if op_id.is_empty() {
            return Err("worktree 操作 ID 不能为空".to_owned());
        }
        let tab = self
            .tabs
            .get_mut(workspace_key)
            .ok_or_else(|| "目标工作区标签不存在".to_owned())?;
        tab.active_worktree_ops.insert(op_id.to_owned());
        Ok(())
    }

    pub fn finish_worktree_creation(&mut self, workspace_key: &str, op_id: &str) -> bool {
        let Some(tab) = self.tabs.get_mut(workspace_key) else {
            return false;
        };
        tab.active_worktree_ops.remove(op_id.trim())
    }

    pub fn set_remote_cleanup_pending(
        &mut self,
        workspace_key: &str,
        pending: usize,
    ) -> Result<(), String> {
        let tab = self
            .tabs
            .get_mut(workspace_key)
            .ok_or_else(|| "目标工作区标签不存在".to_owned())?;
        tab.remote_cleanup_pending = pending;
        Ok(())
    }

    /// 设置窗口隐藏态；返回新节拍以及恢复可见时是否需要执行合并一帧的刷新。
    pub fn set_window_hidden(&mut self, window_id: &str, hidden: bool) -> (RenderCadence, bool) {
        let window_id = window_id.trim();
        let cadence = if hidden {
            RenderCadence::Paused
        } else {
            RenderCadence::Active
        };
        let window =
            self.windows
                .entry(window_id.to_owned())
                .or_insert_with(|| WindowCoordinationState {
                    window_id: window_id.to_owned(),
                    hidden,
                    active_tab_key: None,
                    cadence,
                });
        let was_hidden = window.hidden;
        window.hidden = hidden;
        window.cadence = cadence;

        let mut needs_flush = false;
        for tab in self
            .tabs
            .values_mut()
            .filter(|tab| tab.window_id.as_deref() == Some(window_id))
        {
            tab.hidden = hidden;
            if was_hidden && !hidden && tab.has_pending_flush {
                needs_flush = true;
            }
        }
        (cadence, needs_flush)
    }

    pub fn set_tab_hidden(&mut self, workspace_key: &str, hidden: bool) -> RenderCadence {
        if let Some(tab) = self.tabs.get_mut(workspace_key) {
            tab.hidden = hidden;
        }
        if hidden {
            RenderCadence::Paused
        } else {
            RenderCadence::Active
        }
    }

    pub fn window_render_cadence(&self, window_id: &str) -> RenderCadence {
        if let Some(window) = self.windows.get(window_id.trim()) {
            return window.cadence;
        }
        let mut saw_tab = false;
        for tab in self
            .tabs
            .values()
            .filter(|tab| tab.window_id.as_deref() == Some(window_id.trim()))
        {
            saw_tab = true;
            if !tab.hidden {
                return RenderCadence::Active;
            }
        }
        if saw_tab {
            RenderCadence::Paused
        } else {
            RenderCadence::Active
        }
    }

    pub fn global_render_cadence(&self) -> RenderCadence {
        if self.windows.is_empty() && self.tabs.is_empty() {
            return RenderCadence::Active;
        }
        let any_window_active = self.windows.values().any(|window| !window.hidden);
        let any_tab_active = self.tabs.values().any(|tab| !tab.hidden);
        if any_window_active || any_tab_active {
            RenderCadence::Active
        } else {
            RenderCadence::Paused
        }
    }

    /// 推进流式水位 `(log_epoch, last_seq)`；隐藏态仅记水位并置 `has_pending_flush`，不触发高频重绘。
    pub fn record_stream_watermark(
        &mut self,
        workspace_key: &str,
        log_epoch: u64,
        seq: u64,
    ) -> Result<(), String> {
        let tab = self
            .tabs
            .get_mut(workspace_key)
            .ok_or_else(|| "目标工作区标签不存在".to_owned())?;
        if log_epoch > tab.log_epoch {
            tab.log_epoch = log_epoch;
            tab.last_seq = seq;
        } else if log_epoch == tab.log_epoch && seq > tab.last_seq {
            tab.last_seq = seq;
        }
        if tab.hidden {
            tab.has_pending_flush = true;
        }
        Ok(())
    }

    /// 窗口恢复可见后消费待合并刷新标签的水位快照。
    pub fn take_pending_flush(&mut self, window_id: &str) -> Vec<(String, u64, u64)> {
        let window_id = window_id.trim();
        let mut flushed = Vec::new();
        for tab in self
            .tabs
            .values_mut()
            .filter(|tab| tab.window_id.as_deref() == Some(window_id) && tab.has_pending_flush)
        {
            tab.has_pending_flush = false;
            flushed.push((tab.workspace_key.clone(), tab.log_epoch, tab.last_seq));
        }
        flushed
    }

    /// 全局任务栏/Dock 未读角标：按窗口与工作区去重汇总后取 `max`，绝不重复累加同一会话。
    pub fn global_unread_badge(&self) -> usize {
        let mut per_window: BTreeMap<String, usize> = BTreeMap::new();
        let mut unattached_counts = Vec::new();
        let mut seen_sessions: BTreeSet<(String, String)> = BTreeSet::new();

        for tab in self.tabs.values() {
            let mut deduped_session_unread = 0usize;
            for (session_id, &count) in &tab.unread_by_session {
                let key = (tab.workspace_key.clone(), session_id.clone());
                if seen_sessions.insert(key.clone()) {
                    let authoritative = self
                        .session_unread_index
                        .get(&key)
                        .copied()
                        .unwrap_or(count);
                    deduped_session_unread = deduped_session_unread.saturating_add(authoritative);
                }
            }
            let tab_unread = deduped_session_unread.max(tab.direct_unread);
            if let Some(window_id) = &tab.window_id {
                let slot = per_window.entry(window_id.clone()).or_insert(0);
                *slot = (*slot).max(tab_unread);
            } else {
                unattached_counts.push(tab_unread);
            }
        }

        max_window_unread_count(per_window.into_values().chain(unattached_counts))
    }

    /// 跨标签退出屏障：任一标签存在创建中 worktree 或挂起远端清理即阻断静默退出。
    pub fn quit_barrier(&self) -> QuitBarrier {
        let mut worktree_creating_count = 0usize;
        let mut remote_cleanup_pending = 0usize;
        let mut blocking_workspaces = Vec::new();

        for tab in self.tabs.values() {
            let wt = tab.active_worktree_ops.len();
            let remote = tab.remote_cleanup_pending;
            if wt > 0 || remote > 0 {
                worktree_creating_count = worktree_creating_count.saturating_add(wt);
                remote_cleanup_pending = remote_cleanup_pending.saturating_add(remote);
                blocking_workspaces.push(tab.workspace_key.clone());
            }
        }

        if worktree_creating_count > 0 || remote_cleanup_pending > 0 {
            QuitBarrier::Blocked {
                worktree_creating_count,
                remote_cleanup_pending,
                blocking_workspaces,
            }
        } else {
            QuitBarrier::Clear
        }
    }

    pub fn projection(&self) -> ControllerProjection {
        let tabs = self
            .tabs
            .values()
            .map(|tab| ControllerTabProjection {
                workspace_key: tab.workspace_key.clone(),
                workspace_path: tab.workspace_path.clone(),
                workspace_identity: tab.workspace_identity.clone(),
                window_id: tab.window_id.clone(),
                active_session_id: tab.active_session_id.clone(),
                unread_count: tab.unread_count(),
                creating_worktree: tab.is_creating_worktree(),
                hidden: tab.hidden,
                log_epoch: tab.log_epoch,
                last_seq: tab.last_seq,
            })
            .collect();
        let active_tabs_by_window = self
            .windows
            .iter()
            .filter_map(|(window_id, state)| {
                state
                    .active_tab_key
                    .as_ref()
                    .map(|key| (window_id.clone(), key.clone()))
            })
            .collect();
        ControllerProjection {
            tabs,
            active_tabs_by_window,
            global_unread_badge: self.global_unread_badge(),
            quit_barrier: self.quit_barrier(),
            global_cadence: self.global_render_cadence(),
        }
    }
}

// ── 内核崩溃指数退避恢复控制器 ────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryDecision {
    RestartAfter {
        delay_ms: u64,
        attempt: usize,
        window_crashes: usize,
    },
    CircuitOpen {
        window_crashes: usize,
        max_crashes: usize,
        window_ms: u64,
    },
}

/// 指数退避恢复控制器：`1s → 2s → 4s → 8s → 16s → max 30s`，超滑窗上限即熔断。
#[derive(Debug, Clone)]
pub struct KernelRecoveryPolicy {
    base_delay_ms: u64,
    max_delay_ms: u64,
    window_ms: u64,
    max_crashes: usize,
    crash_timestamps_ms: Vec<u64>,
    circuit_open: bool,
}

impl Default for KernelRecoveryPolicy {
    fn default() -> Self {
        Self::new(
            DEFAULT_RECOVERY_BASE_DELAY_MS,
            DEFAULT_RECOVERY_MAX_DELAY_MS,
            DEFAULT_RECOVERY_WINDOW_MS,
            DEFAULT_RECOVERY_MAX_CRASHES,
        )
    }
}

impl KernelRecoveryPolicy {
    pub fn new(base_delay_ms: u64, max_delay_ms: u64, window_ms: u64, max_crashes: usize) -> Self {
        let base = base_delay_ms.max(1);
        let max_delay = max_delay_ms.max(base);
        Self {
            base_delay_ms: base,
            max_delay_ms: max_delay,
            window_ms: window_ms.max(1),
            max_crashes,
            crash_timestamps_ms: Vec::new(),
            circuit_open: false,
        }
    }

    /// 第 `attempt`（从 1 开始）次崩溃对应的退避时长。
    pub fn delay_for_attempt(&self, attempt: usize) -> u64 {
        let shift = attempt.saturating_sub(1).min(16) as u32;
        let multiplier = 1u64 << shift;
        self.base_delay_ms
            .saturating_mul(multiplier)
            .min(self.max_delay_ms)
    }

    pub fn is_circuit_open(&self) -> bool {
        self.circuit_open
    }

    pub fn window_crash_count(&self, now_ms: u64) -> usize {
        self.crash_timestamps_ms
            .iter()
            .filter(|&&ts| now_ms.saturating_sub(ts) < self.window_ms)
            .count()
    }

    pub fn record_crash(&mut self, now_ms: u64) -> RecoveryDecision {
        self.crash_timestamps_ms
            .retain(|&ts| now_ms.saturating_sub(ts) < self.window_ms);
        self.crash_timestamps_ms.push(now_ms);
        let window_crashes = self.crash_timestamps_ms.len();
        if self.circuit_open || window_crashes > self.max_crashes {
            self.circuit_open = true;
            return RecoveryDecision::CircuitOpen {
                window_crashes,
                max_crashes: self.max_crashes,
                window_ms: self.window_ms,
            };
        }
        RecoveryDecision::RestartAfter {
            delay_ms: self.delay_for_attempt(window_crashes),
            attempt: window_crashes,
            window_crashes,
        }
    }

    /// 内核恢复稳定运行或用户手动重试后重置退避与熔断态。
    pub fn reset(&mut self) {
        self.crash_timestamps_ms.clear();
        self.circuit_open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_key_isolates_local_and_remote_workspaces_sharing_same_path() {
        assert_eq!(resolve_workspace_key(None, "/repo/app"), "/repo/app");
        assert_eq!(resolve_workspace_key(Some("   "), "/repo/app"), "/repo/app");
        assert_eq!(
            resolve_workspace_key(Some("  ssh:prod:/repo/app  "), "/repo/app"),
            "ssh:prod:/repo/app"
        );

        let mut registry = WorkspaceTabRegistry::new();
        let local = registry
            .upsert_tab(None, "/repo/app", Some("win-1"))
            .expect("local");
        let remote = registry
            .upsert_tab(Some("ssh:prod:/repo/app"), "/repo/app", Some("win-1"))
            .expect("remote");
        let remote_dup = registry
            .upsert_tab(Some("  ssh:prod:/repo/app "), "/repo/app", Some("win-1"))
            .expect("remote dup");

        assert_ne!(local, remote);
        assert_eq!(remote, remote_dup);
        assert_eq!(registry.tab_count(), 2);

        registry
            .set_active_session(&local, Some("sess-local"))
            .expect("local session");
        registry
            .set_active_session(&remote, Some("sess-remote"))
            .expect("remote session");
        assert_eq!(
            registry
                .get(&local)
                .and_then(|t| t.active_session_id.as_deref()),
            Some("sess-local")
        );
        assert_eq!(
            registry
                .get(&remote)
                .and_then(|t| t.active_session_id.as_deref()),
            Some("sess-remote")
        );
    }

    #[test]
    fn unread_badge_uses_max_without_double_counting_same_session() {
        let mut registry = WorkspaceTabRegistry::new();
        let ws_a = registry
            .upsert_tab(None, "/ws/a", Some("win-1"))
            .expect("a");
        let ws_b = registry
            .upsert_tab(None, "/ws/b", Some("win-2"))
            .expect("b");

        registry
            .set_session_unread(&ws_a, "s1", 3)
            .expect("s1 unread");
        // 重复写入同一会话是幂等覆盖，绝不累加为 6。
        registry
            .set_session_unread(&ws_a, "s1", 3)
            .expect("s1 idempotent");
        registry
            .set_session_unread(&ws_a, "s2", 1)
            .expect("s2 unread");
        registry
            .set_session_unread(&ws_b, "s3", 7)
            .expect("s3 unread");

        // win-1 = 4, win-2 = 7 => 全局角标取 max(4, 7) = 7（不是 11）。
        assert_eq!(registry.global_unread_badge(), 7);

        registry.mark_session_read(&ws_b, "s3");
        assert_eq!(registry.global_unread_badge(), 4);
    }

    #[test]
    fn quit_barrier_blocks_when_any_tab_creates_worktree_or_cleans_remote() {
        let mut registry = WorkspaceTabRegistry::new();
        let ws_local = registry
            .upsert_tab(None, "/ws/local", Some("win-1"))
            .expect("local");
        let ws_remote = registry
            .upsert_tab(Some("ssh:dev:/ws/remote"), "/ws/remote", Some("win-2"))
            .expect("remote");

        assert_eq!(registry.quit_barrier(), QuitBarrier::Clear);

        registry
            .begin_worktree_creation(&ws_local, "wt-1")
            .expect("begin wt");
        match registry.quit_barrier() {
            QuitBarrier::Blocked {
                worktree_creating_count,
                remote_cleanup_pending,
                blocking_workspaces,
            } => {
                assert_eq!(worktree_creating_count, 1);
                assert_eq!(remote_cleanup_pending, 0);
                assert_eq!(blocking_workspaces, vec![ws_local.clone()]);
            }
            QuitBarrier::Clear => panic!("expected quit barrier blocked"),
        }

        // 幂等重复 begin 不会把计数变为 2。
        registry
            .begin_worktree_creation(&ws_local, "wt-1")
            .expect("begin dup");
        assert!(registry.finish_worktree_creation(&ws_local, "wt-1"));
        assert_eq!(registry.quit_barrier(), QuitBarrier::Clear);

        registry
            .set_remote_cleanup_pending(&ws_remote, 2)
            .expect("remote cleanup");
        assert!(registry.quit_barrier().is_blocked());
        registry
            .set_remote_cleanup_pending(&ws_remote, 0)
            .expect("remote clean");
        assert_eq!(registry.quit_barrier(), QuitBarrier::Clear);
    }

    #[test]
    fn hidden_window_pauses_render_cadence_and_coalesces_flush_on_restore() {
        let mut registry = WorkspaceTabRegistry::new();
        let ws = registry
            .upsert_tab(None, "/ws/a", Some("win-1"))
            .expect("ws");

        let (cadence, needs_flush) = registry.set_window_hidden("win-1", true);
        assert_eq!(cadence, RenderCadence::Paused);
        assert!(!needs_flush);
        assert_eq!(
            registry.window_render_cadence("win-1"),
            RenderCadence::Paused
        );
        assert_eq!(registry.global_render_cadence(), RenderCadence::Paused);

        registry
            .record_stream_watermark(&ws, 2, 10)
            .expect("watermark 1");
        registry
            .record_stream_watermark(&ws, 2, 25)
            .expect("watermark 2");

        let (cadence, needs_flush) = registry.set_window_hidden("win-1", false);
        assert_eq!(cadence, RenderCadence::Active);
        assert!(needs_flush);
        let flushed = registry.take_pending_flush("win-1");
        assert_eq!(flushed, vec![(ws, 2, 25)]);
        assert!(registry.take_pending_flush("win-1").is_empty());
    }

    #[test]
    fn kernel_recovery_policy_backs_off_to_30s_and_opens_circuit_breaker() {
        let mut policy = KernelRecoveryPolicy::new(1_000, 30_000, 60_000, 6);
        assert_eq!(policy.delay_for_attempt(1), 1_000);
        assert_eq!(policy.delay_for_attempt(2), 2_000);
        assert_eq!(policy.delay_for_attempt(3), 4_000);
        assert_eq!(policy.delay_for_attempt(4), 8_000);
        assert_eq!(policy.delay_for_attempt(5), 16_000);
        assert_eq!(policy.delay_for_attempt(6), 30_000);
        assert_eq!(policy.delay_for_attempt(10), 30_000);

        let expected = [1_000, 2_000, 4_000, 8_000, 16_000, 30_000];
        for (idx, delay) in expected.iter().enumerate() {
            let decision = policy.record_crash(idx as u64 * 1_000);
            assert_eq!(
                decision,
                RecoveryDecision::RestartAfter {
                    delay_ms: *delay,
                    attempt: idx + 1,
                    window_crashes: idx + 1,
                }
            );
        }

        // 第 7 次在滑窗内触发熔断。
        assert_eq!(
            policy.record_crash(10_000),
            RecoveryDecision::CircuitOpen {
                window_crashes: 7,
                max_crashes: 6,
                window_ms: 60_000,
            }
        );
        assert!(policy.is_circuit_open());

        // 即使滑窗过期，未显式 reset 仍保持熔断（fail-closed 防风暴）。
        assert!(matches!(
            policy.record_crash(200_000),
            RecoveryDecision::CircuitOpen { .. }
        ));
        policy.reset();
        assert!(!policy.is_circuit_open());
        assert_eq!(
            policy.record_crash(200_000),
            RecoveryDecision::RestartAfter {
                delay_ms: 1_000,
                attempt: 1,
                window_crashes: 1,
            }
        );
    }

    #[test]
    fn tab_navigation_helpers_select_adjacent_and_clean_removed_unread() {
        let mut registry = WorkspaceTabRegistry::new();
        let ws_a = registry
            .upsert_tab(None, "/ws/a", Some("main"))
            .expect("ws a");
        assert!(!registry.can_close_tab(&ws_a));
        assert_eq!(registry.adjacent_tab_key(&ws_a), None);

        registry
            .set_active_tab("main", &ws_a)
            .expect("activate ws a");
        assert_eq!(registry.active_tab_key("main"), Some(ws_a.as_str()));

        let ws_b = registry
            .upsert_tab(Some("ssh:dev:/ws/a"), "/ws/a", Some("main"))
            .expect("ws b");
        let ws_c = registry
            .upsert_tab(None, "/ws/c", Some("main"))
            .expect("ws c");
        assert!(registry.can_close_tab(&ws_a));
        assert!(registry.can_close_tab(&ws_b));
        assert!(!registry.can_close_tab("missing"));

        // BTreeMap key order: "/ws/a" < "/ws/c" < "ssh:dev:/ws/a"
        assert_eq!(registry.adjacent_tab_key(&ws_a), Some(ws_c.clone()));
        assert_eq!(registry.adjacent_tab_key(&ws_c), Some(ws_a.clone()));
        assert_eq!(registry.adjacent_tab_key(&ws_b), Some(ws_c.clone()));

        registry.set_session_unread(&ws_b, "s1", 5).expect("unread");
        assert_eq!(registry.global_unread_badge(), 5);
        registry
            .set_active_tab("main", &ws_b)
            .expect("activate ws b");
        assert_eq!(
            registry.remove_tab(&ws_b).map(|t| t.workspace_key),
            Some(ws_b)
        );
        assert_eq!(registry.active_tab_key("main"), None);
        assert_eq!(registry.global_unread_badge(), 0);
    }
}
