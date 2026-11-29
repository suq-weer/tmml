use std::sync::LazyLock;

use crate::appfile::dirs;
use crate::instance::InstanceConfig;
use anyhow::Result;
use futures_util::lock::Mutex;
use tauri::{AppHandle, Emitter};

/// 主配置在磁盘上被外部修改时广播的事件名（载荷为最新的 [`MainConfig`]）
pub const MAIN_CONFIG_CHANGED_EVENT: &str = "main-config-changed";

/// 全局外观方案（三选一，互斥）
#[derive(serde::Deserialize, serde::Serialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AppearanceScheme {
    /// 默认：不叠加任何背景图与窗口特效
    #[default]
    None,
    /// 自定义背景：标题栏 / 正文容器可使用自定义背景图片
    Custom,
    /// 透明窗口：窗口尝试亚克力透明（Windows 亚克力 / Linux 模糊），标题栏无背景色
    Transparent,
}

/// 标题栏高度变化（展开 20rem ↔ 收缩 4rem）时背景图的垂直对齐锚点
#[derive(serde::Deserialize, serde::Serialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BackgroundAnchor {
    #[default]
    Top,
    Center,
    Bottom,
}

/// 序列化统一采用 camelCase（与前端 `query_backend.ts` 及 `set_main_config` 入参
/// `MainConfigUpdate` 对齐）；各字段保留原蛇形名作为 alias，兼容旧版 config.json。
#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MainConfig {
    #[serde(alias = "accent_color")]
    pub accent_color: u32,
    #[serde(default, alias = "download_concurrency")]
    pub download_concurrency: u32,
    #[serde(default, alias = "mirror_url")]
    pub mirror_url: Option<String>,
    #[serde(default, alias = "download_sources")]
    pub download_sources: DownloadSources,
    /// 全局默认实例分辨率宽
    #[serde(default, alias = "default_width")]
    pub default_width: u32,
    /// 全局默认实例分辨率高
    #[serde(default, alias = "default_height")]
    pub default_height: u32,
    #[serde(default, alias = "default_jvm_args")]
    pub default_jvm_args: Vec<String>,
    #[serde(default, alias = "default_game_args")]
    pub default_game_args: Vec<String>,
    #[serde(default, alias = "default_launch_command_prefix")]
    pub default_launch_command_prefix: Vec<String>,
    #[serde(default, alias = "default_launch_command_suffix")]
    pub default_launch_command_suffix: Vec<String>,
    /// 全局默认 java 可执行程序路径（为空时使用 PATH 上的 java）
    #[serde(default, alias = "default_java_path")]
    pub default_java_path: Option<String>,
    /// 默认游戏档案 id（启动时自动切换到此档案；空表示未设置）
    #[serde(default, alias = "default_profile_id")]
    pub default_profile_id: Option<String>,
    /// 启动实例时是否执行 Java 兼容性检查（关闭后即使运行时版本过低也允许启动）
    #[serde(default = "default_true", alias = "java_compatibility_check")]
    pub java_compatibility_check: bool,
    /// 是否跟随系统强调色（开启时系统色变化会写入 accent_color 并应用；手动选色会自动关闭）
    #[serde(default = "default_true", alias = "follow_system_accent")]
    pub follow_system_accent: bool,
    /// 全局外观方案：none（默认）| custom（自定义背景）| transparent（透明窗口）
    #[serde(default, alias = "appearance_scheme")]
    pub appearance_scheme: AppearanceScheme,
    /// 标题栏自定义背景图文件名（存放于 `backgrounds/` 目录，配置只记录文件名）
    #[serde(default, alias = "titlebar_image")]
    pub titlebar_image: Option<String>,
    /// 标题栏是否跟随正文容器（共用整窗背景图，图片铺满整个窗口）
    #[serde(default, alias = "titlebar_follow_body")]
    pub titlebar_follow_body: bool,
    /// 标题栏高度变化时背景图的垂直对齐锚点
    #[serde(default, alias = "titlebar_anchor")]
    pub titlebar_anchor: BackgroundAnchor,
    /// 标题栏背景图融合度 0..100（越大越透明：0 完全显示图片，100 完全被默认底色覆盖）
    #[serde(default, alias = "titlebar_tint")]
    pub titlebar_tint: u32,
    /// 标题栏背景模糊半径（px）
    #[serde(default = "default_titlebar_blur", alias = "titlebar_blur")]
    pub titlebar_blur: u32,
    /// 正文容器自定义背景图文件名
    #[serde(default, alias = "body_image")]
    pub body_image: Option<String>,
    /// 正文容器背景图融合度 0..100
    #[serde(default, alias = "body_tint")]
    pub body_tint: u32,
    /// 正文容器背景模糊半径（px）
    #[serde(default, alias = "body_blur")]
    pub body_blur: u32,
}

/// 下载生态各自独立选择来源；密钥绝不进入配置或广播。
#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Official,
    Bmclapi,
    Mcim,
    Custom,
}

#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct SourceConfig {
    pub source: Source,
    pub custom_base_url: Option<String>,
    pub fallback_to_official: bool,
}

impl Default for SourceConfig {
    fn default() -> Self {
        Self {
            source: Source::Official,
            custom_base_url: None,
            fallback_to_official: true,
        }
    }
}

#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadSources {
    pub minecraft: SourceConfig,
    pub fabric: SourceConfig,
    pub neoforge: SourceConfig,
    pub modrinth: SourceConfig,
    pub curseforge: SourceConfig,
}

pub fn normalize_source_url(raw: &str) -> Result<String> {
    let url = reqwest::Url::parse(raw.trim())?;
    anyhow::ensure!(
        matches!(url.scheme(), "http" | "https") && url.host_str().is_some(),
        "来源 URL 必须为 http(s)"
    );
    anyhow::ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "来源 URL 不可包含凭据、query 或 fragment"
    );
    Ok(url.as_str().trim_end_matches('/').to_string())
}

impl DownloadSources {
    pub fn validate(&mut self) -> Result<()> {
        for entry in [
            &mut self.minecraft,
            &mut self.fabric,
            &mut self.neoforge,
            &mut self.modrinth,
            &mut self.curseforge,
        ] {
            if let Some(raw) = &entry.custom_base_url {
                entry.custom_base_url = if raw.trim().is_empty() {
                    None
                } else {
                    Some(normalize_source_url(raw)?)
                };
            }
            anyhow::ensure!(
                entry.source != Source::Custom || entry.custom_base_url.is_some(),
                "自定义来源需要 URL"
            );
        }
        anyhow::ensure!(
            !matches!(self.minecraft.source, Source::Mcim)
                && !matches!(self.fabric.source, Source::Mcim)
                && !matches!(self.neoforge.source, Source::Mcim),
            "MCIM 仅支持 Modrinth / CurseForge"
        );
        anyhow::ensure!(
            !matches!(self.modrinth.source, Source::Bmclapi)
                && !matches!(self.curseforge.source, Source::Bmclapi),
            "BMCLAPI 不支持 Modrinth / CurseForge"
        );
        Ok(())
    }
}

fn parse_config(text: &str) -> Result<MainConfig> {
    let value: serde_json::Value = serde_json::from_str(text)?;
    let mut config: MainConfig = serde_json::from_value(value.clone())?;
    if value.get("downloadSources").is_none() && value.get("download_sources").is_none() {
        if let Some(raw) = config
            .mirror_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            let base = normalize_source_url(raw)?;
            let source = if base == "https://bmclapi2.bangbang93.com" {
                Source::Bmclapi
            } else {
                Source::Custom
            };
            let migrated = SourceConfig {
                source,
                custom_base_url: Some(base),
                fallback_to_official: true,
            };
            // Legacy mirrorUrl only affected Minecraft; do not opt other ecosystems in.
            config.download_sources.minecraft = migrated;
        }
    }
    config.download_sources.validate()?;
    Ok(config)
}

/// 布尔字段的默认值：兼容性检查默认开启
fn default_true() -> bool {
    true
}

/// 标题栏模糊的默认值。
///
/// 必须显式声明：`#[serde(default)]` 对 `u32` 会取 `0`，会覆盖掉
/// `MainConfig::default()` 里的非零值（旧配置文件升级时会丢掉这个默认值）。
fn default_titlebar_blur() -> u32 {
    8
}

/// 背景图模糊半径上限（px），避免极端参数把 WebView 合成拖垮
pub const MAX_BACKGROUND_BLUR: u32 = 64;

/// 规范化背景图文件名：空白视为「清除」（`None`），并且只保留文件名部分，
/// 避免把路径写进配置（也杜绝 `../` 之类的路径穿越）。
pub fn normalize_background_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let name = std::path::Path::new(trimmed)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| trimmed.to_string());
    let name = name.trim().to_string();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

impl Default for MainConfig {
    fn default() -> Self {
        Self {
            accent_color: 0x4a92cb,
            download_concurrency: 16,
            mirror_url: None,
            download_sources: DownloadSources::default(),
            default_width: 800,
            default_height: 600,
            default_jvm_args: Vec::new(),
            default_game_args: Vec::new(),
            default_launch_command_prefix: Vec::new(),
            default_launch_command_suffix: Vec::new(),
            default_java_path: None,
            default_profile_id: None,
            java_compatibility_check: true,
            follow_system_accent: true,
            appearance_scheme: AppearanceScheme::None,
            titlebar_image: None,
            titlebar_follow_body: false,
            titlebar_anchor: BackgroundAnchor::Top,
            titlebar_tint: 0,
            titlebar_blur: 8,
            body_image: None,
            body_tint: 0,
            body_blur: 0,
        }
    }
}

struct ConfigState {
    config: MainConfig,
    loaded: bool,
}

static STATE: LazyLock<Mutex<ConfigState>> = LazyLock::new(|| {
    Mutex::new(ConfigState {
        config: MainConfig::default(),
        loaded: false,
    })
});

fn config_file() -> Result<std::path::PathBuf> {
    Ok(dirs::config()?.join("config.json"))
}

fn load_from_disk() -> Result<MainConfig> {
    let path = config_file()?;
    if !path.exists() {
        // 首次启动无配置文件时，直接生成默认配置
        let defaults = MainConfig::default();
        save_to_disk(&defaults)?;
        return Ok(defaults);
    }
    let data = std::fs::read_to_string(&path)?;
    parse_config(&data)
}

fn save_to_disk(config: &MainConfig) -> Result<()> {
    let path = config_file()?;
    atomic_save(&path, config)
}

/// 同目录临时文件写完并同步后替换；任何替换前的失败都保留原文件。
fn atomic_save(path: &std::path::Path, config: &MainConfig) -> Result<()> {
    use std::io::Write;
    let temporary = path.with_file_name(format!(".config-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let data = serde_json::to_vec_pretty(config)?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(&data)?;
        file.sync_all()?;
        drop(file);
        replace_file(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(not(windows))]
fn replace_file(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(windows)]
fn replace_file(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    // MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0x1 | 0x8) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn persist_update(
    config: &mut MainConfig,
    f: impl FnOnce(&mut MainConfig),
    save: impl FnOnce(&MainConfig) -> Result<()>,
) -> Result<()> {
    let mut candidate = config.clone();
    f(&mut candidate);
    save(&candidate)?;
    *config = candidate;
    Ok(())
}

impl MainConfig {
    /// 获取当前配置（首次调用时会从磁盘读取并缓存）
    pub async fn get() -> MainConfig {
        let mut guard = STATE.lock().await;
        if !guard.loaded {
            match load_from_disk() {
                Ok(config) => guard.config = config,
                Err(e) => tracing::warn!("读取配置文件失败，使用默认配置: {}", e),
            }
            guard.loaded = true;
        }
        guard.config.clone()
    }

    /// 修改配置并持久化到磁盘
    pub async fn update(f: impl FnOnce(&mut MainConfig)) -> Result<MainConfig> {
        let mut guard = STATE.lock().await;
        if !guard.loaded {
            match load_from_disk() {
                Ok(config) => guard.config = config,
                Err(e) => tracing::warn!("读取配置文件失败，使用默认配置: {}", e),
            }
            guard.loaded = true;
        }
        persist_update(&mut guard.config, f, save_to_disk)?;
        Ok(guard.config.clone())
    }

    /// 由全局默认配置构造实例默认配置（作为实例配置的托底）
    pub fn instance_defaults(&self) -> InstanceConfig {
        InstanceConfig {
            launch_command_prefix: self.default_launch_command_prefix.clone(),
            launch_command_suffix: self.default_launch_command_suffix.clone(),
            java_path: self.default_java_path.clone(),
            jvm_args: self.default_jvm_args.clone(),
            game_args: self.default_game_args.clone(),
            width: Some(self.default_width),
            height: Some(self.default_height),
        }
    }
}

// | 配置文件外部变化监听 |

/// 事件去抖时长：编辑器保存常触发多次事件，合并为一次处理
const WATCH_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);

/// 监听 `config.json` 的外部变化（其他进程写入或手动编辑），重载内存缓存并广播
/// [`MAIN_CONFIG_CHANGED_EVENT`]。
///
/// 监听的是**配置目录**而非单个文件：编辑器保存普遍采用「写临时文件 + rename 替换」，
/// 盯单文件会失去监听；事件再按文件名过滤。本进程自身写入造成的回声通过
/// 「解析后的配置与内存缓存是否一致」判定并忽略，因此不会形成事件环。
pub fn spawn_watcher(app: AppHandle) {
    use notify::{RecursiveMode, Watcher};

    let Ok(dir) = dirs::config() else {
        tracing::warn!("无法定位配置目录，跳过配置文件监听");
        return;
    };

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        let Ok(event) = result else {
            return;
        };
        if is_config_change(&event) {
            let _ = tx.send(());
        }
    });

    let mut watcher = match watcher {
        Ok(watcher) => watcher,
        Err(e) => {
            tracing::warn!("创建配置文件监听器失败: {}", e);
            return;
        }
    };
    if let Err(e) = watcher.watch(&dir, RecursiveMode::NonRecursive) {
        tracing::warn!("监听配置目录失败: {}", e);
        return;
    }

    tauri::async_runtime::spawn(async move {
        // watcher 必须保活：随任务一起存活，任务结束前监听不会中断
        let _watcher = watcher;
        while rx.recv().await.is_some() {
            tokio::time::sleep(WATCH_DEBOUNCE).await;
            // 丢弃去抖窗口内的后续事件
            while rx.try_recv().is_ok() {}
            reload_from_disk(&app).await;
        }
    });
}

/// Ignore access events: reading the file during reload must not queue another reload.
fn is_config_change(event: &notify::Event) -> bool {
    matches!(
        event.kind,
        notify::EventKind::Create(_) | notify::EventKind::Modify(_) | notify::EventKind::Remove(_)
    ) && event.paths.iter().any(|path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("config.json"))
    })
}

/// 读取磁盘配置；仅当与内存缓存不同才更新并广播
async fn reload_from_disk(app: &AppHandle) {
    let path = match config_file() {
        Ok(path) => path,
        Err(e) => {
            tracing::warn!("定位配置文件失败: {}", e);
            return;
        }
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let Some(config) = apply_external_text(&text).await else {
        return;
    };
    tracing::info!("检测到配置文件外部变化，已重新加载");
    if let Err(e) = app.emit(MAIN_CONFIG_CHANGED_EVENT, &config) {
        tracing::warn!("广播配置变更事件失败: {}", e);
    }
}

/// 用外部文本覆盖内存缓存；与缓存一致（自身写入的回声）或解析失败时返回 `None`
async fn apply_external_text(text: &str) -> Option<MainConfig> {
    let incoming: MainConfig = match parse_config(text) {
        Ok(config) => config,
        Err(e) => {
            // 可能是写入中的半成品，忽略本次变化，等待下一次事件
            tracing::debug!("配置文件解析失败，忽略本次变化: {}", e);
            return None;
        }
    };

    let mut guard = STATE.lock().await;
    apply_external_config(&mut guard, incoming)
}

fn apply_external_config(state: &mut ConfigState, incoming: MainConfig) -> Option<MainConfig> {
    // Compare parsed values so whitespace, key order and legacy aliases do not count as edits.
    if !state.loaded || state.config == incoming {
        return None;
    }
    state.config = incoming.clone();
    Some(incoming)
}

#[cfg(test)]
mod source_tests {
    use super::*;
    #[test]
    fn config_reads_do_not_schedule_reload_but_writes_and_replacements_do() {
        use notify::event::{
            AccessKind, CreateKind, DataChange, ModifyKind, RemoveKind, RenameMode,
        };
        use notify::{Event, EventKind};
        let event = |kind, name: &str| Event::new(kind).add_path(name.into());
        assert!(!is_config_change(&event(
            EventKind::Access(AccessKind::Read),
            "config.json"
        )));
        for kind in [
            EventKind::Create(CreateKind::File),
            EventKind::Modify(ModifyKind::Data(DataChange::Content)),
            EventKind::Modify(ModifyKind::Name(RenameMode::To)),
            EventKind::Remove(RemoveKind::File),
        ] {
            assert!(is_config_change(&event(kind, "config.json")));
            assert!(!is_config_change(&event(kind, ".config-temporary.tmp")));
        }
    }

    #[test]
    fn equivalent_external_config_is_ignored_and_real_change_is_applied_once() {
        let mut state = ConfigState {
            config: MainConfig::default(),
            loaded: true,
        };
        let mut json = serde_json::to_value(&state.config).unwrap();
        let object = json.as_object_mut().unwrap();
        let accent = object.remove("accentColor").unwrap();
        object.insert("accent_color".into(), accent);
        let text = format!("{}\n", serde_json::to_string(&json).unwrap());
        assert!(apply_external_config(&mut state, parse_config(&text).unwrap()).is_none());
        let mut changed = state.config.clone();
        changed.default_width += 100;
        assert_eq!(
            apply_external_config(&mut state, changed.clone()),
            Some(changed.clone())
        );
        assert!(apply_external_config(&mut state, changed).is_none());
    }

    #[test]
    fn failed_persistence_does_not_publish_candidate() {
        let mut config = MainConfig::default();
        let original = config.accent_color;
        assert!(persist_update(
            &mut config,
            |c| c.accent_color = 123,
            |_| anyhow::bail!("write failed")
        )
        .is_err());
        assert_eq!(config.accent_color, original);
    }

    #[test]
    fn atomic_save_replaces_and_cleans_failed_temporary() {
        let dir = std::env::temp_dir().join(format!("tmml-config-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, "old").unwrap();
        atomic_save(&path, &MainConfig::default()).unwrap();
        assert!(parse_config(&std::fs::read_to_string(&path).unwrap()).is_ok());
        let blocked = dir.join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        assert!(atomic_save(&blocked, &MainConfig::default()).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn migrates_only_when_new_field_is_absent() {
        let legacy =
            parse_config(r#"{"accentColor":1,"mirrorUrl":"https://bmclapi2.bangbang93.com/"}"#)
                .unwrap();
        assert_eq!(legacy.download_sources.minecraft.source, Source::Bmclapi);
        assert_eq!(legacy.download_sources.fabric.source, Source::Official);
        assert_eq!(legacy.download_sources.neoforge.source, Source::Official);
        assert_eq!(legacy.download_sources.modrinth.source, Source::Official);
        let explicit = parse_config(r#"{"accentColor":1,"mirrorUrl":"https://bmclapi2.bangbang93.com","downloadSources":{}}"#).unwrap();
        assert_eq!(explicit.download_sources.fabric.source, Source::Official);
        let value = serde_json::to_value(legacy).unwrap();
        assert_eq!(value["downloadSources"]["minecraft"]["source"], "bmclapi");
        assert!(value.to_string().find("TMML_CURSEFORGE_API_KEY").is_none());
    }
    #[test]
    fn source_urls_reject_credentials_and_non_http() {
        for raw in [
            "file:///tmp/a",
            "https://user:pass@example.com",
            "https://example.com?q=1",
            "https://example.com/#a",
        ] {
            assert!(normalize_source_url(raw).is_err(), "{raw}");
        }
        assert_eq!(
            normalize_source_url(" https://example.com/base/ ").unwrap(),
            "https://example.com/base"
        );
        assert_eq!(
            MainConfig::default().download_sources,
            DownloadSources::default()
        );
    }
}
