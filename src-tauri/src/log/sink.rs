//! 启动器自有日志文件的落盘层。
//!
//! 安全边界：
//! - 只写入 `<config_dir>/logs/launcher/launcher-YYYY-MM-DD.log` 这一专用目录中的自有普通文件；
//! - `logs` / `launcher` 目录若为符号链接（或不是目录）直接拒绝；文件在 Unix 上以
//!   `O_NOFOLLOW` 打开，并在打开/删除前用 `symlink_metadata` 再次确认不是链接；
//! - 过期与容量清理只遍历、只删除名称严格匹配 `launcher-YYYY-MM-DD.log` 的普通文件，
//!   不递归、不跟随符号链接、不碰设置文件或任何其他文件；
//! - 写入内容来自 [`super::events`] 的白名单；本模块不会把任意消息/错误/字段值拼进文件。

use std::{
    cell::Cell,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};

use serde::Serialize;
use time::{macros::format_description, Date, Duration as TimeDuration, Month, OffsetDateTime};
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::layer::Context;
use tracing_subscriber::Layer;

use super::events::{self, SafeCapture};
use super::settings::{self, LauncherLogLevel, LogCleanupResult, LogSettings, LogSettingsUpdate};
use crate::appfile::dirs;

const LOG_DIR_NAME: &str = "launcher";
const LOG_FILE_PREFIX: &str = "launcher-";
const LOG_FILE_SUFFIX: &str = ".log";
const CLEANUP_INTERVAL: Duration = Duration::from_secs(5 * 60);
const PANIC_MESSAGE: &str = "程序发生崩溃";

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LogStatus {
    pub settings: LogSettings,
    /// 实际日志目录（仅用于界面展示）。
    pub directory: Option<String>,
    pub available: bool,
    pub error: Option<String>,
    pub total_bytes: u64,
    pub file_count: u32,
    pub max_total_bytes: u64,
}

struct RuntimeState {
    settings: LogSettings,
    dir: Option<PathBuf>,
    dir_error: Option<String>,
    current_date: Option<Date>,
    file: Option<File>,
    file_path: Option<PathBuf>,
    file_size: u64,
    total_bytes: u64,
    last_cleanup: Option<Instant>,
    write_error: Option<String>,
}

impl RuntimeState {
    fn new() -> Self {
        Self {
            settings: settings::load(),
            dir: None,
            dir_error: None,
            current_date: None,
            file: None,
            file_path: None,
            file_size: 0,
            total_bytes: 0,
            last_cleanup: None,
            write_error: None,
        }
    }

    fn close_file(&mut self) {
        self.file = None;
        self.file_path = None;
        self.current_date = None;
        self.file_size = 0;
    }

    fn ensure_dir(&mut self) -> Result<PathBuf, String> {
        match resolve_log_dir() {
            Ok(dir) => {
                self.dir = Some(dir.clone());
                self.dir_error = None;
                Ok(dir)
            }
            Err(error) => {
                self.dir_error = Some(error.clone());
                Err(error)
            }
        }
    }

    fn open_for_today(&mut self, today: Date) -> Result<(), String> {
        if self.file.is_some() && self.current_date == Some(today) {
            return Ok(());
        }
        self.close_file();
        let dir = self.ensure_dir()?;
        let path = dir.join(own_file_name(today));
        let file = match open_append_nofollow(&path) {
            Ok(file) => file,
            Err(error) => {
                let message = io_failure(&error);
                self.write_error = Some(message.clone());
                return Err(message);
            }
        };
        let size = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        let total: u64 = list_own_files(&dir).iter().map(|file| file.size).sum();
        self.file = Some(file);
        self.file_path = Some(path);
        self.file_size = size;
        self.current_date = Some(today);
        self.total_bytes = total;
        self.write_error = None;
        Ok(())
    }

    /// 执行过期 + 容量清理。`truncate_active` 为真时，若仅剩当前文件仍超上限则截断它。
    fn run_cleanup(
        &mut self,
        today: Date,
        truncate_active: bool,
    ) -> Result<LogCleanupResult, String> {
        let dir = self.ensure_dir()?;
        let active_path = truncate_active.then(|| dir.join(own_file_name(today)));
        let result = cleanup_dir(&dir, today, &self.settings, active_path.as_deref())
            .map_err(|error| io_failure(&error))?;
        if let Some(active) = active_path.as_deref() {
            if self.file_path.as_deref() == Some(active) {
                if let Ok(meta) = fs::symlink_metadata(active) {
                    self.file_size = meta.len();
                }
            }
        }
        self.total_bytes = result.remaining_bytes;
        self.last_cleanup = Some(Instant::now());
        self.dir = Some(dir);
        Ok(result)
    }

    fn write_event(
        &mut self,
        level: Level,
        target: &str,
        message: &'static str,
        fields: &[(&'static str, String)],
    ) -> Result<(), String> {
        if !self.settings.enabled || !level_allowed(&level, self.settings.level) {
            return Ok(());
        }
        if !events::accepts_target(target) {
            return Ok(());
        }
        let now = local_now();
        let today = now.date();
        let mut needs_cleanup = self
            .last_cleanup
            .map_or(true, |at| at.elapsed() >= CLEANUP_INTERVAL);
        // 跨日时先关闭旧文件句柄，确保 Windows 上过期旧文件也能被清理。
        if self
            .current_date
            .is_some_and(|open_date| open_date != today)
        {
            self.close_file();
            needs_cleanup = true;
        }
        if needs_cleanup {
            let _ = self.run_cleanup(today, true);
        }
        self.open_for_today(today)?;
        let line = format_line(&now, &level, target, message, fields);
        let write_result = {
            let file = self
                .file
                .as_mut()
                .ok_or_else(|| "日志文件未打开".to_string())?;
            file.write_all(line.as_bytes()).and_then(|()| {
                if level <= Level::ERROR {
                    file.flush()
                } else {
                    Ok(())
                }
            })
        };
        if let Err(error) = write_result {
            let message = io_failure(&error);
            self.close_file();
            self.write_error = Some(message.clone());
            return Err(message);
        }
        let written = line.len() as u64;
        self.file_size = self.file_size.saturating_add(written);
        self.total_bytes = self.total_bytes.saturating_add(written);
        if self.total_bytes > self.settings.max_total_bytes() {
            if let Err(error) = self.run_cleanup(today, true) {
                self.write_error = Some(error);
            }
        }
        Ok(())
    }
}

static STATE: OnceLock<Mutex<RuntimeState>> = OnceLock::new();

fn state() -> &'static Mutex<RuntimeState> {
    STATE.get_or_init(|| Mutex::new(RuntimeState::new()))
}

fn lock_state() -> MutexGuard<'static, RuntimeState> {
    state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

thread_local! {
    static IN_SINK: Cell<bool> = const { Cell::new(false) };
}

struct ReentryGuard;

impl Drop for ReentryGuard {
    fn drop(&mut self) {
        IN_SINK.with(|flag| flag.set(false));
    }
}

/// 避免日志写入过程中触发的 panic/重入再次进入写入锁造成死锁或递归落盘。
fn enter_sink() -> Option<ReentryGuard> {
    if IN_SINK.with(|flag| flag.replace(true)) {
        None
    } else {
        Some(ReentryGuard)
    }
}

fn level_allowed(level: &Level, configured: LauncherLogLevel) -> bool {
    match configured {
        LauncherLogLevel::Error => *level <= Level::ERROR,
        LauncherLogLevel::Warn => *level <= Level::WARN,
        LauncherLogLevel::Info => *level <= Level::INFO,
        LauncherLogLevel::Debug => *level <= Level::DEBUG,
        LauncherLogLevel::Trace => *level <= Level::TRACE,
    }
}

fn local_now() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}

fn format_timestamp(now: &OffsetDateTime) -> String {
    let format =
        format_description!("[year]-[month]-[day] [hour]:[minute]:[second].[subsecond digits:3]");
    now.format(&format).unwrap_or_default()
}

fn safe_target(target: &str) -> &str {
    let valid = events::accepts_target(target)
        && target.len() <= 128
        && target
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b':'));
    if valid {
        target
    } else {
        "tmml_lib::log"
    }
}

fn format_line(
    now: &OffsetDateTime,
    level: &Level,
    target: &str,
    message: &'static str,
    fields: &[(&'static str, String)],
) -> String {
    use std::fmt::Write as _;
    let mut line = format!(
        "{} | {} | {:<5} | {}",
        format_timestamp(now),
        safe_target(target),
        level,
        message
    );
    for (name, value) in fields {
        let Some(name) = events::safe_numeric_field(name) else {
            continue;
        };
        if !events::is_safe_numeric_text(value) {
            continue;
        }
        let _ = write!(line, " {}={}", name, value);
    }
    line.push('\n');
    line
}

fn io_failure(error: &io::Error) -> String {
    // 只用稳定的 ErrorKind 名称，不回显可能带绝对路径的 OS 错误文本。
    format!("文件操作失败（{:?}）", error.kind())
}

// | 自有目录 / 文件 |

fn ensure_real_dir(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err("日志目录不能是符号链接".to_string());
            }
            if !meta.file_type().is_dir() {
                return Err("日志路径不是目录".to_string());
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match fs::create_dir(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io_failure(&error)),
            }
            // 创建后再次确认；若期间被替换为符号链接/文件则拒绝。
            let meta = fs::symlink_metadata(path).map_err(|error| io_failure(&error))?;
            if meta.file_type().is_symlink() {
                return Err("日志目录不能是符号链接".to_string());
            }
            if !meta.file_type().is_dir() {
                return Err("日志路径不是目录".to_string());
            }
            Ok(())
        }
        Err(error) => Err(io_failure(&error)),
    }
}

fn resolve_log_dir_in(root: &Path) -> Result<PathBuf, String> {
    let logs = root.join("logs");
    ensure_real_dir(&logs)?;
    let launcher = logs.join(LOG_DIR_NAME);
    ensure_real_dir(&launcher)?;
    Ok(launcher)
}

/// 解析专用日志目录（`<config_dir>/logs/launcher`），并在每一层拒绝符号链接。
pub fn resolve_log_dir() -> Result<PathBuf, String> {
    let config = dirs::config().map_err(|_| "无法定位配置目录".to_string())?;
    resolve_log_dir_in(&config)
}

fn own_file_name(date: Date) -> String {
    format!(
        "{}{:04}-{:02}-{:02}{}",
        LOG_FILE_PREFIX,
        date.year(),
        u8::from(date.month()),
        date.day(),
        LOG_FILE_SUFFIX
    )
}

fn parse_digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut value: u32 = 0;
    for byte in bytes {
        value = value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))?;
    }
    Some(value)
}

fn date_from_name(name: &str) -> Option<Date> {
    let rest = name
        .strip_prefix(LOG_FILE_PREFIX)?
        .strip_suffix(LOG_FILE_SUFFIX)?;
    let bytes = rest.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = parse_digits(&bytes[0..4])?;
    let month = parse_digits(&bytes[5..7])?;
    let day = parse_digits(&bytes[8..10])?;
    if !(1970..=9999).contains(&year) {
        return None;
    }
    let month = Month::try_from(u8::try_from(month).ok()?).ok()?;
    Date::from_calendar_date(i32::try_from(year).ok()?, month, u8::try_from(day).ok()?).ok()
}

// | 硬链接防护：链接数不为 1 的文件一律不写入、不截断、不统计、不删除 |
// 日志文件若被替换为指向目录外文件的硬链接，写入/截断会污染外部文件；
// Unix 在打开后用 fstat(nlink) 复核，Windows 用 GetFileInformationByHandle。

#[cfg(windows)]
#[repr(C)]
struct WindowsFileTime {
    low_date_time: u32,
    high_date_time: u32,
}

#[cfg(windows)]
#[repr(C)]
#[allow(dead_code)]
struct WindowsByHandleFileInformation {
    file_attributes: u32,
    creation_time: WindowsFileTime,
    last_access_time: WindowsFileTime,
    last_write_time: WindowsFileTime,
    volume_serial_number: u32,
    file_size_high: u32,
    file_size_low: u32,
    number_of_links: u32,
    file_index_high: u32,
    file_index_low: u32,
}

#[cfg(windows)]
const _: () = assert!(std::mem::size_of::<WindowsByHandleFileInformation>() == 52);
#[cfg(windows)]
const _: () = assert!(std::mem::size_of::<WindowsFileTime>() == 8);

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetFileInformationByHandle(
        file: *mut std::ffi::c_void,
        info: *mut WindowsByHandleFileInformation,
    ) -> i32;
}

/// 基于**已打开句柄**的链接数检查（Unix: fstat；Windows: GetFileInformationByHandle）。
/// 查询失败按“不满足单链接”处理，避免在不确定时写入或截断。
#[cfg(unix)]
fn handle_has_single_link(file: &File) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    Ok(file.metadata()?.nlink() == 1)
}

#[cfg(windows)]
fn handle_has_single_link(file: &File) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;

    let mut info = std::mem::MaybeUninit::<WindowsByHandleFileInformation>::zeroed();
    // SAFETY: `file` 在调用期间存活；`info` 是大小与 C 布局均正确的输出缓冲区。
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 调用成功表示 Win32 已完整写入该结构。
    let info = unsafe { info.assume_init() };
    Ok(info.number_of_links == 1)
}

#[cfg(not(any(unix, windows)))]
fn handle_has_single_link(_file: &File) -> io::Result<bool> {
    Ok(false)
}

/// 路径快照（symlink_metadata）上的链接数检查，用于扫描/删除前的保守过滤。
#[cfg(unix)]
fn snapshot_has_single_link(meta: &fs::Metadata, _path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() == 1
}

#[cfg(windows)]
fn snapshot_has_single_link(_meta: &fs::Metadata, path: &Path) -> bool {
    let Ok(file) = OpenOptions::new().read(true).open(path) else {
        return false;
    };
    handle_has_single_link(&file).unwrap_or(false)
}

#[cfg(not(any(unix, windows)))]
fn snapshot_has_single_link(_meta: &fs::Metadata, _path: &Path) -> bool {
    false
}

#[derive(Clone, Debug)]
struct OwnLogFile {
    path: PathBuf,
    date: Date,
    size: u64,
}

/// 列出目录中严格符合自有命名且为普通文件（非符号链接）的日志。
fn list_own_files(dir: &Path) -> Vec<OwnLogFile> {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return files;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(date) = date_from_name(name) else {
            continue;
        };
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            continue;
        }
        if !snapshot_has_single_link(&meta, &path) {
            continue;
        }
        files.push(OwnLogFile {
            path,
            date,
            size: meta.len(),
        });
    }
    files.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.path.cmp(&b.path)));
    files
}

fn remove_own_file(file: &OwnLogFile) -> io::Result<bool> {
    let Some(name) = file.path.file_name().and_then(|name| name.to_str()) else {
        return Ok(false);
    };
    if date_from_name(name).is_none() {
        return Ok(false);
    }
    let meta = match fs::symlink_metadata(&file.path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Ok(false);
    }
    if !snapshot_has_single_link(&meta, &file.path) {
        return Ok(false);
    }
    match fs::remove_file(&file.path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn nofollow_flag() -> i32 {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        0o400000
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    )))]
    {
        // 未覆盖的 Unix：退化为仅依赖打开前的 symlink_metadata 检查。
        0
    }
}

fn open_append_nofollow(path: &Path) -> io::Result<File> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "log path is not a regular file",
                ));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nofollow_flag());
        options.mode(0o600);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "log handle is not a regular file",
        ));
    }
    // fstat/句柄查询必须在 chmod 与任何写入之前完成。
    if !handle_has_single_link(&file)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "log file has multiple hard links",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    }
    Ok(file)
}

fn truncate_own_file(path: &Path) -> io::Result<u64> {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid log path",
        ));
    };
    if date_from_name(name).is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not an own log file",
        ));
    }
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "log path is not a regular file",
        ));
    }
    let mut options = OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nofollow_flag());
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "log handle is not a regular file",
        ));
    }
    // 先在已打开句柄上确认是单链接普通文件，之后才允许截断；
    // 任何检查失败都不得对文件做 set_len。
    if !handle_has_single_link(&file)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "log file has multiple hard links",
        ));
    }
    let old = meta.len();
    file.set_len(0)?;
    Ok(old)
}

/// 清理核心：仅处理目录中严格命名的自有普通日志文件。
fn cleanup_dir(
    dir: &Path,
    today: Date,
    settings: &LogSettings,
    active_path: Option<&Path>,
) -> io::Result<LogCleanupResult> {
    let retention_days = settings.retention_days.max(1);
    let cutoff = today - TimeDuration::days(i64::from(retention_days) - 1);
    let mut removed_files: u32 = 0;
    let mut removed_bytes: u64 = 0;
    let mut kept: Vec<OwnLogFile> = Vec::new();

    for file in list_own_files(dir) {
        if file.date < cutoff {
            if remove_own_file(&file)? {
                removed_files += 1;
                removed_bytes = removed_bytes.saturating_add(file.size);
            }
        } else {
            kept.push(file);
        }
    }

    let mut total: u64 = kept.iter().map(|file| file.size).sum();
    let cap = settings.max_total_bytes();
    let mut attempts = kept.len().saturating_mul(2).saturating_add(8);
    while total > cap && attempts > 0 {
        attempts -= 1;
        let Some(position) = kept
            .iter()
            .position(|file| Some(file.path.as_path()) != active_path)
        else {
            break;
        };
        let file = kept.remove(position);
        if remove_own_file(&file)? {
            removed_files += 1;
            removed_bytes = removed_bytes.saturating_add(file.size);
            total = total.saturating_sub(file.size);
        } else {
            // 文件在扫描后消失或被替换：重新扫描，避免基于过期大小误判。
            kept = list_own_files(dir);
            total = kept.iter().map(|file| file.size).sum();
        }
    }

    if total > cap {
        if let Some(active) = active_path {
            if kept.iter().any(|file| file.path == active) {
                let freed = truncate_own_file(active)?;
                removed_bytes = removed_bytes.saturating_add(freed);
                if let Some(file) = kept.iter_mut().find(|file| file.path == active) {
                    file.size = 0;
                }
            }
        }
    }

    Ok(LogCleanupResult {
        removed_files,
        removed_bytes,
        remaining_files: kept.len() as u32,
        remaining_bytes: kept.iter().map(|file| file.size).sum(),
    })
}

// | 供初始化 / 命令 / panic hook 调用的入口 |

/// 初始化落盘状态并执行一次清理；目录不可用时返回错误供控制台提示。
pub fn initialize(settings: LogSettings) -> Result<LogCleanupResult, String> {
    let mut guard = lock_state();
    guard.settings = settings;
    let today = local_now().date();
    guard.run_cleanup(today, true)
}

pub fn current_settings() -> LogSettings {
    lock_state().settings.clone()
}

/// 校验、持久化并立即应用设置；返回生效设置与清理结果。
pub fn update_settings(
    update: LogSettingsUpdate,
) -> Result<(LogSettings, Option<LogCleanupResult>), String> {
    let mut guard = lock_state();
    let mut candidate = guard.settings.clone();
    update.apply_to(&mut candidate);
    candidate.validate().map_err(|error| error.to_string())?;
    settings::save(&candidate).map_err(|error| format!("保存日志设置失败：{error}"))?;
    guard.settings = candidate.clone();
    if !candidate.enabled {
        guard.close_file();
    }
    let today = local_now().date();
    let cleanup = guard.run_cleanup(today, true).ok();
    Ok((candidate, cleanup))
}

pub fn status() -> LogStatus {
    let mut guard = lock_state();
    let settings = guard.settings.clone();
    let max_total_bytes = settings.max_total_bytes();
    match resolve_log_dir() {
        Ok(dir) => {
            guard.dir = Some(dir.clone());
            guard.dir_error = None;
            let files = list_own_files(&dir);
            let total_bytes: u64 = files.iter().map(|file| file.size).sum();
            guard.total_bytes = total_bytes;
            LogStatus {
                settings,
                directory: Some(dir.to_string_lossy().into_owned()),
                available: true,
                error: guard.write_error.clone(),
                total_bytes,
                file_count: files.len() as u32,
                max_total_bytes,
            }
        }
        Err(error) => {
            guard.dir_error = Some(error.clone());
            LogStatus {
                settings,
                directory: None,
                available: false,
                error: Some(error),
                total_bytes: 0,
                file_count: 0,
                max_total_bytes,
            }
        }
    }
}

pub fn cleanup_now() -> Result<LogCleanupResult, String> {
    let mut guard = lock_state();
    let today = local_now().date();
    guard.run_cleanup(today, true)
}

/// 落盘层入口：只接受白名单命中的静态消息与白名单数值字段。
pub fn write_safe_event(
    level: Level,
    target: &str,
    message: &'static str,
    fields: &[(&'static str, String)],
) {
    if !events::accepts_target(target) {
        return;
    }
    let Some(_guard) = enter_sink() else {
        return;
    };
    let mut guard = lock_state();
    let _ = guard.write_event(level, target, message, fields);
}

/// Panic 只落盘固定消息与行号，不写入 panic 文本/文件路径/线程负载。
pub fn record_panic(line: u32) {
    let Some(_guard) = enter_sink() else {
        return;
    };
    let mut guard = lock_state();
    let fields = [("line", line.to_string())];
    let _ = guard.write_event(Level::ERROR, "tmml_lib::log", PANIC_MESSAGE, &fields);
}

// | tracing Layer |

pub struct FileLogLayer;

impl<S> Layer<S> for FileLogLayer
where
    S: Subscriber,
{
    fn enabled(&self, metadata: &Metadata<'_>, _ctx: Context<'_, S>) -> bool {
        // 仅按编译期静态的 target 过滤；等级/开关在 on_event 里按最新设置判断，
        // 因此运行期动态调整立即生效。
        events::accepts_target(metadata.target())
    }

    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let metadata = event.metadata();
        if !events::accepts_target(metadata.target()) {
            return;
        }
        let mut capture = SafeCapture::default();
        event.record(&mut capture);
        let Some(message) = capture
            .message
            .as_deref()
            .and_then(events::allowlisted_message)
        else {
            return;
        };
        write_safe_event(
            *metadata.level(),
            metadata.target(),
            message,
            &capture.fields,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings_for(retention_days: u32, max_total_mb: u32) -> LogSettings {
        LogSettings {
            enabled: true,
            level: LauncherLogLevel::Info,
            retention_days,
            max_total_mb,
        }
    }

    fn date(year: i32, month: u8, day: u8) -> Date {
        Date::from_calendar_date(year, Month::try_from(month).unwrap(), day).unwrap()
    }

    fn write_sized(path: &Path, bytes: usize) {
        fs::write(path, vec![b'a'; bytes]).unwrap();
    }

    #[test]
    fn parses_only_own_dated_log_names() {
        let d = date(2026, 8, 8);
        assert_eq!(own_file_name(d), "launcher-2026-08-08.log");
        assert_eq!(date_from_name("launcher-2026-08-08.log"), Some(d));
        for bad in [
            "launcher-2026-8-8.log",
            "launcher-2026-02-30.log",
            "launcher-0000-01-01.log",
            "launcher-2026-08-08.log.bak",
            "other-2026-08-08.log",
            "launcher-2026-08-08.txt",
            "launcher-2026-08-08",
            ".log-settings.json",
        ] {
            assert!(date_from_name(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn resolve_log_dir_rejects_symlinked_directory() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        // 正常路径会创建 logs/launcher
        let dir = resolve_log_dir_in(root).unwrap();
        assert!(dir.ends_with("logs/launcher"));
        assert!(dir.is_dir());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let other_root = tempfile::tempdir().unwrap();
            let outside = other_root.path().join("outside");
            fs::create_dir(&outside).unwrap();
            // launcher 为指向外部目录的符号链接
            let root2 = tempfile::tempdir().unwrap();
            fs::create_dir_all(root2.path().join("logs")).unwrap();
            symlink(&outside, root2.path().join("logs").join("launcher")).unwrap();
            let err = resolve_log_dir_in(root2.path()).unwrap_err();
            assert!(err.contains("符号链接"), "{err}");

            // logs 本身是符号链接
            let root3 = tempfile::tempdir().unwrap();
            symlink(&outside, root3.path().join("logs")).unwrap();
            let err = resolve_log_dir_in(root3.path()).unwrap_err();
            assert!(err.contains("符号链接"), "{err}");
        }
    }

    #[test]
    fn cleanup_expires_old_logs_but_never_touches_other_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let today = date(2026, 8, 8);
        for day in [5, 6, 7, 8] {
            write_sized(&dir.join(format!("launcher-2026-08-0{day}.log")), 10);
        }
        let other = dir.join("notes.txt");
        fs::write(&other, b"keep me").unwrap();
        let sub = dir.join("sub");
        fs::create_dir(&sub).unwrap();

        let result = cleanup_dir(
            dir,
            today,
            &settings_for(3, 1024),
            Some(&dir.join("launcher-2026-08-08.log")),
        )
        .unwrap();
        assert_eq!(result.removed_files, 1);
        assert_eq!(result.removed_bytes, 10);
        assert_eq!(result.remaining_files, 3);
        assert_eq!(result.remaining_bytes, 30);
        assert!(!dir.join("launcher-2026-08-05.log").exists());
        // 保留最近 3 个自然日：6/7/8
        for day in [6, 7, 8] {
            assert!(dir.join(format!("launcher-2026-08-0{day}.log")).exists());
        }
        assert!(other.exists());
        assert!(sub.is_dir());
    }

    #[test]
    fn cleanup_enforces_capacity_by_removing_oldest_first() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let today = date(2026, 8, 8);
        let log_6 = dir.join("launcher-2026-08-06.log");
        let log_7 = dir.join("launcher-2026-08-07.log");
        let log_8 = dir.join("launcher-2026-08-08.log");
        write_sized(&log_6, 600 * 1024);
        write_sized(&log_7, 600 * 1024);
        write_sized(&log_8, 600 * 1024);

        let result = cleanup_dir(dir, today, &settings_for(30, 1), Some(&log_8)).unwrap();
        assert_eq!(result.removed_files, 2);
        assert_eq!(result.removed_bytes, 1_200 * 1024);
        assert_eq!(result.remaining_files, 1);
        assert_eq!(result.remaining_bytes, 600 * 1024);
        assert!(!log_6.exists());
        assert!(!log_7.exists());
        assert!(log_8.exists());
        assert!(result.remaining_bytes <= 1024 * 1024);
    }

    #[test]
    fn cleanup_truncates_active_file_when_it_alone_exceeds_cap() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let today = date(2026, 8, 8);
        let active = dir.join("launcher-2026-08-08.log");
        write_sized(&active, 1_200 * 1024);

        let result = cleanup_dir(dir, today, &settings_for(30, 1), Some(&active)).unwrap();
        assert_eq!(result.removed_files, 0);
        assert_eq!(result.removed_bytes, 1_200 * 1024);
        assert_eq!(result.remaining_files, 1);
        assert_eq!(result.remaining_bytes, 0);
        assert!(active.exists());
        assert_eq!(fs::metadata(&active).unwrap().len(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_does_not_follow_or_delete_symlinks() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim.txt");
        fs::write(&victim, b"secret").unwrap();
        // 过期日期 + 自有命名的符号链接
        symlink(&victim, temp.path().join("launcher-2020-01-01.log")).unwrap();
        let result =
            cleanup_dir(temp.path(), date(2026, 8, 8), &settings_for(1, 1024), None).unwrap();
        assert_eq!(result.removed_files, 0);
        assert_eq!(result.remaining_files, 0);
        assert!(temp
            .path()
            .join("launcher-2020-01-01.log")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read(&victim).unwrap(), b"secret");

        // 打开自有日志文件名上的符号链接必须失败，且不得改写目标
        let link = temp.path().join("launcher-2026-08-08.log");
        symlink(&victim, &link).unwrap();
        assert!(open_append_nofollow(&link).is_err());
        assert!(truncate_own_file(&link).is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"secret");
    }

    #[test]
    fn active_file_can_be_appended_and_read_back() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("launcher-2026-08-08.log");
        let mut file = open_append_nofollow(&path).unwrap();
        file.write_all(b"line one\n").unwrap();
        drop(file);
        let mut file = open_append_nofollow(&path).unwrap();
        file.write_all(b"line two\n").unwrap();
        drop(file);
        assert_eq!(fs::read_to_string(&path).unwrap(), "line one\nline two\n");
    }

    #[test]
    fn hardlinked_log_files_are_never_written_listed_taken_over_or_truncated() {
        let temp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim.txt");
        fs::write(&victim, b"secret").unwrap();
        let link = temp.path().join("launcher-2026-08-08.log");
        fs::hard_link(&victim, &link).unwrap();

        // 打开写入必须失败，且不得 chmod/写入目标文件。
        assert!(open_append_nofollow(&link).is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"secret");

        // 扫描不统计硬链接，清理不删除它、也不截断它。
        assert!(!list_own_files(temp.path())
            .iter()
            .any(|file| file.path == link));
        let result = cleanup_dir(
            temp.path(),
            date(2026, 8, 8),
            &settings_for(1, 1024),
            Some(&link),
        )
        .unwrap();
        assert_eq!(result.removed_files, 0);
        assert_eq!(result.remaining_files, 0);
        assert!(link.exists());
        assert_eq!(fs::read(&victim).unwrap(), b"secret");

        // 即便硬链接指向的文件超过容量上限且是“当前文件”，也绝不截断。
        let big = vec![b'x'; 2 * 1024 * 1024];
        fs::write(&victim, &big).unwrap();
        assert!(truncate_own_file(&link).is_err());
        assert_eq!(fs::metadata(&victim).unwrap().len(), big.len() as u64);
        let result = cleanup_dir(
            temp.path(),
            date(2026, 8, 8),
            &settings_for(30, 1),
            Some(&link),
        )
        .unwrap();
        assert_eq!(result.removed_files, 0);
        assert_eq!(fs::metadata(&victim).unwrap().len(), big.len() as u64);
    }

    #[test]
    fn format_line_outputs_only_static_message_and_whitelisted_numbers() {
        let now = time::macros::datetime!(2026-08-08 12:34:56.789 UTC);
        let fields = vec![
            ("count", "3".to_string()),
            ("username", "Steve".to_string()),
            ("error", "token=abc /home/user".to_string()),
            ("count", "not-a-number".to_string()),
        ];
        let line = format_line(
            &now,
            &Level::INFO,
            "tmml_lib::test",
            "内容文件安装完成",
            &fields,
        );
        assert_eq!(
            line,
            "2026-08-08 12:34:56.789 | tmml_lib::test | INFO  | 内容文件安装完成 count=3\n"
        );
        assert!(!line.contains("Steve"));
        assert!(!line.contains("token"));
        assert!(!line.contains("/home"));
        assert!(!line.contains("not-a-number"));
    }

    #[test]
    fn format_line_sanitizes_target_and_ignores_unknown_fields() {
        let now = time::macros::datetime!(2026-08-08 12:34:56.789 UTC);
        let line = format_line(
            &now,
            &Level::ERROR,
            "evil\ninjected",
            "程序发生崩溃",
            &[("line", "42".to_string()), ("session_id", "7".to_string())],
        );
        assert_eq!(
            line,
            "2026-08-08 12:34:56.789 | tmml_lib::log | ERROR | 程序发生崩溃 line=42 session_id=7\n"
        );
    }

    #[test]
    fn level_filter_respects_configured_threshold() {
        assert!(level_allowed(&Level::ERROR, LauncherLogLevel::Error));
        assert!(!level_allowed(&Level::WARN, LauncherLogLevel::Error));
        assert!(level_allowed(&Level::WARN, LauncherLogLevel::Warn));
        assert!(!level_allowed(&Level::INFO, LauncherLogLevel::Warn));
        assert!(level_allowed(&Level::DEBUG, LauncherLogLevel::Debug));
        assert!(level_allowed(&Level::TRACE, LauncherLogLevel::Trace));
        assert!(!level_allowed(&Level::TRACE, LauncherLogLevel::Info));
    }
}
