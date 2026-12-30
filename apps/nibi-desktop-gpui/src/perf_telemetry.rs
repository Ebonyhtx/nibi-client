//! 启动关键路径打点、流式/帧耗时分位数采样、长会话虚拟化窗口与遥测端点门禁（W3-07）。
//!
//! 遥测端点红线（2026-11-05 决策与 `AGENTS.md`）：
//! - 空值 / `None` 返回 [`TelemetryEndpointDecision::Disabled`]（合法静默关闭）；
//! - 显式 URL 必须使用 `https://`、无 userinfo、默认 `443` 端口、无控制字符/反斜杠，
//!   且 host 严格精确命中 NIBI 自有域名白名单；禁止后缀欺骗与任何第三方上游域名。

use std::time::Instant;

use url::Url;

pub const DEFAULT_RING_CAPACITY: usize = 512;
pub const FRAME_BUDGET_60FPS_MS: f64 = 16.667;
pub const FRAME_BUDGET_120FPS_MS: f64 = 8.333;

/// 开源版默认彻底关闭遥测上报：默认白名单为空（fail-closed），
/// 仅当用户或自建部署显式传入自定义域名白名单时才允许放行。
pub const DEFAULT_NIBI_TELEMETRY_ALLOWED_HOSTS: &[&str] = &[];

// ── 启动关键路径打点器 ────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StartupStage {
    Launch,
    ShellInit,
    KernelReady,
    FirstSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartupBudgetsMs {
    pub shell_init_ms: u64,
    pub kernel_ready_ms: u64,
    pub first_snapshot_ms: u64,
    pub total_ms: u64,
}

impl Default for StartupBudgetsMs {
    fn default() -> Self {
        Self {
            shell_init_ms: 800,
            kernel_ready_ms: 3_000,
            first_snapshot_ms: 1_500,
            total_ms: 5_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupBudgetViolation {
    pub stage: &'static str,
    pub actual_ms: u64,
    pub budget_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupReport {
    pub launch_to_shell_init_ms: Option<u64>,
    pub shell_init_to_kernel_ready_ms: Option<u64>,
    pub kernel_ready_to_first_snapshot_ms: Option<u64>,
    pub total_ms: Option<u64>,
    pub complete: bool,
    pub within_budget: bool,
    pub exceeded_stages: Vec<StartupBudgetViolation>,
}

/// 启动关键路径打点器：`Launch` → `ShellInit` → `KernelReady` → `FirstSnapshot`。
#[derive(Debug, Clone)]
pub struct StartupTimeline {
    origin: Instant,
    launch_ms: Option<u64>,
    shell_init_ms: Option<u64>,
    kernel_ready_ms: Option<u64>,
    first_snapshot_ms: Option<u64>,
}

impl Default for StartupTimeline {
    fn default() -> Self {
        Self::new()
    }
}

impl StartupTimeline {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
            launch_ms: None,
            shell_init_ms: None,
            kernel_ready_ms: None,
            first_snapshot_ms: None,
        }
    }

    pub fn mark_now(&mut self, stage: StartupStage) -> bool {
        let elapsed_ms = self.origin.elapsed().as_millis() as u64;
        self.record_at(stage, elapsed_ms)
    }

    /// 记录某阶段的单调毫秒时间戳（首次打点生效，重复打点返回 `false`）。
    pub fn record_at(&mut self, stage: StartupStage, at_ms: u64) -> bool {
        let slot = match stage {
            StartupStage::Launch => &mut self.launch_ms,
            StartupStage::ShellInit => &mut self.shell_init_ms,
            StartupStage::KernelReady => &mut self.kernel_ready_ms,
            StartupStage::FirstSnapshot => &mut self.first_snapshot_ms,
        };
        if slot.is_some() {
            return false;
        }
        *slot = Some(at_ms);
        true
    }

    pub fn report(&self, budgets: StartupBudgetsMs) -> StartupReport {
        let delta = |start: Option<u64>, end: Option<u64>| -> Option<u64> {
            start.zip(end).map(|(s, e)| e.saturating_sub(s))
        };
        let launch_to_shell_init_ms = delta(self.launch_ms, self.shell_init_ms);
        let shell_init_to_kernel_ready_ms = delta(self.shell_init_ms, self.kernel_ready_ms);
        let kernel_ready_to_first_snapshot_ms = delta(self.kernel_ready_ms, self.first_snapshot_ms);
        let total_ms = delta(self.launch_ms, self.first_snapshot_ms);
        let complete = launch_to_shell_init_ms.is_some()
            && shell_init_to_kernel_ready_ms.is_some()
            && kernel_ready_to_first_snapshot_ms.is_some()
            && total_ms.is_some();

        let mut exceeded_stages = Vec::new();
        let mut check = |stage: &'static str, actual: Option<u64>, budget: u64| {
            if let Some(actual_ms) = actual
                && actual_ms > budget
            {
                exceeded_stages.push(StartupBudgetViolation {
                    stage,
                    actual_ms,
                    budget_ms: budget,
                });
            }
        };
        check("shell_init", launch_to_shell_init_ms, budgets.shell_init_ms);
        check(
            "kernel_ready",
            shell_init_to_kernel_ready_ms,
            budgets.kernel_ready_ms,
        );
        check(
            "first_snapshot",
            kernel_ready_to_first_snapshot_ms,
            budgets.first_snapshot_ms,
        );
        check("total", total_ms, budgets.total_ms);

        StartupReport {
            launch_to_shell_init_ms,
            shell_init_to_kernel_ready_ms,
            kernel_ready_to_first_snapshot_ms,
            total_ms,
            complete,
            within_budget: complete && exceeded_stages.is_empty(),
            exceeded_stages,
        }
    }
}

// ── 有界环形缓冲分位数统计（TTFT / 帧耗时） ─────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct PercentileStats {
    pub count: usize,
    pub capacity: usize,
    pub total_recorded: u64,
    pub overwritten: u64,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
}

/// 固定容量环形缓冲区，覆盖最旧样本防止长会话内存泄漏。
#[derive(Debug, Clone)]
pub struct PercentileRingBuffer {
    samples: Vec<f64>,
    capacity: usize,
    write_cursor: usize,
    total_recorded: u64,
}

impl PercentileRingBuffer {
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            samples: Vec::with_capacity(capacity),
            capacity,
            write_cursor: 0,
            total_recorded: 0,
        }
    }

    /// 录入一个有限非负耗时（毫秒）；拒绝 `NaN`/`inf`/负数。
    pub fn record(&mut self, value_ms: f64) -> bool {
        if !value_ms.is_finite() || value_ms < 0.0 {
            return false;
        }
        if self.samples.len() < self.capacity {
            self.samples.push(value_ms);
        } else {
            self.samples[self.write_cursor] = value_ms;
        }
        self.write_cursor = (self.write_cursor + 1) % self.capacity;
        self.total_recorded = self.total_recorded.saturating_add(1);
        true
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.write_cursor = 0;
        self.total_recorded = 0;
    }

    pub fn stats(&self) -> Option<PercentileStats> {
        if self.samples.is_empty() {
            return None;
        }
        let mut sorted = self.samples.clone();
        sorted.sort_by(|left, right| left.total_cmp(right));
        let count = sorted.len();
        let sum: f64 = sorted.iter().copied().sum();
        let overwritten = self.total_recorded.saturating_sub(count as u64);
        Some(PercentileStats {
            count,
            capacity: self.capacity,
            total_recorded: self.total_recorded,
            overwritten,
            min: sorted[0],
            max: sorted[count - 1],
            mean: sum / (count as f64),
            p50: nearest_rank(&sorted, 50.0),
            p95: nearest_rank(&sorted, 95.0),
            p99: nearest_rank(&sorted, 99.0),
        })
    }
}

fn nearest_rank(sorted: &[f64], percentile: f64) -> f64 {
    let n = sorted.len();
    let rank = ((percentile / 100.0) * (n as f64)).ceil() as usize;
    let index = rank.saturating_sub(1).min(n - 1);
    sorted[index]
}

/// 组合 `TTFT` 与帧耗时两个有界采样器。
#[derive(Debug, Clone)]
pub struct PerfMetricsRecorder {
    pub ttft_ms: PercentileRingBuffer,
    pub frame_time_ms: PercentileRingBuffer,
}

impl Default for PerfMetricsRecorder {
    fn default() -> Self {
        Self::new(DEFAULT_RING_CAPACITY)
    }
}

impl PerfMetricsRecorder {
    pub fn new(capacity: usize) -> Self {
        Self {
            ttft_ms: PercentileRingBuffer::new(capacity),
            frame_time_ms: PercentileRingBuffer::new(capacity),
        }
    }
}

// ── 长会话虚拟化窗口切片计算器 ────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisibleWindowInput {
    pub total_items: usize,
    pub scroll_offset_px: f64,
    pub viewport_height_px: f64,
    pub item_height_px: f64,
    pub overscan: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisibleWindow {
    pub start_index: usize,
    pub end_index: usize,
    pub padding_top_px: f64,
    pub padding_bottom_px: f64,
    pub total_height_px: f64,
    pub anchor_index: usize,
    pub anchor_offset_px: f64,
}

fn sanitize_non_negative(value: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

/// 计算等高长列表虚拟化可见窗口切片（含 overscan 与滚动锚点）。
pub fn compute_visible_window(input: VisibleWindowInput) -> VisibleWindow {
    let item_height = sanitize_non_negative(input.item_height_px);
    if input.total_items == 0 || item_height <= 0.0 {
        return VisibleWindow {
            start_index: 0,
            end_index: 0,
            padding_top_px: 0.0,
            padding_bottom_px: 0.0,
            total_height_px: 0.0,
            anchor_index: 0,
            anchor_offset_px: 0.0,
        };
    }

    let total_height = (input.total_items as f64) * item_height;
    let viewport_height = sanitize_non_negative(input.viewport_height_px);
    let max_scroll = (total_height - viewport_height).max(0.0);
    let scroll_offset = sanitize_non_negative(input.scroll_offset_px).min(max_scroll);

    let first_visible =
        ((scroll_offset / item_height).floor() as usize).min(input.total_items.saturating_sub(1));
    let anchor_offset = (scroll_offset - (first_visible as f64) * item_height).max(0.0);

    let last_visible_exclusive = if viewport_height <= 0.0 {
        first_visible.saturating_add(1).min(input.total_items)
    } else {
        (((scroll_offset + viewport_height) / item_height).ceil() as usize)
            .max(first_visible.saturating_add(1))
            .min(input.total_items)
    };

    let start_index = first_visible.saturating_sub(input.overscan);
    let end_index = last_visible_exclusive
        .saturating_add(input.overscan)
        .min(input.total_items);
    let padding_top_px = (start_index as f64) * item_height;
    let padding_bottom_px = ((input.total_items - end_index) as f64) * item_height;

    VisibleWindow {
        start_index,
        end_index,
        padding_top_px,
        padding_bottom_px,
        total_height_px: total_height,
        anchor_index: first_visible,
        anchor_offset_px: anchor_offset,
    }
}

/// 在顶部插入历史消息时计算保持视口锚点不动的新滚动偏移。
pub fn preserve_scroll_offset_for_prepend(
    anchor_index: usize,
    anchor_offset_px: f64,
    prepended_count: usize,
    item_height_px: f64,
) -> f64 {
    let item_height = sanitize_non_negative(item_height_px);
    let offset = sanitize_non_negative(anchor_offset_px);
    let new_index = anchor_index.saturating_add(prepended_count);
    (new_index as f64) * item_height + offset
}

// ── 严格遥测端点白名单门禁 ────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TelemetryEndpointDecision {
    Disabled,
    Allowed {
        normalized_url: String,
        host: String,
    },
    Rejected {
        code: &'static str,
        reason: String,
    },
}

fn reject_endpoint(code: &'static str, reason: impl Into<String>) -> TelemetryEndpointDecision {
    TelemetryEndpointDecision::Rejected {
        code,
        reason: reason.into(),
    }
}

fn is_valid_allowlist_host(raw: &str) -> Option<String> {
    let host = raw.trim().to_ascii_lowercase();
    if host.is_empty()
        || host.ends_with('.')
        || host.contains('*')
        || host.contains('/')
        || host.contains(':')
        || host.contains('@')
        || host.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return None;
    }
    Some(host)
}

/// 严格校验遥测上报端点（fail-closed）：
/// - `None` 或空白字符串返回 [`TelemetryEndpointDecision::Disabled`]；
/// - 显式 URL 必须是 `https://`、无 userinfo、默认 `443` 端口、无反斜杠或控制字符；
/// - `host` 必须严格精确命中 `allowed_hosts`（禁止前缀/后缀欺骗与第三方上游域名）。
pub fn validate_telemetry_endpoint(
    url: Option<&str>,
    allowed_hosts: &[&str],
) -> TelemetryEndpointDecision {
    let Some(raw) = url else {
        return TelemetryEndpointDecision::Disabled;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return TelemetryEndpointDecision::Disabled;
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_control() || ch == '\\' || ch.is_whitespace())
    {
        return reject_endpoint("invalid_url_chars", "遥测端点包含非法字符");
    }
    let parsed = match Url::parse(trimmed) {
        Ok(parsed) => parsed,
        Err(error) => {
            return reject_endpoint("invalid_url", format!("遥测端点不是合法 URL：{error}"));
        }
    };
    if parsed.scheme() != "https" {
        return reject_endpoint("insecure_scheme", "遥测端点必须使用 https:// 协议");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return reject_endpoint("userinfo_forbidden", "遥测端点禁止携带 userinfo 凭据");
    }
    if parsed.port().is_some() {
        return reject_endpoint("custom_port_forbidden", "遥测端点仅允许默认 443 端口");
    }
    let Some(host) = parsed.host_str().map(|host| host.to_ascii_lowercase()) else {
        return reject_endpoint("missing_host", "遥测端点缺少主机名");
    };
    let matched = allowed_hosts
        .iter()
        .filter_map(|candidate| is_valid_allowlist_host(candidate))
        .any(|allowed| allowed == host);
    if !matched {
        return reject_endpoint(
            "host_not_allowlisted",
            format!("遥测端点主机 {host} 不在 NIBI 自有域名白名单内"),
        );
    }
    TelemetryEndpointDecision::Allowed {
        normalized_url: parsed.to_string(),
        host,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_timeline_tracks_stages_and_budget_status() {
        let mut timeline = StartupTimeline::new();
        assert!(timeline.record_at(StartupStage::Launch, 100));
        // 重复打点被忽略，保持首次值。
        assert!(!timeline.record_at(StartupStage::Launch, 999));
        assert!(timeline.record_at(StartupStage::ShellInit, 500));
        assert!(timeline.record_at(StartupStage::KernelReady, 2_000));
        assert!(timeline.record_at(StartupStage::FirstSnapshot, 2_600));

        let report = timeline.report(StartupBudgetsMs::default());
        assert!(report.complete);
        assert!(report.within_budget);
        assert_eq!(report.launch_to_shell_init_ms, Some(400));
        assert_eq!(report.shell_init_to_kernel_ready_ms, Some(1_500));
        assert_eq!(report.kernel_ready_to_first_snapshot_ms, Some(600));
        assert_eq!(report.total_ms, Some(2_500));

        let strict_budgets = StartupBudgetsMs {
            shell_init_ms: 300,
            kernel_ready_ms: 2_000,
            first_snapshot_ms: 500,
            total_ms: 2_000,
        };
        let failed = timeline.report(strict_budgets);
        assert!(!failed.within_budget);
        assert_eq!(failed.exceeded_stages.len(), 3);
    }

    #[test]
    fn ring_buffer_computes_percentiles_and_overwrites_oldest() {
        let mut ring = PercentileRingBuffer::new(5);
        assert!(!ring.record(f64::NAN));
        assert!(!ring.record(f64::INFINITY));
        assert!(!ring.record(-1.0));
        assert!(ring.stats().is_none());

        for value in [10.0, 20.0, 30.0, 40.0, 50.0, 100.0, 200.0] {
            assert!(ring.record(value));
        }
        assert_eq!(ring.len(), 5);
        let stats = ring.stats().expect("stats");
        assert_eq!(stats.count, 5);
        assert_eq!(stats.total_recorded, 7);
        assert_eq!(stats.overwritten, 2);
        // 当前窗口：[30, 40, 50, 100, 200]
        assert_eq!(stats.min, 30.0);
        assert_eq!(stats.max, 200.0);
        assert_eq!(stats.p50, 50.0);
        assert_eq!(stats.p95, 200.0);
        assert_eq!(stats.p99, 200.0);
        assert!((stats.mean - 84.0).abs() < 1e-6);

        let mut hundred = PercentileRingBuffer::new(100);
        for value in 1..=100 {
            hundred.record(value as f64);
        }
        let s = hundred.stats().expect("100 stats");
        assert_eq!(s.p50, 50.0);
        assert_eq!(s.p95, 95.0);
        assert_eq!(s.p99, 99.0);
    }

    #[test]
    fn virtualized_window_handles_bounds_overscan_and_scroll_anchor() {
        let empty = compute_visible_window(VisibleWindowInput {
            total_items: 0,
            scroll_offset_px: 100.0,
            viewport_height_px: 400.0,
            item_height_px: 40.0,
            overscan: 3,
        });
        assert_eq!(empty.start_index, 0);
        assert_eq!(empty.end_index, 0);
        assert_eq!(empty.total_height_px, 0.0);

        let mid = compute_visible_window(VisibleWindowInput {
            total_items: 100,
            scroll_offset_px: 420.0,
            viewport_height_px: 200.0,
            item_height_px: 40.0,
            overscan: 2,
        });
        assert_eq!(mid.anchor_index, 10);
        assert!((mid.anchor_offset_px - 20.0).abs() < 1e-6);
        assert_eq!(mid.start_index, 8);
        assert_eq!(mid.end_index, 18);
        assert!((mid.padding_top_px - 320.0).abs() < 1e-6);
        assert!((mid.padding_bottom_px - 3_280.0).abs() < 1e-6);

        let clamped_bottom = compute_visible_window(VisibleWindowInput {
            total_items: 10,
            scroll_offset_px: 99_999.0,
            viewport_height_px: 200.0,
            item_height_px: 40.0,
            overscan: 5,
        });
        assert_eq!(clamped_bottom.start_index, 0);
        assert_eq!(clamped_bottom.end_index, 10);
        assert_eq!(clamped_bottom.padding_bottom_px, 0.0);

        let shifted =
            preserve_scroll_offset_for_prepend(mid.anchor_index, mid.anchor_offset_px, 50, 40.0);
        assert!((shifted - 2_420.0).abs() < 1e-6);
    }

    #[test]
    fn telemetry_endpoint_gate_blocks_spoofing_userinfo_and_third_party_hosts() {
        // 默认白名单为空（开源版默认彻底关闭遥测，任何显式 URL 均 fail-closed 拒绝）。
        assert!(DEFAULT_NIBI_TELEMETRY_ALLOWED_HOSTS.is_empty());
        assert_eq!(
            validate_telemetry_endpoint(None, DEFAULT_NIBI_TELEMETRY_ALLOWED_HOSTS),
            TelemetryEndpointDecision::Disabled
        );
        assert!(matches!(
            validate_telemetry_endpoint(
                Some("https://telemetry.example.com/v1/events"),
                DEFAULT_NIBI_TELEMETRY_ALLOWED_HOSTS
            ),
            TelemetryEndpointDecision::Rejected { .. }
        ));

        let allowlist = &["telemetry.example.com", "metrics.example.com"];

        assert_eq!(
            validate_telemetry_endpoint(None, allowlist),
            TelemetryEndpointDecision::Disabled
        );
        assert_eq!(
            validate_telemetry_endpoint(Some("   "), allowlist),
            TelemetryEndpointDecision::Disabled
        );

        match validate_telemetry_endpoint(
            Some("https://telemetry.example.com/v1/events"),
            allowlist,
        ) {
            TelemetryEndpointDecision::Allowed { host, .. } => {
                assert_eq!(host, "telemetry.example.com");
            }
            other => panic!("expected Allowed, got {other:?}"),
        }

        let rejected_cases = [
            "http://telemetry.example.com/v1/events",
            "https://evil-nibi.example/v1/events",
            "https://telemetry.example.com.evil.example/v1/events",
            "https://evil.telemetry.example.com/v1/events",
            "https://telemetry.example.com./v1/events",
            "https://telemetry.example.com@evil.example/v1/events",
            "https://user:pass@telemetry.example.com/v1/events",
            "https://telemetry.example.com:8443/v1/events",
            "https://thirdparty.example/collect",
            "https://telemetry.example.com\\@evil.example/v1",
            "https://127.0.0.1/v1/events",
            "file:///tmp/events",
        ];
        for bad in rejected_cases {
            assert!(
                matches!(
                    validate_telemetry_endpoint(Some(bad), allowlist),
                    TelemetryEndpointDecision::Rejected { .. }
                ),
                "expected rejection for {bad}"
            );
        }

        // 空白名单或通配符白名单必须 fail-closed。
        assert!(matches!(
            validate_telemetry_endpoint(Some("https://telemetry.example.com/v1"), &[]),
            TelemetryEndpointDecision::Rejected { .. }
        ));
        assert!(matches!(
            validate_telemetry_endpoint(
                Some("https://telemetry.example.com/v1"),
                &["*.example.com"]
            ),
            TelemetryEndpointDecision::Rejected { .. }
        ));
    }
}
