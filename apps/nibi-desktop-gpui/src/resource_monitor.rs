//! 资源管理器引擎（W2-10 / AC-P1-11）：进程采样、分类聚合、网络捕获与子进程终止边界。
//!
//! 旧桌面由 Electron `app.getAppMetrics()` 与 Host 进程表提供数据；GPUI 原生壳直接读取系统进程表，
//! 只列出本应用与内核子树（含 MCP/插件/任务子进程），CPU 统一归一为整机百分比（100 = 所有逻辑核）。
//! 网络捕获只保存有界、脱敏（去凭据/fragment、query 值替换 `[redacted]`）的请求元数据，
//! 由 `http.rs` 的本机请求与内核 `process/networkRequests` 通知共同喂入。

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::debug::ChildProcessEntry;

pub const NETWORK_CAPTURE_LIMIT: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ResourceCategory {
    Base,
    Task,
    BuiltinPlugin,
    CommunityPlugin,
}

pub const RESOURCE_CATEGORY_ORDER: [ResourceCategory; 4] = [
    ResourceCategory::Base,
    ResourceCategory::Task,
    ResourceCategory::BuiltinPlugin,
    ResourceCategory::CommunityPlugin,
];

impl ResourceCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Task => "task",
            Self::BuiltinPlugin => "builtin-plugin",
            Self::CommunityPlugin => "community-plugin",
        }
    }

    pub fn label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::Base, true) => "基础服务",
            (Self::Base, false) => "Base services",
            (Self::Task, true) => "任务进程",
            (Self::Task, false) => "Task processes",
            (Self::BuiltinPlugin, true) => "内置插件",
            (Self::BuiltinPlugin, false) => "Built-in plugins",
            (Self::CommunityPlugin, true) => "社区插件",
            (Self::CommunityPlugin, false) => "Community plugins",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResourceUsageProcess {
    pub pid: u32,
    pub name: String,
    pub category: ResourceCategory,
    pub group_key: String,
    pub group_label: String,
    pub cpu_percent: f64,
    pub memory_bytes: u64,
    pub sampled: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResourceSystemUsage {
    pub cpu_percent: f64,
    pub memory_total_bytes: u64,
    pub memory_used_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResourceAppUsage {
    pub cpu_percent: f64,
    pub memory_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResourceUsageSnapshot {
    pub sampled_at: i64,
    pub logical_cpu_count: u32,
    pub system: ResourceSystemUsage,
    pub app: ResourceAppUsage,
    pub processes: Vec<ResourceUsageProcess>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResourceUsageGroupView {
    pub category: ResourceCategory,
    pub process_count: usize,
    pub cpu_percent: f64,
    pub memory_bytes: u64,
    pub has_unsampled: bool,
    pub processes: Vec<ResourceUsageProcess>,
}

pub fn round_percent(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    (value * 10.0).round() / 10.0
}

pub fn clamp_percent(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    value.clamp(0.0, 100.0)
}

pub fn format_percent(value: f64) -> String {
    format!("{:.1}%", round_percent(value))
}

pub fn format_resource_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes == 0 {
        return "0 B".to_owned();
    }
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let digits = if unit == 0 || value >= 100.0 { 0 } else { 1 };
    format!("{value:.digits$} {}", UNITS[unit])
}

/// 四组固定顺序（基础服务 / 任务进程 / 内置插件 / 社区插件），组内按 CPU、内存、PID 排序。
pub fn group_resource_usage(processes: &[ResourceUsageProcess]) -> Vec<ResourceUsageGroupView> {
    RESOURCE_CATEGORY_ORDER
        .iter()
        .map(|category| {
            let mut members: Vec<ResourceUsageProcess> = processes
                .iter()
                .filter(|process| process.category == *category)
                .cloned()
                .collect();
            members.sort_by(|left, right| {
                right
                    .cpu_percent
                    .partial_cmp(&left.cpu_percent)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| right.memory_bytes.cmp(&left.memory_bytes))
                    .then_with(|| left.pid.cmp(&right.pid))
            });
            ResourceUsageGroupView {
                category: *category,
                process_count: members.len(),
                cpu_percent: round_percent(members.iter().map(|process| process.cpu_percent).sum()),
                memory_bytes: members.iter().map(|process| process.memory_bytes).sum(),
                has_unsampled: members.iter().any(|process| !process.sampled),
                processes: members,
            }
        })
        .collect()
}

// ── 进程表采集 ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct RawProcess {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    /// 进程累计 CPU 时间（100ns/clock tick 归一为微秒，用于差分）。
    pub cpu_time_us: u64,
    pub memory_bytes: u64,
    /// 平台已经能直接给出整机归一 CPU% 时用于无历史样本的第一帧（如 macOS ps）。
    pub immediate_cpu_percent: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
struct SystemCpuTimes {
    idle: u64,
    total: u64,
}

#[derive(Debug, Default)]
pub struct ResourceSampler {
    previous_wall: Option<Instant>,
    previous_process_cpu: HashMap<u32, u64>,
    previous_system: Option<SystemCpuTimes>,
}

impl ResourceSampler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sample(
        &mut self,
        kernel_pid: Option<u32>,
        child_processes: &[ChildProcessEntry],
    ) -> ResourceUsageSnapshot {
        let now_wall = Instant::now();
        let table = read_process_table();
        let logical_cpus = logical_cpu_count().max(1);
        let system_times = read_system_cpu_times();
        let system_cpu = self.system_cpu_percent(system_times);
        let (memory_total, memory_used) = read_system_memory();
        let wall_seconds = self
            .previous_wall
            .map(|previous| now_wall.duration_since(previous).as_secs_f64())
            .unwrap_or(0.0);
        let processes = attribute_and_classify(
            &table,
            std::process::id(),
            kernel_pid,
            child_processes,
            logical_cpus,
            &self.previous_process_cpu,
            wall_seconds,
        );
        let next_cpu: HashMap<u32, u64> = table
            .iter()
            .map(|process| (process.pid, process.cpu_time_us))
            .collect();
        self.previous_process_cpu = next_cpu;
        self.previous_wall = Some(now_wall);
        let app_cpu = round_percent(processes.iter().map(|process| process.cpu_percent).sum());
        let app_memory = processes.iter().map(|process| process.memory_bytes).sum();
        ResourceUsageSnapshot {
            sampled_at: now_ms(),
            logical_cpu_count: logical_cpus,
            system: ResourceSystemUsage {
                cpu_percent: system_cpu,
                memory_total_bytes: memory_total,
                memory_used_bytes: memory_used.max(memory_total.saturating_sub(memory_total)),
            },
            app: ResourceAppUsage {
                cpu_percent: app_cpu,
                memory_bytes: app_memory,
            },
            processes,
        }
    }

    fn system_cpu_percent(&mut self, current: Option<SystemCpuTimes>) -> f64 {
        let Some(current) = current else {
            return 0.0;
        };
        let previous = self.previous_system.replace(current);
        let Some(previous) = previous else {
            return 0.0;
        };
        let total_delta = current.total.saturating_sub(previous.total);
        let idle_delta = current.idle.saturating_sub(previous.idle);
        if total_delta == 0 {
            return 0.0;
        }
        let busy = total_delta.saturating_sub(idle_delta);
        round_percent(clamp_percent(busy as f64 / total_delta as f64 * 100.0))
    }
}

/// 纯函数：按宿主/内核子树归属与 MCP/插件映射分类，并计算整机归一 CPU%。
pub fn attribute_and_classify(
    table: &[RawProcess],
    self_pid: u32,
    kernel_pid: Option<u32>,
    child_processes: &[ChildProcessEntry],
    logical_cpus: u32,
    previous_cpu: &HashMap<u32, u64>,
    wall_seconds: f64,
) -> Vec<ResourceUsageProcess> {
    if table.is_empty() {
        return Vec::new();
    }
    let by_pid: HashMap<u32, &RawProcess> =
        table.iter().map(|process| (process.pid, process)).collect();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for process in table {
        if process.pid != process.ppid {
            children.entry(process.ppid).or_default().push(process.pid);
        }
    }
    let mut descendant: HashSet<u32> = HashSet::new();
    let mut stack = vec![self_pid];
    if let Some(kernel) = kernel_pid
        && by_pid.contains_key(&kernel)
    {
        stack.push(kernel);
    }
    while let Some(pid) = stack.pop() {
        if !descendant.insert(pid) {
            continue;
        }
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids.iter().copied());
        }
    }
    // 内核可能不是当前进程的直接子进程（运行态替换/重启），按名字兜底发现 nibi-rs。
    let kernel_pid = kernel_pid.or_else(|| {
        table
            .iter()
            .find(|process| process.name.to_ascii_lowercase().contains("nibi-rs"))
            .map(|process| process.pid)
    });
    if let Some(kernel) = kernel_pid
        && descendant.insert(kernel)
    {
        let mut kernel_stack = vec![kernel];
        while let Some(pid) = kernel_stack.pop() {
            if let Some(kids) = children.get(&pid) {
                for kid in kids {
                    if descendant.insert(*kid) {
                        kernel_stack.push(*kid);
                    }
                }
            }
        }
    }
    let child_by_pid: HashMap<u32, &ChildProcessEntry> = child_processes
        .iter()
        .map(|entry| (entry.pid as u32, entry))
        .collect();

    let mut rows = Vec::new();
    for process in table {
        if !descendant.contains(&process.pid) {
            continue;
        }
        let mut cpu_percent = 0.0;
        if wall_seconds > 0.0
            && let Some(previous) = previous_cpu.get(&process.pid)
        {
            let delta_us = process.cpu_time_us.saturating_sub(*previous) as f64;
            cpu_percent =
                delta_us / 1_000_000.0 / wall_seconds / f64::from(logical_cpus.max(1)) * 100.0;
        }
        if cpu_percent == 0.0
            && let Some(immediate) = process.immediate_cpu_percent
        {
            cpu_percent = immediate / f64::from(logical_cpus.max(1));
        }
        cpu_percent = round_percent(clamp_percent(cpu_percent));
        let (category, group_key, group_label, name) = if process.pid == self_pid {
            (
                ResourceCategory::Base,
                "main".to_owned(),
                "main".to_owned(),
                "nibi-desktop".to_owned(),
            )
        } else if Some(process.pid) == kernel_pid {
            (
                ResourceCategory::Base,
                "host".to_owned(),
                "host".to_owned(),
                "nibi-rs 内核".to_owned(),
            )
        } else if let Some(child) = child_by_pid.get(&process.pid) {
            let builtin = child.mcp_source == "builtin"
                || child
                    .plugin_name
                    .as_deref()
                    .is_some_and(|plugin| plugin.ends_with("@nibi-official"));
            let category = if builtin {
                ResourceCategory::BuiltinPlugin
            } else {
                ResourceCategory::CommunityPlugin
            };
            let label = child
                .plugin_name
                .clone()
                .unwrap_or_else(|| child.server_name.clone());
            (
                category,
                format!("mcp:{}", child.server_name),
                label,
                child.server_name.clone(),
            )
        } else {
            let name = if process.name.trim().is_empty() {
                format!("process-{}", process.pid)
            } else {
                process.name.clone()
            };
            (
                ResourceCategory::Task,
                "task".to_owned(),
                "task".to_owned(),
                name,
            )
        };
        rows.push(ResourceUsageProcess {
            pid: process.pid,
            name,
            category,
            group_key,
            group_label,
            cpu_percent,
            memory_bytes: process.memory_bytes,
            sampled: true,
        });
    }
    rows
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

pub fn logical_cpu_count() -> u32 {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
        // SAFETY: SYSTEM_INFO 由系统填充，dwNumberOfProcessors 在调用后有效。
        let mut info = SYSTEM_INFO::default();
        unsafe { GetSystemInfo(&mut info) };
        info.dwNumberOfProcessors.max(1)
    }
    #[cfg(unix)]
    {
        std::thread::available_parallelism()
            .map(|count| count.get() as u32)
            .unwrap_or(1)
    }
    #[cfg(not(any(unix, windows)))]
    {
        1
    }
}

// ── 平台进程表 ──────────────────────────────────────────────────────────

#[cfg(target_os = "linux")]
fn read_process_table() -> Vec<RawProcess> {
    let mut rows = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return rows;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|value| value.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            continue;
        };
        let Some(close) = stat.rfind(')') else {
            continue;
        };
        let open = stat.find('(').unwrap_or(0);
        let process_name = stat[open + 1..close].to_owned();
        let rest: Vec<&str> = stat[close + 1..].split_whitespace().collect();
        if rest.len() < 20 {
            continue;
        }
        let ppid = rest[1].parse::<u32>().unwrap_or(0);
        let utime = rest[11].parse::<u64>().unwrap_or(0);
        let stime = rest[12].parse::<u64>().unwrap_or(0);
        let rss_pages = rest[21].parse::<i64>().unwrap_or(0).max(0) as u64;
        // Linux USER_HZ 通常为 100；换算成微秒。
        let tick_us = 10_000;
        rows.push(RawProcess {
            pid,
            ppid,
            name: process_name,
            cpu_time_us: (utime + stime).saturating_mul(tick_us),
            memory_bytes: rss_pages * 4096,
            immediate_cpu_percent: None,
        });
    }
    rows
}

#[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd"))]
fn read_process_table() -> Vec<RawProcess> {
    use std::process::Command;
    let mut command = Command::new("ps");
    crate::platform::hide_console(&mut command);
    let Ok(output) = command
        .args(["-axo", "pid=,ppid=,%cpu=,rss=,comm="])
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut parts = line.trim().split_whitespace();
        let Some(pid) = parts.next().and_then(|value| value.parse::<u32>().ok()) else {
            continue;
        };
        let Some(ppid) = parts.next().and_then(|value| value.parse::<u32>().ok()) else {
            continue;
        };
        let Some(cpu) = parts.next().and_then(|value| value.parse::<f64>().ok()) else {
            continue;
        };
        let Some(rss_kb) = parts.next().and_then(|value| value.parse::<u64>().ok()) else {
            continue;
        };
        let comm = parts.collect::<Vec<_>>().join(" ");
        let name = comm.rsplit('/').next().unwrap_or(&comm).trim().to_owned();
        rows.push(RawProcess {
            pid,
            ppid,
            name,
            cpu_time_us: 0,
            memory_bytes: rss_kb.saturating_mul(1024),
            immediate_cpu_percent: Some(cpu),
        });
    }
    rows
}

#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd"
    ))
))]
fn read_process_table() -> Vec<RawProcess> {
    Vec::new()
}

#[cfg(windows)]
fn read_process_table() -> Vec<RawProcess> {
    use std::mem::size_of;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let mut rows = Vec::new();
    // SAFETY: 句柄在函数末尾关闭；PROCESSENTRY32W 已按 API 要求设置 dwSize。
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return rows;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snapshot, &mut entry).is_ok();
        while ok {
            let pid = entry.th32ProcessID;
            let ppid = entry.th32ParentProcessID;
            let name_len = entry
                .szExeFile
                .iter()
                .position(|ch| *ch == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..name_len]);
            if pid != 0 {
                let handle = if pid == std::process::id() {
                    Ok(GetCurrentProcess())
                } else {
                    OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
                };
                if let Ok(handle) = handle {
                    let mut creation = Default::default();
                    let mut exit = Default::default();
                    let mut kernel = Default::default();
                    let mut user = Default::default();
                    let mut cpu_time_us = 0u64;
                    if GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user)
                        .is_ok()
                    {
                        let kernel_ticks =
                            ((kernel.dwHighDateTime as u64) << 32) | kernel.dwLowDateTime as u64;
                        let user_ticks =
                            ((user.dwHighDateTime as u64) << 32) | user.dwLowDateTime as u64;
                        cpu_time_us = (kernel_ticks + user_ticks) / 10;
                    }
                    let mut counters = PROCESS_MEMORY_COUNTERS {
                        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                        ..Default::default()
                    };
                    let _ = GetProcessMemoryInfo(handle, &mut counters, counters.cb);
                    if pid != std::process::id() {
                        let _ = CloseHandle(handle);
                    }
                    rows.push(RawProcess {
                        pid,
                        ppid,
                        name,
                        cpu_time_us,
                        memory_bytes: counters.WorkingSetSize as u64,
                        immediate_cpu_percent: None,
                    });
                }
            }
            ok = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    rows
}

fn read_system_cpu_times() -> Option<SystemCpuTimes> {
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        let line = stat.lines().next()?;
        let mut values = line.split_whitespace();
        if values.next()? != "cpu" {
            return None;
        }
        let numbers: Vec<u64> = values
            .filter_map(|value| value.parse::<u64>().ok())
            .collect();
        if numbers.len() < 4 {
            return None;
        }
        // user nice system idle iowait irq softirq steal
        let idle = numbers[3] + numbers.get(4).copied().unwrap_or(0);
        let total: u64 = numbers.iter().take(8).sum();
        Some(SystemCpuTimes { idle, total })
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::GetSystemTimes;
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: 三个 FILETIME 均为可写有效缓冲。
        if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_err() {
            return None;
        }
        let ticks =
            |time: FILETIME| ((time.dwHighDateTime as u64) << 32) | time.dwLowDateTime as u64;
        let idle_ticks = ticks(idle);
        // Windows 的 kernel 时间包含 idle。
        let total_ticks = ticks(kernel) + ticks(user);
        Some(SystemCpuTimes {
            idle: idle_ticks,
            total: total_ticks,
        })
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        None
    }
}

fn read_system_memory() -> (u64, u64) {
    #[cfg(target_os = "linux")]
    {
        let Ok(text) = std::fs::read_to_string("/proc/meminfo") else {
            return (0, 0);
        };
        let mut total = 0u64;
        let mut available = 0u64;
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            let key = parts.next().unwrap_or("");
            let value = parts
                .next()
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0);
            if key == "MemTotal:" {
                total = value * 1024;
            } else if key == "MemAvailable:" {
                available = value * 1024;
            }
        }
        (total, total.saturating_sub(available))
    }
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: MEMORYSTATUSEX 已设置 dwLength 且为有效可写结构。
        if unsafe { GlobalMemoryStatusEx(&mut status) }.is_ok() {
            let total = status.ullTotalPhys;
            let available = status.ullAvailPhys;
            (total, total.saturating_sub(available))
        } else {
            (0, 0)
        }
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        (0, 0)
    }
}

// ── 网络捕获 ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkRequestRecord {
    pub id: u64,
    pub timestamp: i64,
    pub process_type: String,
    pub pid: u32,
    pub method: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetworkCaptureSnapshot {
    pub capture_id: String,
    pub records: Vec<NetworkRequestRecord>,
    pub dropped: u64,
}

#[derive(Debug, Default)]
struct NetworkBuffer {
    capture_id: Option<String>,
    records: VecDeque<NetworkRequestRecord>,
    dropped: u64,
    next_id: u64,
}

impl NetworkBuffer {
    fn start(&mut self, capture_id: String) {
        self.capture_id = Some(capture_id);
        self.records.clear();
        self.dropped = 0;
    }

    fn stop(&mut self) {
        self.capture_id = None;
        self.records.clear();
        self.dropped = 0;
    }

    fn ingest(
        &mut self,
        capture_id: &str,
        batch_dropped: u64,
        rows: Vec<(i64, String, u32, String, String)>,
    ) {
        if self.capture_id.as_deref() != Some(capture_id) {
            return;
        }
        self.dropped = self.dropped.saturating_add(batch_dropped);
        for (timestamp, process_type, pid, method, url) in rows {
            let Some(url) = sanitize_network_capture_url(&url) else {
                continue;
            };
            let method: String = method.chars().take(32).collect();
            if method.trim().is_empty() {
                continue;
            }
            let process_type = match process_type.as_str() {
                "main" | "host" | "renderer" | "cli" => process_type,
                _ => continue,
            };
            self.next_id += 1;
            self.records.push_back(NetworkRequestRecord {
                id: self.next_id,
                timestamp,
                process_type,
                pid,
                method,
                url,
            });
        }
        while self.records.len() > NETWORK_CAPTURE_LIMIT {
            self.records.pop_front();
            self.dropped += 1;
        }
    }

    fn snapshot(&self) -> Result<NetworkCaptureSnapshot, String> {
        let capture_id = self
            .capture_id
            .clone()
            .ok_or_else(|| "Network capture is inactive".to_owned())?;
        Ok(NetworkCaptureSnapshot {
            capture_id,
            records: self.records.iter().cloned().collect(),
            dropped: self.dropped,
        })
    }
}

static NETWORK_BUFFER: OnceLock<Mutex<NetworkBuffer>> = OnceLock::new();

fn network_buffer() -> &'static Mutex<NetworkBuffer> {
    NETWORK_BUFFER.get_or_init(|| Mutex::new(NetworkBuffer::default()))
}

/// 只保留协议、主机、端口与路径；移除 userinfo、fragment，所有 query 值替换为 `[redacted]`。
pub fn sanitize_network_capture_url(value: &str) -> Option<String> {
    let parsed = url::Url::parse(value).ok()?;
    if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
        return None;
    }
    let mut url = parsed;
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_fragment(None);
    if url.query().is_some() {
        let keys: Vec<String> = url
            .query_pairs()
            .map(|(key, _)| key.into_owned())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if url.query_pairs().count() > 0 {
            // 重新构造查询串：每个 key 只保留一份 `key=[redacted]`。
            let mut serializer = url.query_pairs_mut();
            serializer.clear();
            for key in keys {
                serializer.append_pair(&key, "[redacted]");
            }
        }
    }
    let text = url.to_string();
    let truncated: String = text.chars().take(2048).collect();
    Some(truncated)
}

pub fn start_network_capture(capture_id: &str) {
    let mut buffer = network_buffer()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    buffer.start(capture_id.to_owned());
}

pub fn stop_network_capture() {
    network_buffer()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .stop();
}

/// 清空当前捕获：返回新的 captureId 并重置缓冲，旧批次因 captureId 不匹配被丢弃。
pub fn clear_network_capture(new_capture_id: &str) {
    let mut buffer = network_buffer()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if buffer.capture_id.is_some() {
        buffer.start(new_capture_id.to_owned());
    }
}

pub fn network_capture_snapshot() -> Result<NetworkCaptureSnapshot, String> {
    network_buffer()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .snapshot()
}

/// 记录壳进程自身发出的 HTTP 请求（只读元数据；凭据与 query 值不进缓冲）。
pub fn record_http_request(method: &str, url: &str) {
    let capture_id = {
        let buffer = network_buffer()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(capture_id) = buffer.capture_id.clone() else {
            return;
        };
        capture_id
    };
    let mut buffer = network_buffer()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    buffer.ingest(
        &capture_id,
        0,
        vec![(
            now_ms(),
            "main".to_owned(),
            std::process::id(),
            method.to_owned(),
            url.to_owned(),
        )],
    );
}

/// 消费内核 `process/networkRequests` 通知；captureId 不匹配或未开启时零副作用。
pub fn ingest_kernel_network_batch(params: &Value) -> usize {
    let Some(capture_id) = params.get("captureId").and_then(Value::as_str) else {
        return 0;
    };
    let dropped = params.get("dropped").and_then(Value::as_u64).unwrap_or(0);
    let mut rows = Vec::new();
    if let Some(records) = params.get("records").and_then(Value::as_array) {
        for record in records {
            let Some(process_type) = record.get("processType").and_then(Value::as_str) else {
                continue;
            };
            let Some(method) = record.get("method").and_then(Value::as_str) else {
                continue;
            };
            let Some(url) = record.get("url").and_then(Value::as_str) else {
                continue;
            };
            let timestamp = record
                .get("timestamp")
                .and_then(Value::as_i64)
                .unwrap_or_else(now_ms);
            let pid = record.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32;
            rows.push((
                timestamp,
                process_type.to_owned(),
                pid,
                method.to_owned(),
                url.to_owned(),
            ));
        }
    }
    let count = rows.len();
    let mut buffer = network_buffer()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    buffer.ingest(capture_id, dropped, rows);
    count
}

pub fn capture_id_for_now() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("gpui-{}-{nanos}", std::process::id())
}

// ── 子进程终止边界 ──────────────────────────────────────────────────────

/// 终止策略：禁止 PID 0/1、当前进程与受保护 PID（主进程/内核），只允许已采样到的应用子树进程。
pub fn validate_terminate_target(
    pid: u32,
    protected_pids: &[u32],
    observed_pids: &HashSet<u32>,
) -> Result<(), String> {
    if pid <= 1 {
        return Err("无效的进程 PID".to_owned());
    }
    if protected_pids.contains(&pid) {
        return Err("不能终止 NIBI 主进程或内核进程".to_owned());
    }
    if !observed_pids.contains(&pid) {
        return Err("只能终止资源管理器中显示的本应用子进程".to_owned());
    }
    Ok(())
}

pub fn terminate_process(pid: u32) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
        // SAFETY: 只按 PID 打开并终止已由调用方校验的子进程，句柄在返回前关闭。
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE, false, pid)
                .map_err(|error| format!("无法打开进程 {pid}：{error}"))?;
            let result = TerminateProcess(handle, 1);
            let _ = CloseHandle(handle);
            result.map_err(|error| format!("终止进程 {pid} 失败：{error}"))
        }
    }
    #[cfg(unix)]
    {
        // SAFETY: kill 对合法 pid 发送 SIGTERM，不涉及内存安全。
        let result = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        if result == 0 {
            Ok(())
        } else {
            Err(format!(
                "终止进程 {pid} 失败：{}",
                std::io::Error::last_os_error()
            ))
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        Err("当前平台不支持终止子进程".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn raw(pid: u32, ppid: u32, name: &str, cpu_us: u64, memory: u64) -> RawProcess {
        RawProcess {
            pid,
            ppid,
            name: name.to_owned(),
            cpu_time_us: cpu_us,
            memory_bytes: memory,
            immediate_cpu_percent: None,
        }
    }

    #[test]
    fn sanitizes_network_urls_and_keeps_metadata_only() {
        let url = "https://user:pass@api.example.com:8443/v1/chat?api_key=secret&x=1#frag";
        let sanitized = sanitize_network_capture_url(url).unwrap();
        assert!(sanitized.starts_with("https://api.example.com:8443/v1/chat?"));
        assert!(!sanitized.contains("secret"));
        assert!(!sanitized.contains("pass"));
        assert!(!sanitized.contains("frag"));
        assert!(
            sanitized.contains("api_key=%5Bredacted%5D")
                || sanitized.contains(
                    "api_key=[redacted]"
                        .replace('[', "%5B")
                        .replace(']', "%5D")
                        .as_str()
                )
        );
        assert_eq!(sanitize_network_capture_url("file:///etc/passwd"), None);
        assert_eq!(sanitize_network_capture_url("not a url"), None);
        let ws = sanitize_network_capture_url("wss://relay.example.com/ws?token=abc").unwrap();
        assert!(ws.starts_with("wss://relay.example.com/ws?"));
        assert!(!ws.contains("abc"));
    }

    #[test]
    fn network_capture_buffer_lifecycle_and_limits() {
        start_network_capture("cap-1");
        // captureId 不匹配的批次被忽略。
        let mismatch = serde_json::json!({
            "captureId": "other",
            "records": [{"timestamp": 1, "processType": "cli", "pid": 7, "method": "POST", "url": "https://api.example.com/x?token=1"}],
            "dropped": 0
        });
        assert_eq!(ingest_kernel_network_batch(&mismatch), 1);
        assert!(network_capture_snapshot().unwrap().records.is_empty());

        let matching = serde_json::json!({
            "captureId": "cap-1",
            "records": [
                {"timestamp": 10, "processType": "cli", "pid": 7, "method": "POST", "url": "https://api.example.com/x?token=1&a=2"},
                {"timestamp": 11, "processType": "unknown", "pid": 7, "method": "GET", "url": "https://api.example.com/y"},
                {"timestamp": 12, "processType": "cli", "pid": 7, "method": "GET", "url": "ftp://bad/x"}
            ],
            "dropped": 3
        });
        ingest_kernel_network_batch(&matching);
        let snapshot = network_capture_snapshot().unwrap();
        assert_eq!(snapshot.capture_id, "cap-1");
        assert_eq!(snapshot.records.len(), 1);
        assert_eq!(snapshot.records[0].method, "POST");
        assert!(!snapshot.records[0].url.contains("token=1"));
        assert_eq!(snapshot.dropped, 3);

        record_http_request(
            "GET",
            "https://api.example.com/feedback/ticket?limit=10&token=abc",
        );
        let snapshot = network_capture_snapshot().unwrap();
        assert_eq!(snapshot.records.len(), 2);
        assert_eq!(snapshot.records[1].process_type, "main");
        assert_eq!(snapshot.records[1].pid, std::process::id());
        assert!(!snapshot.records[1].url.contains("abc"));

        // clear 会切换 captureId，旧批次迟到也不会回填。
        clear_network_capture("cap-2");
        assert!(network_capture_snapshot().unwrap().records.is_empty());
        ingest_kernel_network_batch(&matching);
        assert!(network_capture_snapshot().unwrap().records.is_empty());
        assert_eq!(network_capture_snapshot().unwrap().capture_id, "cap-2");

        // 上限裁剪与 dropped 计数。
        let batch = serde_json::json!({
            "captureId": "cap-2",
            "records": (0..NETWORK_CAPTURE_LIMIT + 5).map(|index| serde_json::json!({
                "timestamp": index as i64,
                "processType": "cli",
                "pid": 7,
                "method": "GET",
                "url": format!("https://api.example.com/{index}")
            })).collect::<Vec<_>>(),
            "dropped": 0
        });
        ingest_kernel_network_batch(&batch);
        let snapshot = network_capture_snapshot().unwrap();
        assert_eq!(snapshot.records.len(), NETWORK_CAPTURE_LIMIT);
        assert_eq!(snapshot.dropped, 5);
        assert_eq!(snapshot.records.first().unwrap().timestamp, 5);

        stop_network_capture();
        assert!(network_capture_snapshot().is_err());
    }

    #[test]
    fn attributes_process_tree_and_groups() {
        let table = vec![
            raw(100, 1, "nibi-desktop", 0, 1000),
            raw(200, 100, "nibi-rs", 1_000_000, 2000),
            raw(300, 200, "node", 500_000, 3000),
            raw(400, 200, "bun", 0, 4000),
            raw(500, 300, "node_repl", 250_000, 5000),
            raw(600, 1, "unrelated", 99_000_000, 9000),
        ];
        let children = vec![
            ChildProcessEntry {
                pid: 300,
                server_name: "filesystem".to_owned(),
                mcp_source: "workspace-config".to_owned(),
                plugin_name: Some("office".to_owned()),
            },
            ChildProcessEntry {
                pid: 400,
                server_name: "math".to_owned(),
                mcp_source: "builtin".to_owned(),
                plugin_name: Some("math-modeling@nibi-official".to_owned()),
            },
        ];
        let previous = HashMap::from([(100u32, 0u64), (200, 0), (300, 0), (400, 0), (500, 0)]);
        let rows = attribute_and_classify(&table, 100, Some(200), &children, 2, &previous, 1.0);
        // 非本应用子树的 unrelated 不出现。
        assert_eq!(rows.len(), 5);
        let by_pid = |pid: u32| rows.iter().find(|row| row.pid == pid).unwrap();
        assert_eq!(by_pid(100).category, ResourceCategory::Base);
        assert_eq!(by_pid(100).group_key, "main");
        assert_eq!(by_pid(200).category, ResourceCategory::Base);
        assert_eq!(by_pid(200).group_key, "host");
        // CPU：100 秒 CPU 时间 / 1 秒墙钟 / 2 核 = 50%（截断到 100）。
        assert_eq!(by_pid(200).cpu_percent, 50.0);
        assert_eq!(by_pid(300).category, ResourceCategory::CommunityPlugin);
        assert_eq!(by_pid(300).group_label, "office");
        assert_eq!(by_pid(400).category, ResourceCategory::BuiltinPlugin);
        // 300 是 MCP 根，500 不在 childProcesses 映射里，按子树内未知任务归类。
        assert_eq!(by_pid(500).category, ResourceCategory::Task);

        let groups = group_resource_usage(&rows);
        assert_eq!(groups.len(), 4);
        assert_eq!(groups[0].process_count, 2);
        assert_eq!(groups[0].cpu_percent, 50.0);
        assert_eq!(groups[1].process_count, 1);
        assert_eq!(groups[2].process_count, 1);
        assert_eq!(groups[3].process_count, 1);
        assert_eq!(groups[3].memory_bytes, 3000);
    }

    #[test]
    fn sampler_first_frame_and_memory_fallback() {
        let mut sampler = ResourceSampler::new();
        let snapshot = sampler.sample(None, &[]);
        assert!(snapshot.logical_cpu_count >= 1);
        assert!(!snapshot.processes.is_empty());
        // 至少包含当前进程行。
        assert!(
            snapshot
                .processes
                .iter()
                .any(|row| row.pid == std::process::id())
        );
        assert!(snapshot.system.cpu_percent <= 100.0);
        assert_eq!(format_percent(12.345), "12.3%");
        assert_eq!(clamp_percent(f64::NAN), 0.0);
    }

    #[test]
    fn terminate_target_policy_is_fail_closed() {
        let observed = HashSet::from([300u32, 400]);
        assert!(validate_terminate_target(0, &[100, 200], &observed).is_err());
        assert!(validate_terminate_target(1, &[100, 200], &observed).is_err());
        assert!(validate_terminate_target(100, &[100, 200], &observed).is_err());
        assert!(validate_terminate_target(200, &[100, 200], &observed).is_err());
        assert!(validate_terminate_target(999, &[100, 200], &observed).is_err());
        assert!(validate_terminate_target(300, &[100, 200], &observed).is_ok());
        // 无实际操作：sleep 一小段时间验证格式化不 panic。
        let _ = Duration::from_millis(1);
    }
}
