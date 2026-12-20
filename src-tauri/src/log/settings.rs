//! 启动器日志落盘设置：等级、开关、保留天数与磁盘上限。
//!
//! 设置与主配置分文件保存（`<config_dir>/log-settings.json`），因为日志初始化
//! 发生在主配置异步加载之前，需要同步读取。

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::appfile::dirs;

pub const MIN_RETENTION_DAYS: u32 = 1;
pub const MAX_RETENTION_DAYS: u32 = 90;
pub const DEFAULT_RETENTION_DAYS: u32 = 7;
pub const MIN_MAX_TOTAL_MB: u32 = 1;
pub const MAX_MAX_TOTAL_MB: u32 = 1024;
pub const DEFAULT_MAX_TOTAL_MB: u32 = 20;
const SETTINGS_FILE: &str = "log-settings.json";

/// 落盘等级（只过滤写入磁盘的内容，不改变控制台输出）。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LauncherLogLevel {
    Error,
    Warn,
    #[default]
    Info,
    Debug,
    Trace,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct LogSettings {
    /// 是否启用落盘；`false` 立即停止写入（已有文件保留）
    pub enabled: bool,
    pub level: LauncherLogLevel,
    /// 保留最近 N 个自然日（含当天）
    pub retention_days: u32,
    /// 自有日志文件总大小上限（MB）
    pub max_total_mb: u32,
}

impl Default for LogSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            level: LauncherLogLevel::Info,
            retention_days: DEFAULT_RETENTION_DAYS,
            max_total_mb: DEFAULT_MAX_TOTAL_MB,
        }
    }
}

impl LogSettings {
    pub fn validate(&self) -> Result<()> {
        if !(MIN_RETENTION_DAYS..=MAX_RETENTION_DAYS).contains(&self.retention_days) {
            bail!(
                "保留天数必须在 {}-{} 之间",
                MIN_RETENTION_DAYS,
                MAX_RETENTION_DAYS
            );
        }
        if !(MIN_MAX_TOTAL_MB..=MAX_MAX_TOTAL_MB).contains(&self.max_total_mb) {
            bail!(
                "日志总容量上限必须在 {}-{} MB 之间",
                MIN_MAX_TOTAL_MB,
                MAX_MAX_TOTAL_MB
            );
        }
        Ok(())
    }

    pub fn max_total_bytes(&self) -> u64 {
        u64::from(self.max_total_mb) * 1024 * 1024
    }
}

/// `set_log_settings` 的局部更新入参；未传入字段保持原值。
#[derive(Deserialize, Default, Debug, Clone)]
#[serde(rename_all = "camelCase", default)]
pub struct LogSettingsUpdate {
    pub enabled: Option<bool>,
    pub level: Option<LauncherLogLevel>,
    pub retention_days: Option<u32>,
    pub max_total_mb: Option<u32>,
}

impl LogSettingsUpdate {
    pub fn apply_to(self, settings: &mut LogSettings) {
        if let Some(enabled) = self.enabled {
            settings.enabled = enabled;
        }
        if let Some(level) = self.level {
            settings.level = level;
        }
        if let Some(days) = self.retention_days {
            settings.retention_days = days;
        }
        if let Some(mb) = self.max_total_mb {
            settings.max_total_mb = mb;
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LogCleanupResult {
    pub removed_files: u32,
    /// 回收的字节数（含超限时截断当前文件释放的字节）
    pub removed_bytes: u64,
    pub remaining_files: u32,
    pub remaining_bytes: u64,
}

pub fn settings_path() -> Result<PathBuf> {
    Ok(dirs::config()?.join(SETTINGS_FILE))
}

/// 同步读取设置；文件缺失、损坏或越界一律回退默认值（不阻断启动）。
pub fn load() -> LogSettings {
    match settings_path() {
        Ok(path) => load_from_path(&path).unwrap_or_default(),
        Err(_) => LogSettings::default(),
    }
}

fn load_from_path(path: &Path) -> Option<LogSettings> {
    let text = fs::read_to_string(path).ok()?;
    let parsed: LogSettings = serde_json::from_str(&text).ok()?;
    // 非法数值不回写到磁盘，但内存中按默认值运行，避免异常配置导致无界增长。
    parsed.validate().ok()?;
    Some(parsed)
}

pub fn save(settings: &LogSettings) -> Result<()> {
    settings.validate()?;
    let path = settings_path()?;
    save_to_path(&path, settings)
}

fn save_to_path(path: &Path, settings: &LogSettings) -> Result<()> {
    let parent = path.parent().context("日志设置文件缺少所在目录")?;
    fs::create_dir_all(parent).context("创建日志设置目录失败")?;
    let data = serde_json::to_vec_pretty(settings).context("序列化日志设置失败")?;
    let temporary = path.with_file_name(format!(".log-settings-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temporary)
            .context("创建日志设置临时文件失败")?;
        file.write_all(&data).context("写入日志设置失败")?;
        file.sync_all().context("同步日志设置失败")?;
        drop(file);
        replace_file(&temporary, path).context("替换日志设置文件失败")?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)
}

#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    // std::fs::rename 在 Windows 上不能覆盖已存在的目标；设置文件不含秘密，
    // 先删除旧文件再改名即可满足“完整写入或保留旧值”的语义。
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(error) => {
            if to.exists() {
                fs::remove_file(to)?;
                fs::rename(from, to)
            } else {
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_contract() {
        let settings = LogSettings::default();
        assert!(settings.enabled);
        assert_eq!(settings.level, LauncherLogLevel::Info);
        assert_eq!(settings.retention_days, 7);
        assert_eq!(settings.max_total_mb, 20);
        assert!(settings.validate().is_ok());
        assert_eq!(settings.max_total_bytes(), 20 * 1024 * 1024);
    }

    #[test]
    fn ranges_are_enforced() {
        for days in [0, 91, u32::MAX] {
            let settings = LogSettings {
                retention_days: days,
                ..LogSettings::default()
            };
            assert!(settings.validate().is_err(), "days={days}");
        }
        for mb in [0, 1025, u32::MAX] {
            let settings = LogSettings {
                max_total_mb: mb,
                ..LogSettings::default()
            };
            assert!(settings.validate().is_err(), "mb={mb}");
        }
        let edges = LogSettings {
            enabled: false,
            level: LauncherLogLevel::Trace,
            retention_days: 90,
            max_total_mb: 1024,
        };
        assert!(edges.validate().is_ok());
    }

    #[test]
    fn settings_wire_format_is_camel_case() {
        let json = serde_json::to_value(LogSettings::default()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "enabled": true,
                "level": "info",
                "retentionDays": 7,
                "maxTotalMb": 20
            })
        );
        let level: LauncherLogLevel = serde_json::from_str("\"warn\"").unwrap();
        assert_eq!(level, LauncherLogLevel::Warn);
        assert!(serde_json::from_str::<LauncherLogLevel>("\"off\"").is_err());
    }

    #[test]
    fn partial_update_only_touches_given_fields() {
        let update: LogSettingsUpdate = serde_json::from_value(serde_json::json!({
            "enabled": false,
            "retentionDays": 30
        }))
        .unwrap();
        let mut settings = LogSettings::default();
        update.apply_to(&mut settings);
        assert_eq!(
            settings,
            LogSettings {
                enabled: false,
                level: LauncherLogLevel::Info,
                retention_days: 30,
                max_total_mb: 20,
            }
        );
    }

    #[test]
    fn save_load_roundtrip_and_corrupt_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log-settings.json");
        let custom = LogSettings {
            enabled: false,
            level: LauncherLogLevel::Debug,
            retention_days: 3,
            max_total_mb: 5,
        };
        save_to_path(&path, &custom).unwrap();
        assert_eq!(load_from_path(&path), Some(custom));
        // 越界内容不被接受
        fs::write(
            &path,
            r#"{"enabled":true,"level":"info","retentionDays":1000,"maxTotalMb":1}"#,
        )
        .unwrap();
        assert_eq!(load_from_path(&path), None);
        // 损坏 JSON
        fs::write(&path, "{ not json").unwrap();
        assert_eq!(load_from_path(&path), None);
        // 缺失字段使用默认值
        fs::write(&path, r#"{"level":"warn"}"#).unwrap();
        assert_eq!(
            load_from_path(&path),
            Some(LogSettings {
                level: LauncherLogLevel::Warn,
                ..LogSettings::default()
            })
        );
    }
}
