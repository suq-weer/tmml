//! 游戏进程性能采样与设备摘要。
//!
//! 设计约束：
//! - **只采样当前会话对应的 Minecraft 进程**：命令只接受会话编号，PID 由
//!   `launcher::running_pid` 从启动器维护的会话表解析（不信任前端传入的 PID）。
//!   每次采样只读取该进程的数据，开销与机器上的进程数量无关。
//! - **指标语义明确**：CPU / 内存 / GPU 都是「游戏进程」指标；设备摘要中的内存/核心数是「系统」信息。
//! - **GPU 不伪造**：Linux 读取 `/proc/<pid>/fdinfo` 的 DRM 引擎计时（按进程），
//!   Windows 读取 PDH `GPU Engine` 计数器（按进程）；不可用或不支持的平台明确返回
//!   `gpuStatus = "unavailable"` 与原因，绝不以 0% 冒充真实读数。
//! - **隐私**：设备摘要只包含白名单字段（系统名称/架构/CPU 型号/核心数/内存总量/显卡型号），
//!   不包含用户名、主机名、IP、路径、进程命令行、可执行文件路径或任何设备标识符。

use std::{
    sync::{LazyLock, Mutex},
    time::Duration,
};

use serde::Serialize;

/// 两次采样相隔超过该值时丢弃旧基线。用户切走标签页/隐藏窗口期间前端会停止采样，
/// 恢复后第一帧应显示“采样中”，而不是把整段暂停时间内的平均占用冒充当前值。
const MAX_BASELINE_GAP: Duration = Duration::from_secs(10);

/// 已结束进程的采样状态保留上限，超过该时间后清理，避免长期运行积累。
const PRUNE_AFTER: Duration = Duration::from_secs(30);

/// 缓存条目数上限（同时运行的实例极少超过此值）。
const MAX_TRACKED_PROCESSES: usize = 8;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSummary {
    /// 操作系统名称/版本（如 `Linux (Ubuntu 24.04)`），不包含主机名。
    pub os: String,
    /// 处理器架构（如 `x86_64`）。
    pub arch: String,
    /// CPU 型号（仅品牌字符串），不可用时为 `null`。
    pub cpu_model: Option<String>,
    /// 物理核心数，平台不可查时为 `null`。
    pub physical_cores: Option<u32>,
    /// 逻辑核心数（系统可见 CPU 数）。
    pub logical_cores: u32,
    /// 物理内存总量（字节，系统级）。
    pub total_memory_bytes: u64,
    /// 显卡型号（仅无标识符的名称），不可无标识获取时为 `null`。
    pub gpu_name: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GpuStatus {
    /// 已取得本进程的 GPU 占用读数。
    Ready,
    /// 已建立基线，下一次采样起返回读数（首次采样）。
    Warming,
    /// 当前平台/驱动/进程不提供按进程的 GPU 占用信息，见 `gpu_reason`。
    Unavailable,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GamePerformanceSample {
    /// 本次读数覆盖的时间区间（毫秒）；CPU / GPU 百分比均是该区间的平均值。
    /// 首次采样或暂停恢复后的基线帧为 0。
    pub interval_ms: u64,
    /// 游戏进程 CPU 占用：相对单个逻辑核心的百分比（多线程可超过 100）。
    /// 首次采样（尚无基线）时为 `null`，前端显示“采样中”。
    pub process_cpu_percent: Option<f32>,
    /// 游戏进程常驻内存（RSS，字节）。
    pub process_memory_bytes: Option<u64>,
    /// 游戏进程 GPU 占用百分比；`gpu_status` 非 `ready` 时为 `null`。
    pub process_gpu_percent: Option<f32>,
    /// GPU 采样状态。
    pub gpu_status: GpuStatus,
    /// `gpu_status == unavailable` 时的可展示原因（不含路径/标识符）。
    pub gpu_reason: Option<String>,
}

/// 单次进程采样结果（内部使用）。
pub(crate) struct ProcessReading {
    pub(crate) interval_ms: u64,
    pub(crate) cpu_percent: Option<f32>,
    pub(crate) memory_bytes: Option<u64>,
}

/// GPU 单次采样结果（内部使用）。
pub(crate) enum GpuReading {
    Percent(f32),
    Warming,
    Unavailable(&'static str),
}

fn round1(value: f64) -> f32 {
    let value = if value.is_finite() { value.max(0.0) } else { 0.0 };
    ((value * 10.0).round() / 10.0) as f32
}

/// CPU 百分比：区间内消耗的 CPU tick / 区间时长。相对单核，多线程可超过 100。
fn cpu_percent_from_ticks(delta_ticks: u64, ticks_per_sec: u64, elapsed: Duration) -> Option<f32> {
    if ticks_per_sec == 0 || elapsed.is_zero() {
        return None;
    }
    let elapsed_ticks = elapsed.as_secs_f64() * ticks_per_sec as f64;
    if elapsed_ticks <= 0.0 {
        return None;
    }
    Some(round1(delta_ticks as f64 / elapsed_ticks * 100.0))
}

/// GPU 百分比：区间内 GPU 引擎忙碌纳秒 / 区间墙钟纳秒。上限 100。
fn gpu_percent_from_nanos(delta_nanos: u64, elapsed: Duration) -> Option<f32> {
    let elapsed_nanos = elapsed.as_nanos();
    if elapsed_nanos == 0 {
        return None;
    }
    let percent = (delta_nanos as f64 / elapsed_nanos as f64 * 100.0).clamp(0.0, 100.0);
    Some(round1(percent))
}

fn prune_entries<K, V>(entries: &mut std::collections::HashMap<K, V>, sampled_at: impl Fn(&V) -> std::time::Instant) {
    if entries.len() > MAX_TRACKED_PROCESSES {
        entries.retain(|_, value| sampled_at(value).elapsed() < PRUNE_AFTER);
    }
}

// | Linux：直接用 /proc/<pid> 的最小文件集合，避免每次枚举全机进程 |

#[cfg(target_os = "linux")]
mod linux_impl {
    use std::{
        collections::HashMap,
        fs,
        time::Instant,
    };

    use super::{
        cpu_percent_from_ticks, gpu_percent_from_nanos, prune_entries, GpuReading, ProcessReading,
        MAX_BASELINE_GAP,
    };

    const SC_CLK_TCK: i32 = 2;
    const SC_PAGESIZE: i32 = 30;

    extern "C" {
        fn sysconf(name: i32) -> i64;
    }

    fn sysconf_positive(name: i32, fallback: u64) -> u64 {
        let value = unsafe { sysconf(name) };
        if value > 0 {
            value as u64
        } else {
            fallback
        }
    }

    /// `/proc/<pid>/stat` 中我们关心的字段。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct ProcStat {
        cpu_ticks: u64,
        start_ticks: u64,
        rss_pages: u64,
        zombie: bool,
    }

    /// 解析 `/proc/<pid>/stat`。comm 字段可能包含空格与右括号，因此必须以最后一个 `)` 定位后续字段。
    fn parse_proc_stat(text: &str) -> Option<ProcStat> {
        let close = text.rfind(')')?;
        let rest = text.get(close + 1..)?.trim_start();
        let fields: Vec<&str> = rest.split_whitespace().collect();
        if fields.len() < 22 {
            return None;
        }
        let state = fields[0].as_bytes().first().copied()?;
        let utime: u64 = fields[11].parse().ok()?;
        let stime: u64 = fields[12].parse().ok()?;
        let starttime: u64 = fields[19].parse().ok()?;
        let rss_pages: i64 = fields[21].parse().ok()?;
        Some(ProcStat {
            cpu_ticks: utime.saturating_add(stime),
            start_ticks: starttime,
            rss_pages: rss_pages.max(0) as u64,
            zombie: state == b'Z',
        })
    }

    struct ProcessEntry {
        start_ticks: u64,
        cpu_ticks: u64,
        sampled_at: Instant,
    }

    pub(in crate::performance) struct ProcessSampler {
        entries: HashMap<u32, ProcessEntry>,
        ticks_per_sec: u64,
        page_size: u64,
    }

    impl ProcessSampler {
        pub(super) fn new() -> Self {
            Self {
                entries: HashMap::new(),
                ticks_per_sec: sysconf_positive(SC_CLK_TCK, 100),
                page_size: sysconf_positive(SC_PAGESIZE, 4096),
            }
        }

        pub(super) fn sample(&mut self, pid: u32) -> Result<ProcessReading, String> {
            let dead = || "游戏进程已退出或无法读取进程状态".to_string();
            let text = fs::read_to_string(format!("/proc/{pid}/stat")).map_err(|_| dead())?;
            let stat = parse_proc_stat(&text).ok_or_else(dead)?;
            if stat.zombie {
                self.entries.remove(&pid);
                return Err(dead());
            }

            let now = Instant::now();
            let mut cpu_percent = None;
            let mut interval_ms = 0;
            if let Some(previous) = self.entries.remove(&pid) {
                // starttime 不同说明 PID 已被复用，旧基线不可用。
                if previous.start_ticks == stat.start_ticks {
                    if let Some(elapsed) = now.checked_duration_since(previous.sampled_at) {
                        if !elapsed.is_zero() && elapsed <= MAX_BASELINE_GAP {
                            interval_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
                            let delta_ticks = stat.cpu_ticks.saturating_sub(previous.cpu_ticks);
                            cpu_percent =
                                cpu_percent_from_ticks(delta_ticks, self.ticks_per_sec, elapsed);
                        }
                    }
                }
            }
            prune_entries(&mut self.entries, |entry| entry.sampled_at);
            self.entries.insert(
                pid,
                ProcessEntry {
                    start_ticks: stat.start_ticks,
                    cpu_ticks: stat.cpu_ticks,
                    sampled_at: now,
                },
            );

            Ok(ProcessReading {
                interval_ms,
                cpu_percent,
                memory_bytes: Some(stat.rss_pages.saturating_mul(self.page_size)),
            })
        }
    }

    /// 驱动暴露的 3D/图形引擎名。Minecraft 的渲染负载主要在 gfx / render / gpu / gr 引擎上。
    fn is_3d_engine(name: &str) -> bool {
        matches!(
            name,
            "gfx" | "render" | "gpu" | "gr" | "fragment" | "vertex-tiler"
        )
    }

    enum EngineRead {
        Found(u64),
        NoGpuContext,
        CannotRead,
    }

    /// 读取进程所有 DRM fd 的 3D 引擎忙碌累计纳秒数。
    fn read_engine_nanos(pid: u32) -> EngineRead {
        let fd_dir = format!("/proc/{pid}/fd");
        let entries = match fs::read_dir(&fd_dir) {
            Ok(entries) => entries,
            Err(_) => return EngineRead::CannotRead,
        };
        let mut total: u64 = 0;
        let mut found = false;
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(fd) = file_name.to_str() else {
                continue;
            };
            if fd.is_empty() || !fd.bytes().all(|byte| byte.is_ascii_digit()) {
                continue;
            }
            let Ok(target) = fs::read_link(entry.path()) else {
                continue;
            };
            if !target.to_string_lossy().starts_with("/dev/dri/") {
                continue;
            }
            let Ok(info) = fs::read_to_string(format!("/proc/{pid}/fdinfo/{fd}")) else {
                continue;
            };
            for line in info.lines() {
                let Some(rest) = line.strip_prefix("drm-engine-") else {
                    continue;
                };
                let Some((engine, value)) = rest.split_once(':') else {
                    continue;
                };
                if !is_3d_engine(engine) {
                    continue;
                }
                let Some(nanos) = value
                    .trim()
                    .strip_suffix("ns")
                    .map(str::trim)
                    .and_then(|raw| raw.parse::<u64>().ok())
                else {
                    continue;
                };
                total = total.saturating_add(nanos);
                found = true;
            }
        }
        if found {
            EngineRead::Found(total)
        } else {
            EngineRead::NoGpuContext
        }
    }

    struct GpuEntry {
        engine_nanos: u64,
        sampled_at: Instant,
    }

    pub(in crate::performance) struct GpuSampler {
        entries: HashMap<u32, GpuEntry>,
    }

    impl GpuSampler {
        pub(super) fn new() -> Self {
            Self {
                entries: HashMap::new(),
            }
        }

        pub(super) fn sample(&mut self, pid: u32) -> GpuReading {
            match read_engine_nanos(pid) {
                EngineRead::CannotRead => {
                    self.entries.remove(&pid);
                    GpuReading::Unavailable("无法读取该进程的 GPU 占用信息")
                }
                EngineRead::NoGpuContext => {
                    self.entries.remove(&pid);
                    GpuReading::Unavailable("未检测到该进程的 GPU 占用信息（驱动未提供按进程统计或未使用硬件渲染）")
                }
                EngineRead::Found(nanos) => {
                    let now = Instant::now();
                    let mut reading = GpuReading::Warming;
                    if let Some(previous) = self.entries.remove(&pid) {
                        if let Some(elapsed) = now.checked_duration_since(previous.sampled_at) {
                            if !elapsed.is_zero() && elapsed <= MAX_BASELINE_GAP {
                                if let Some(percent) = nanos
                                    .checked_sub(previous.engine_nanos)
                                    .and_then(|delta| gpu_percent_from_nanos(delta, elapsed))
                                {
                                    reading = GpuReading::Percent(percent);
                                }
                            }
                        }
                    }
                    prune_entries(&mut self.entries, |entry| entry.sampled_at);
                    self.entries.insert(
                        pid,
                        GpuEntry {
                            engine_nanos: nanos,
                            sampled_at: now,
                        },
                    );
                    reading
                }
            }
        }
    }

    pub(super) fn gpu_name() -> Option<String> {
        // 仅 NVIDIA 专有驱动提供稳定的型号文件（只取 Model 行，不含 UUID/路径）。
        let dir = fs::read_dir("/proc/driver/nvidia/gpus").ok()?;
        for entry in dir.flatten() {
            let information = entry.path().join("information");
            let Ok(text) = fs::read_to_string(information) else {
                continue;
            };
            for line in text.lines() {
                if let Some(model) = line.strip_prefix("Model:") {
                    let model = model.trim();
                    if !model.is_empty() {
                        return Some(model.to_string());
                    }
                }
            }
        }
        None
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::time::Duration;

        #[test]
        fn parses_comm_with_spaces_and_parentheses() {
            let text = "4242 (java (Minecraft) worker) S 1 4242 4242 0 -1 4194560 100 0 0 0 11 22 0 0 20 0 12 0 777 1000000 9 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 17 3 0 0 0 0 0 0 0 0";
            let parsed = parse_proc_stat(text).expect("stat should parse");
            assert_eq!(parsed.cpu_ticks, 33);
            assert_eq!(parsed.start_ticks, 777);
            assert_eq!(parsed.rss_pages, 9);
            assert!(!parsed.zombie);
        }

        #[test]
        fn parses_zombie_state() {
            let text = "7 (game) Z 1 7 7 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 5 0 0";
            let parsed = parse_proc_stat(text).expect("stat should parse");
            assert!(parsed.zombie);
            assert_eq!(parsed.start_ticks, 5);
        }

        #[test]
        fn rejects_short_or_malformed_stat() {
            assert!(parse_proc_stat("").is_none());
            assert!(parse_proc_stat("1 (java) S 1 2").is_none());
            assert!(parse_proc_stat("missing parens").is_none());
        }

        #[test]
        fn cpu_percent_is_relative_to_one_core() {
            let one_core = cpu_percent_from_ticks(100, 100, Duration::from_secs(1)).unwrap();
            assert_eq!(one_core, 100.0);
            let two_cores = cpu_percent_from_ticks(200, 100, Duration::from_secs(1)).unwrap();
            assert_eq!(two_cores, 200.0);
            let half = cpu_percent_from_ticks(50, 100, Duration::from_secs(1)).unwrap();
            assert_eq!(half, 50.0);
            assert!(cpu_percent_from_ticks(1, 100, Duration::ZERO).is_none());
            assert!(cpu_percent_from_ticks(1, 0, Duration::from_secs(1)).is_none());
        }

        #[test]
        fn gpu_percent_is_busy_time_fraction_and_clamped() {
            let value = gpu_percent_from_nanos(500_000_000, Duration::from_secs(1)).unwrap();
            assert_eq!(value, 50.0);
            let capped = gpu_percent_from_nanos(2_000_000_000, Duration::from_secs(1)).unwrap();
            assert_eq!(capped, 100.0);
            let zero = gpu_percent_from_nanos(0, Duration::from_secs(1)).unwrap();
            assert_eq!(zero, 0.0);
            assert!(gpu_percent_from_nanos(1, Duration::ZERO).is_none());
        }

        #[test]
        fn samples_current_process_for_cpu_and_memory() {
            let pid = std::process::id();
            let mut sampler = ProcessSampler::new();
            // 基线帧：CPU 尚无区间，内存可读。
            let first = sampler.sample(pid).expect("baseline sample");
            assert!(first.cpu_percent.is_none());
            assert!(first.memory_bytes.unwrap_or(0) > 0);
            // 忙等一会儿，制造可测量的 CPU 区间。
            let start = Instant::now();
            let mut spin = 0u64;
            while start.elapsed() < Duration::from_millis(250) {
                spin = spin.wrapping_add(1);
            }
            std::hint::black_box(spin);
            let second = sampler.sample(pid).expect("second sample");
            assert!(second.interval_ms >= 200);
            let cpu = second.cpu_percent.expect("cpu should be ready on second sample");
            assert!(cpu.is_finite() && cpu >= 0.0);
            assert!(second.memory_bytes.unwrap_or(0) > 0);
        }

        #[test]
        fn sampling_dead_pid_returns_error() {
            let mut sampler = ProcessSampler::new();
            let result = sampler.sample(4_000_000_000);
            assert!(result.is_err());
        }
    }
}

// | 非 Linux（Windows / macOS）：sysinfo 选择性刷新单个 PID |

#[cfg(not(target_os = "linux"))]
mod sysinfo_impl {
    use std::{
        collections::HashMap,
        time::Instant,
    };

    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

    use super::{prune_entries, ProcessReading, MAX_BASELINE_GAP};

    struct Entry {
        start_time: u64,
        sampled_at: Instant,
    }

    pub(in crate::performance) struct ProcessSampler {
        system: System,
        entries: HashMap<u32, Entry>,
    }

    impl ProcessSampler {
        pub(super) fn new() -> Self {
            Self {
                system: System::new(),
                entries: HashMap::new(),
            }
        }

        pub(super) fn sample(&mut self, pid: u32) -> Result<ProcessReading, String> {
            let dead = || "游戏进程已退出或无法读取进程状态".to_string();
            let now = Instant::now();
            let pid_key = Pid::from_u32(pid);
            // 只刷新目标 PID 的 CPU 与内存字段；不枚举其他进程的用户/命令行/路径。
            self.system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[pid_key]),
                true,
                ProcessRefreshKind::nothing().with_cpu().with_memory(),
            );
            let Some(process) = self.system.process(pid_key) else {
                self.entries.remove(&pid);
                return Err(dead());
            };
            let start_time = process.start_time();
            let mut cpu_percent = None;
            let mut interval_ms = 0;
            if let Some(previous) = self.entries.remove(&pid) {
                if previous.start_time == start_time {
                    if let Some(elapsed) = now.checked_duration_since(previous.sampled_at) {
                        if !elapsed.is_zero() && elapsed <= MAX_BASELINE_GAP {
                            interval_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
                            cpu_percent = Some(super::round1(process.cpu_usage() as f64));
                        }
                    }
                }
            }
            prune_entries(&mut self.entries, |entry| entry.sampled_at);
            self.entries.insert(
                pid,
                Entry {
                    start_time,
                    sampled_at: now,
                },
            );
            Ok(ProcessReading {
                interval_ms,
                cpu_percent,
                memory_bytes: Some(process.memory()),
            })
        }
    }

}

// | Windows：PDH GPU Engine 计数器（按进程） |

#[cfg(target_os = "windows")]
mod windows_gpu_impl {
    use std::{
        ffi::c_void,
        ptr,
        time::Instant,
    };

    use super::{GpuReading, MAX_BASELINE_GAP};

    type PdhStatus = u32;
    type PdhHQuery = *mut c_void;
    type PdhHCounter = *mut c_void;

    #[repr(C)]
    struct PdhFmtCounterValue {
        status: u32,
        value: f64,
    }

    #[repr(C)]
    struct PdhFmtCounterValueItemW {
        name: *const u16,
        value: PdhFmtCounterValue,
    }

    #[link(name = "pdh")]
    extern "system" {
        fn PdhOpenQueryW(
            data_source: *const u16,
            user_data: usize,
            query: *mut PdhHQuery,
        ) -> PdhStatus;
        fn PdhAddEnglishCounterW(
            query: PdhHQuery,
            path: *const u16,
            user_data: usize,
            counter: *mut PdhHCounter,
        ) -> PdhStatus;
        fn PdhCollectQueryData(query: PdhHQuery) -> PdhStatus;
        fn PdhGetFormattedCounterArrayW(
            counter: PdhHCounter,
            format: u32,
            buffer_size: *mut u32,
            item_count: *mut u32,
            items: *mut PdhFmtCounterValueItemW,
        ) -> PdhStatus;
        fn PdhCloseQuery(query: PdhHQuery) -> PdhStatus;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            hkey: isize,
            subkey: *const u16,
            value: *const u16,
            flags: u32,
            value_type: *mut u32,
            data: *mut c_void,
            data_size: *mut u32,
        ) -> i32;
    }

    const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
    const PDH_MORE_DATA: u32 = 0x8000_07D2;
    const PDH_CSTATUS_VALID_DATA: u32 = 0x0000_0000;
    const PDH_CSTATUS_NEW_DATA: u32 = 0x0000_0001;
    const COUNTER_PATH: &str = "\\GPU Engine(*)\\Utilization Percentage";

    enum ReadError {
        Unavailable(&'static str),
        Failed,
    }

    fn wide_ptr_to_string(pointer: *const u16) -> Option<String> {
        if pointer.is_null() {
            return None;
        }
        let mut len = 0usize;
        unsafe {
            while *pointer.add(len) != 0 {
                len += 1;
                if len > 512 {
                    return None;
                }
            }
            String::from_utf16(std::slice::from_raw_parts(pointer, len)).ok()
        }
    }

    fn read_utilization(counter: PdhHCounter, pid: u32) -> Result<f32, ReadError> {
        let mut size: u32 = 0;
        let mut count: u32 = 0;
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                ptr::null_mut(),
            )
        };
        if status != PDH_MORE_DATA {
            return Err(ReadError::Failed);
        }
        if size == 0 || count == 0 {
            return Err(ReadError::Unavailable("系统中没有可用的 GPU 引擎计数器"));
        }
        // Vec<u64> 保证 8 字节对齐，满足 PDH_FMT_COUNTERVALUE_ITEM_W 的对齐要求。
        let words = (size as usize).div_ceil(8).max(1);
        let mut buffer: Vec<u64> = vec![0; words];
        let mut size_second = size;
        let mut count_second = count;
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut size_second,
                &mut count_second,
                buffer.as_mut_ptr() as *mut PdhFmtCounterValueItemW,
            )
        };
        if status != 0 {
            return Err(ReadError::Failed);
        }
        if count_second == 0 {
            return Err(ReadError::Unavailable("系统中没有可用的 GPU 引擎计数器"));
        }
        let items = unsafe {
            std::slice::from_raw_parts(
                buffer.as_ptr() as *const PdhFmtCounterValueItemW,
                count_second as usize,
            )
        };
        let needle = format!("pid_{pid}_");
        let mut total = 0.0_f64;
        let mut matched = false;
        for item in items {
            if item.value.status != PDH_CSTATUS_VALID_DATA
                && item.value.status != PDH_CSTATUS_NEW_DATA
            {
                continue;
            }
            let Some(name) = wide_ptr_to_string(item.name) else {
                continue;
            };
            if !name.contains(needle.as_str()) || !name.ends_with("engtype_3D") {
                continue;
            }
            if item.value.value.is_finite() {
                total += item.value.value.max(0.0);
                matched = true;
            }
        }
        // 计数器数组存在但没有该进程条目：表示本区间内该进程没有 GPU 活动。
        if !matched {
            return Ok(0.0);
        }
        Ok(((total.clamp(0.0, 100.0)) * 10.0).round() as f32 / 10.0)
    }

    pub(in crate::performance) struct GpuSampler {
        query: Option<PdhHQuery>,
        counter: Option<PdhHCounter>,
        last_collect: Option<Instant>,
    }

    // 查询句柄只在持锁的状态对象内使用，跨线程移交是安全的。
    unsafe impl Send for GpuSampler {}

    impl GpuSampler {
        pub(super) fn new() -> Self {
            Self {
                query: None,
                counter: None,
                last_collect: None,
            }
        }

        fn close(&mut self) {
            if let Some(query) = self.query.take() {
                unsafe {
                    let _ = PdhCloseQuery(query);
                }
            }
            self.counter = None;
            self.last_collect = None;
        }

        /// 打开查询并采集一次基线。成功时内部已持有一个基线采样。
        fn open(&mut self) -> Result<(), ()> {
            let mut query: PdhHQuery = ptr::null_mut();
            let status = unsafe { PdhOpenQueryW(ptr::null(), 0, &mut query) };
            if status != 0 {
                return Err(());
            }
            let wide: Vec<u16> = COUNTER_PATH
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let mut counter: PdhHCounter = ptr::null_mut();
            let status = unsafe { PdhAddEnglishCounterW(query, wide.as_ptr(), 0, &mut counter) };
            if status != 0 {
                unsafe {
                    let _ = PdhCloseQuery(query);
                }
                return Err(());
            }
            let status = unsafe { PdhCollectQueryData(query) };
            if status != 0 {
                unsafe {
                    let _ = PdhCloseQuery(query);
                }
                return Err(());
            }
            self.query = Some(query);
            self.counter = Some(counter);
            self.last_collect = Some(Instant::now());
            Ok(())
        }

        pub(super) fn sample(&mut self, pid: u32) -> GpuReading {
            let now = Instant::now();
            let Some(query) = self.query else {
                if self.open().is_err() {
                    return GpuReading::Unavailable("系统不支持按进程读取 GPU 引擎计数器");
                }
                return GpuReading::Warming;
            };
            if let Some(last) = self.last_collect {
                if now.saturating_duration_since(last) > MAX_BASELINE_GAP {
                    self.close();
                    if self.open().is_err() {
                        return GpuReading::Unavailable("系统不支持按进程读取 GPU 引擎计数器");
                    }
                    return GpuReading::Warming;
                }
            }
            let counter = match self.counter {
                Some(counter) => counter,
                None => {
                    self.close();
                    return GpuReading::Unavailable("系统不支持按进程读取 GPU 引擎计数器");
                }
            };
            let status = unsafe { PdhCollectQueryData(query) };
            if status != 0 {
                self.close();
                return GpuReading::Unavailable("读取 GPU 引擎计数器失败");
            }
            self.last_collect = Some(now);
            match read_utilization(counter, pid) {
                Ok(value) => GpuReading::Percent(value),
                Err(ReadError::Unavailable(reason)) => GpuReading::Unavailable(reason),
                Err(ReadError::Failed) => {
                    self.close();
                    GpuReading::Unavailable("读取 GPU 引擎计数器失败")
                }
            }
        }
    }

    impl Drop for GpuSampler {
        fn drop(&mut self) {
            self.close();
        }
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// 仅从显示适配器类注册表读取 `DriverDesc`（型号名称），不含设备路径/序列号/LUID。
    pub(super) fn gpu_name() -> Option<String> {
        const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as i32 as isize;
        const RRF_RT_REG_SZ: u32 = 0x0000_0002;
        const ERROR_SUCCESS: i32 = 0;
        const CLASS_KEY: &str =
            "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}";

        let value_name = wide("DriverDesc");
        let mut names: Vec<String> = Vec::new();
        for index in 0..16 {
            let subkey = wide(&format!("{CLASS_KEY}\\{index:04}"));
            let mut buffer = [0u16; 256];
            let mut size: u32 = u32::try_from(buffer.len() * 2).unwrap_or(u32::MAX);
            let status = unsafe {
                RegGetValueW(
                    HKEY_LOCAL_MACHINE,
                    subkey.as_ptr(),
                    value_name.as_ptr(),
                    RRF_RT_REG_SZ,
                    ptr::null_mut(),
                    buffer.as_mut_ptr() as *mut c_void,
                    &mut size,
                )
            };
            if status != ERROR_SUCCESS {
                continue;
            }
            let len = (size as usize / 2).min(buffer.len());
            let len = buffer[..len]
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(len);
            let Ok(name) = String::from_utf16(&buffer[..len]) else {
                continue;
            };
            let name = name.trim();
            if name.is_empty() || names.iter().any(|existing| existing == name) {
                continue;
            }
            names.push(name.to_string());
            if names.len() >= 2 {
                break;
            }
        }
        if names.is_empty() {
            None
        } else {
            Some(names.join(" / "))
        }
    }

}

// | 其他平台（macOS 等）：明确不可用 |

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod unsupported_gpu_impl {
    use super::GpuReading;

    pub(in crate::performance) struct GpuSampler;

    impl GpuSampler {
        pub(super) fn new() -> Self {
            Self
        }

        pub(super) fn sample(&mut self, _pid: u32) -> GpuReading {
            GpuReading::Unavailable("当前系统暂不支持按进程读取 GPU 占用")
        }
    }
}

#[cfg(target_os = "linux")]
use linux_impl::{GpuSampler, ProcessSampler};
#[cfg(not(target_os = "linux"))]
use sysinfo_impl::ProcessSampler;
#[cfg(target_os = "windows")]
use windows_gpu_impl::GpuSampler;
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
use unsupported_gpu_impl::GpuSampler;

// | 全局采样状态 |

struct SharedState {
    process: ProcessSampler,
    gpu: GpuSampler,
}

static STATE: LazyLock<Mutex<SharedState>> = LazyLock::new(|| {
    Mutex::new(SharedState {
        process: ProcessSampler::new(),
        gpu: GpuSampler::new(),
    })
});

/// 采样一个已由启动器验证归属的游戏进程。供命令层与单元测试调用。
pub fn sample_game_process(pid: u32) -> Result<GamePerformanceSample, String> {
    let mut state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let reading = state.process.sample(pid)?;
    let (process_gpu_percent, gpu_status, gpu_reason) = match state.gpu.sample(pid) {
        GpuReading::Percent(value) => (Some(value), GpuStatus::Ready, None),
        GpuReading::Warming => (None, GpuStatus::Warming, None),
        GpuReading::Unavailable(reason) => (None, GpuStatus::Unavailable, Some(reason.to_string())),
    };
    Ok(GamePerformanceSample {
        interval_ms: reading.interval_ms,
        process_cpu_percent: reading.cpu_percent,
        process_memory_bytes: reading.memory_bytes,
        process_gpu_percent,
        gpu_status,
        gpu_reason,
    })
}

/// 采样指定 Minecraft 会话的进程性能。
///
/// 只信任启动器会话表：PID 从 `launcher::running_pid(session_id)` 解析，前端不能指定 PID。
#[tauri::command]
pub async fn get_game_performance(session_id: u64) -> Result<GamePerformanceSample, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let pid = crate::launcher::running_pid(session_id)
            .ok_or_else(|| "游戏会话未在运行".to_string())?;
        let sample = sample_game_process(pid);
        // 采样完成后再核对一次会话→PID 绑定：防止采样期间会话切换或 PID 被复用，
        // 把不属于该会话的读数交给前端。
        if crate::launcher::running_pid(session_id) != Some(pid) {
            return Err("游戏会话已切换或已结束，本次采样已丢弃".to_string());
        }
        sample
    })
    .await
    .map_err(|error| format!("性能采样任务失败: {error}"))?
}

/// 返回严格白名单字段的简明设备摘要（不含用户名/IP/主机名/路径/设备标识符）。
#[tauri::command]
pub fn get_device_summary() -> DeviceSummary {
    device_summary()
}

// | 设备摘要（缓存一次） |

static DEVICE_SUMMARY: LazyLock<DeviceSummary> = LazyLock::new(compute_device_summary);

pub fn device_summary() -> DeviceSummary {
    DEVICE_SUMMARY.clone()
}

fn compute_device_summary() -> DeviceSummary {
    use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

    // 只请求 CPU 列表/品牌与 RAM 总量，不采集温度、磁盘、网络、用户、进程列表。
    let system = System::new_with_specifics(
        RefreshKind::nothing()
            .with_cpu(CpuRefreshKind::nothing())
            .with_memory(MemoryRefreshKind::nothing().with_ram()),
    );
    let cpu_model = system
        .cpus()
        .first()
        .map(|cpu| cpu.brand().trim().to_string())
        .filter(|brand| !brand.is_empty());
    let os = System::long_os_version()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| System::name().map(|value| value.trim().to_string()))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| std::env::consts::OS.to_string());
    DeviceSummary {
        os,
        arch: System::cpu_arch(),
        cpu_model,
        physical_cores: system
            .physical_core_count()
            .and_then(|count| u32::try_from(count).ok()),
        logical_cores: u32::try_from(system.cpus().len()).unwrap_or(0),
        total_memory_bytes: system.total_memory(),
        gpu_name: platform_gpu_name(),
    }
}

#[cfg(target_os = "linux")]
fn platform_gpu_name() -> Option<String> {
    linux_impl::gpu_name()
}

#[cfg(target_os = "windows")]
fn platform_gpu_name() -> Option<String> {
    windows_gpu_impl::gpu_name()
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn platform_gpu_name() -> Option<String> {
    None
}

// | 测试 |

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn device_summary_serializes_only_allowlisted_fields() {
        let summary = device_summary();
        let value = serde_json::to_value(&summary).expect("summary should serialize");
        let object = value.as_object().expect("summary should be an object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "arch",
                "cpuModel",
                "gpuName",
                "logicalCores",
                "os",
                "physicalCores",
                "totalMemoryBytes",
            ]
        );
        // 明确不采集的隐私/标识字段。
        for forbidden in [
            "username",
            "userName",
            "hostname",
            "hostName",
            "ip",
            "ips",
            "path",
            "exe",
            "cmd",
            "homeDir",
            "machineId",
            "deviceId",
            "serial",
            "mac",
        ] {
            assert!(object.get(forbidden).is_none(), "forbidden field {forbidden}");
        }
    }

    #[test]
    fn device_summary_does_not_embed_current_user_name() {
        #[cfg(unix)]
        let user = std::env::var("USER").ok();
        #[cfg(windows)]
        let user = std::env::var("USERNAME").ok();
        if let Some(user) = user.filter(|name| name.len() >= 4) {
            let json = serde_json::to_string(&device_summary()).expect("serialize");
            assert!(!json.contains(&user), "device summary must not contain the user name");
        }
    }

    #[test]
    fn summary_has_plausible_system_values() {
        let summary = device_summary();
        assert!(!summary.os.is_empty());
        assert!(!summary.arch.is_empty());
        assert!(summary.logical_cores >= 1);
        assert!(summary.total_memory_bytes > 0);
        if let Some(physical) = summary.physical_cores {
            assert!(physical >= 1);
            assert!(physical <= summary.logical_cores);
        }
    }

    #[test]
    fn sampling_dead_pid_returns_error() {
        let result = sample_game_process(4_000_000_000);
        assert!(result.is_err());
    }

    #[test]
    fn sampling_current_process_reports_memory_and_gpu_status() {
        let pid = std::process::id();
        let first = sample_game_process(pid).expect("baseline sample");
        assert!(first.process_memory_bytes.unwrap_or(0) > 0);
        assert!(first.process_cpu_percent.is_none());
        // 忙等制造一个可测量区间。
        let started = Instant::now();
        let mut spin = 0u64;
        while started.elapsed() < Duration::from_millis(300) {
            spin = spin.wrapping_add(1);
        }
        std::hint::black_box(spin);
        let second = sample_game_process(pid).expect("second sample");
        assert!(second.interval_ms >= 200);
        assert!(second.process_cpu_percent.is_some());
        // GPU 要么给出真实读数，要么明确不可用并带原因，绝不两种状态以外的东西。
        match second.gpu_status {
            GpuStatus::Ready => {
                let value = second.process_gpu_percent.expect("ready implies a value");
                assert!((0.0..=100.0).contains(&value));
                assert!(second.gpu_reason.is_none());
            }
            GpuStatus::Warming => {
                assert!(second.process_gpu_percent.is_none());
                assert!(second.gpu_reason.is_none());
            }
            GpuStatus::Unavailable => {
                assert!(second.process_gpu_percent.is_none());
                assert!(second.gpu_reason.is_some());
            }
        }
    }
}
