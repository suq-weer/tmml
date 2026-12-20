//! 启动器自身日志。
//!
//! - 控制台：沿用原有彩色格式与等级（stdout），不改变界面/实例日志输出。
//! - 落盘：专用目录 `<config_dir>/logs/launcher/`，采用 fail-closed 白名单
//!   （见 [`events`]），只保存审核过的静态消息与少量数值字段，不落盘任意消息、
//!   错误文本、响应体、账号、路径或令牌。
//!
//! 日志设置由 [`settings`] 持久化到 `<config_dir>/log-settings.json`，可在运行期
//! 通过 Tauri 命令修改并立即生效。

use std::{fmt, panic};

use time::macros::format_description;
use tracing::{info, Event, Level, Subscriber};
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

mod events;
mod settings;
mod sink;

pub use settings::{LogCleanupResult, LogSettings, LogSettingsUpdate};
pub use sink::LogStatus;

use settings::LogCleanupResult as CleanupResult;

// ANSI 颜色码
const RESET: &str = "\x1b[0m";
const BLUE: &str = "\x1b[34m"; // INFO
const GREEN: &str = "\x1b[32m"; // DEBUG
const YELLOW: &str = "\x1b[33m"; // WARN
const RED: &str = "\x1b[31m"; // ERROR

struct PipeFormatter;

impl<S, N> FormatEvent<S, N> for PipeFormatter
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: tracing_subscriber::fmt::format::Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        // 本地时区不可用时回退 UTC，避免日志格式化本身 panic。
        let now =
            time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
        let time_format = format_description!(
            "[year]-[month]-[day] [hour]:[minute]:[second].[subsecond digits:3]"
        );
        let time_str = now.format(&time_format).unwrap_or_default();
        let level = event.metadata().level();
        // 根据级别选择颜色
        let color = match *level {
            Level::INFO => RESET,
            Level::DEBUG => GREEN,
            Level::WARN => YELLOW,
            Level::ERROR => RED,
            Level::TRACE => BLUE,
        };
        let target = event.metadata().target();
        write!(
            writer,
            "{}{} | {} | {:<5} | ",
            color, time_str, target, level
        )?;
        ctx.field_format().format_fields(writer.by_ref(), event)?;
        write!(writer, "{}", RESET)?;
        writeln!(writer)
    }
}

pub fn init_logger() {
    let settings = settings::load();
    let init_cleanup = sink::initialize(settings);

    // 控制台等级保持既有行为（压制 reqwest 传输栈 h2/hyper/tower 的 DEBUG 噪音）
    let console_level = if cfg!(debug_assertions) {
        "debug,h2=info,hyper=info,tower=info"
    } else {
        "info,h2=info,hyper=info,tower=info"
    };
    let console_layer = tracing_subscriber::fmt::layer()
        .with_ansi(true)
        .event_format(PipeFormatter)
        .with_filter(EnvFilter::new(console_level));

    let _ = tracing_subscriber::registry()
        .with(console_layer)
        .with(sink::FileLogLayer)
        .try_init();

    setup_panic_hook();

    match init_cleanup {
        Ok(result) if result.removed_files > 0 || result.removed_bytes > 0 => {
            emit_cleanup_event(&result);
        }
        Ok(_) => {}
        Err(_) => {
            // 目录不可用（如被替换为符号链接）时只保留控制台输出；状态查询会给出原因。
            tracing::warn!("启动器日志目录不可用，已仅保留控制台日志输出");
        }
    }

    info!(" ______              __  ___                  __  __________       __");
    info!("/_  __/__  ___      /  |/  /__ ____  __ __   /  |/  / ___/ /      / /");
    info!(" / / / _ \\/ _ \\    / /|_/ / _ `/ _ \\/ // /  / /|_/ / /__/ /__    /_/ ");
    info!("/_/  \\___/\\___/   /_/  /_/\\_,_/_//_/\\_, /  /_/  /_/\\___/____/   (_)  ");
    info!("                                   /___/                             ");
    info!("Too Many Minecraft Launcher is starting...")
}

// | Tauri 命令 |

/// 读取当前落盘设置。
#[tauri::command]
pub fn get_log_settings() -> LogSettings {
    sink::current_settings()
}

/// 局部更新落盘设置：校验、原子保存并立即生效；返回生效后的完整设置。
#[tauri::command]
pub fn set_log_settings(update: LogSettingsUpdate) -> Result<LogSettings, String> {
    let (settings, cleanup) = sink::update_settings(update)?;
    let retention_days = u64::from(settings.retention_days);
    let max_total_mb = u64::from(settings.max_total_mb);
    // 白名单消息 + 白名单数值字段；关闭或更低等级时该事件不会写入文件。
    tracing::info!(retention_days, max_total_mb, "启动器日志设置已更新");
    if let Some(result) = cleanup {
        emit_cleanup_event(&result);
    }
    Ok(settings)
}

/// 读取日志目录、当前占用与可用状态（仅用于界面显示，不触发写入）。
#[tauri::command]
pub fn get_log_status() -> LogStatus {
    sink::status()
}

/// 立即执行过期与容量清理，只处理专用目录内自有普通日志文件。
#[tauri::command]
pub fn cleanup_launcher_logs() -> Result<LogCleanupResult, String> {
    let result = sink::cleanup_now()?;
    emit_cleanup_event(&result);
    Ok(result)
}

fn emit_cleanup_event(result: &CleanupResult) {
    let removed_files = u64::from(result.removed_files);
    let remaining_files = u64::from(result.remaining_files);
    tracing::info!(
        removed_files,
        removed_bytes = result.removed_bytes,
        remaining_files,
        remaining_bytes = result.remaining_bytes,
        "启动器日志清理完成"
    );
}

/// 将程序 Panic 作为日志输出。
///
/// 控制台保留原始位置与消息；落盘只记录固定消息与行号，避免 panic 文本中
/// 可能夹带的路径、账号或令牌进入磁盘。
fn setup_panic_hook() {
    panic::set_hook(Box::new(move |info| {
        let location = info.location();
        let line = location.map(|l| l.line()).unwrap_or(0);
        let location_text = location
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "unknown".into());

        let payload = info.payload();
        let message = if let Some(s) = payload.downcast_ref::<&'static str>() {
            (*s).to_string()
        } else if let Some(s) = payload.downcast_ref::<String>() {
            s.clone()
        } else {
            "未知 Panic".to_string()
        };

        // 该消息是动态文本，不会命中落盘白名单，只进入控制台。
        tracing::error!("{} | 程序抛出 Panic 导致崩溃！{}", location_text, message);
        // 落盘：固定消息 + 行号（白名单字段）。
        sink::record_panic(line);
    }));
}
