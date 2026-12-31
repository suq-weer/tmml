#![allow(linker_messages)]

pub mod appearance;
pub mod appfile;
mod auth_microsoft;
mod auth_yggdrasil;
pub mod config;
pub mod content;
pub mod downloader;
pub mod instance;
mod instance_browser;
pub mod java;
pub mod jdk;
pub mod launcher;
pub mod loader;
mod log;
mod maintenance_cache;
mod performance;
pub mod platform;
pub mod profile;
mod profile_auth;
pub mod runtime;
pub mod secrets;
pub mod skin;
mod tasks;
pub mod theme;
pub mod util;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, LazyLock,
};

use crate::{
    appfile::dirs,
    config::{normalize_background_name, MainConfig, MAX_BACKGROUND_BLUR},
    downloader::{
        deserializer,
        minecraft::{DownloadFinished, MinecraftDownloader, DOWNLOAD_FINISHED_EVENT},
        net,
        provider::{
            get_minecraft_version_paged, refresh_manifest, VersionMode, VersionPage, VER_ALL,
        },
    },
    util::theme_color_to_hex,
};
use system_theme::SystemTheme;
use tauri::Emitter;
use tauri_plugin_tracing::LevelFilter;

/// 首页「系统资源」卡片用：返回最近一次轮询间隔内的平均 CPU 占用与内存情况
#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct SystemStats {
    /// 最近一次采样周期内的平均 CPU 占用率（0~100）
    cpu_usage: f32,
    /// 物理内存总量（字节）
    total_mem: u64,
    /// 已使用物理内存（字节）
    used_mem: u64,
    /// 逻辑核心数
    cpu_count: usize,
}

#[tauri::command]
fn get_system_stats() -> Result<SystemStats, String> {
    use std::sync::Mutex;

    static SYSTEM: LazyLock<Mutex<sysinfo::System>> =
        LazyLock::new(|| Mutex::new(sysinfo::System::new()));

    let mut sys = SYSTEM
        .lock()
        .map_err(|e| format!("获取系统状态锁失败: {e}"))?;

    sys.refresh_memory();
    // CPU 占用需要以两次刷新之间的时间差为采样周期计算，
    // 首次调用会建立基线，此后返回的即是距上次轮询的平均占用率。
    sys.refresh_cpu_usage();

    Ok(SystemStats {
        cpu_usage: sys.global_cpu_usage(),
        total_mem: sys.total_memory(),
        used_mem: sys.used_memory(),
        cpu_count: sys.cpus().len(),
    })
}

#[tauri::command]
async fn get_system_color() -> anyhow::Result<String, String> {
    let theme = SystemTheme::new().map_err(|e| format!("获取系统主题失败: {}", e))?;
    let accent_color = theme_color_to_hex(
        theme
            .get_accent()
            .map_err(|e| format!("未找到系统强调色: {}", e))?,
    );
    tracing::debug!("系统强调色: {}", accent_color);
    Ok(accent_color)
}

/// 强制重新拉取 Minecraft 版本清单（下载页「刷新」按钮使用）。
///
/// 平时版本列表优先复用启动时载入的内存/本地缓存，这里绕过缓存直接联网获取，
/// 并把新清单同时写回内存缓存与本地 `version_manifest.json`，使后续分页查询
/// （含 VER_ALL）都基于最新数据。失败时不改动既有缓存。
#[tauri::command]
async fn refresh_minecraft_versions() -> Result<(), String> {
    refresh_manifest()
        .await
        .map(|_| ())
        .map_err(|e| format!("{:#}", e))
}

/// 分页获取我的世界版本列表
#[tauri::command]
async fn get_minecraft_version(
    size: Option<u32>,
    page: Option<u32>,
    version_mode: Option<VersionMode>,
) -> Result<VersionPage, String> {
    get_minecraft_version_paged(
        size.unwrap_or(20),
        page.unwrap_or(1),
        version_mode.unwrap_or(VersionMode::ALL),
    )
    .await
    .map_err(|e| e.to_string())
}

/// 获取 1.21.1 的版本 JSON
#[tauri::command]
async fn get_version() -> Result<deserializer::VersionContent, tauri::Error> {
    // 获取 1.21.1 版本 JSON URL
    let provider = VER_ALL
        .lock()
        .await
        .ver
        .as_ref()
        .ok_or_else(|| tauri::Error::Anyhow(anyhow::anyhow!("获取不到 version_manifest")))?
        .clone();
    for version in &provider.versions {
        if version.id == "1.21.1" {
            match net::fetch_and_parse_json::<deserializer::VersionContent>(&version.url.to_owned())
                .await
            {
                Ok(data) => return Ok(data),
                Err(e) => {
                    return Err(tauri::Error::Anyhow(anyhow::anyhow!(
                        "获取 1.21.1.json 失败: {}",
                        e
                    )));
                }
            };
        }
    }
    return Err(tauri::Error::Anyhow(anyhow::anyhow!(
        "未找到 1.21.1 (这是一个未预料的错误！)"
    )));
}

/// 全局 Toast 事件名，前端通过 listen("toast", ...) 被动接收
pub const TOAST_EVENT: &str = "toast";

#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ToastPayload {
    pub level: String,
    pub title: String,
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
    /// 本次安装尝试的唯一标识（与实例目录分离），用于多实例并发时区分进度与取消
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_id: Option<String>,
    /// 本次安装的加载器类型（"fabric"/"neoforge"；纯净原版为 None），
    /// 供前端在加载器尚未开始安装时即展示对应阶段
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loader_kind: Option<String>,
    /// 是否会在加载器安装后追加 Fabric API（仅 Fabric 生效）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub with_fabric_api: Option<bool>,
    /// 附加项内容安装的类型（"mod"/"resourcepack"/"shader"/"map"；实例创建为空），
    /// 供前端只展示内容安装阶段
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_kind: Option<String>,
    /// 本次实例创建是否会在安装完成后应用整合包内容
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_modpack: Option<bool>,
}

/// 下载指定版本的全部 Minecraft 文件并建立实例，全程通过 minecraft-download-progress 事件向前端推送进度。
/// 实例以「实例名清洗后的目录名」为唯一标识，同一版本可安装多个名称互异的实例共存。
/// 若传入 loader，则原版下载完成后立即安装加载器并合并写回版本 JSON。
#[tauri::command]
async fn download_minecraft_version(
    app: tauri::AppHandle,
    version_id: String,
    instance_name: Option<String>,
    instance_config: Option<instance::InstanceConfig>,
    loader: Option<loader::LoaderRequest>,
    modpack: Option<content::ModpackRequest>,
    install_id: Option<String>,
) -> Result<String, String> {
    let raw = instance_name.as_deref().unwrap_or(&version_id);
    let cleaned = instance::sanitize_dir_name(raw);
    let dir_name = if cleaned.is_empty() {
        instance::sanitize_dir_name(&version_id)
    } else {
        cleaned
    };
    if dir_name.is_empty() {
        return Err("实例目录名不能为空".into());
    }
    let task_id = install_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let registration = tasks::register(&task_id, &dir_name)?;
    let accepted_id = task_id.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = run_minecraft_task(
            app,
            version_id,
            instance_name,
            instance_config,
            loader,
            modpack,
            task_id,
            dir_name,
            registration,
        )
        .await
        {
            tracing::warn!(%error, "实例安装任务结束");
        }
    });
    Ok(accepted_id)
}

async fn run_minecraft_task(
    app: tauri::AppHandle,
    version_id: String,
    instance_name: Option<String>,
    instance_config: Option<instance::InstanceConfig>,
    loader: Option<loader::LoaderRequest>,
    modpack: Option<content::ModpackRequest>,
    install_id: String,
    dir_name: String,
    registration: tasks::Registration,
) -> Result<(), String> {
    let cancel = registration.cancel.clone();
    let has_loader = loader.is_some();
    let has_modpack = modpack.is_some();
    // 加载器类型/是否追加 Fabric API 在此刻即确定，随所有 toast 下发，
    // 使前端不必等加载器阶段产生进度才展示对应流程
    let loader_kind = loader.as_ref().map(|l| l.kind.as_str().to_string());
    let with_fabric_api = loader.as_ref().map(|l| l.with_fabric_api);
    let config = MainConfig::get().await;
    let defaults = config.instance_defaults();

    let start_title = match &loader {
        Some(req) => format!(
            "开始下载并安装 {} {} ({})",
            req.kind.as_str(),
            version_id,
            req.version
        ),
        None => format!("开始下载 {}", version_id),
    };
    let _ = app.emit(
        TOAST_EVENT,
        &ToastPayload {
            level: "info".into(),
            title: start_title,
            message: None,
            kind: Some("download".into()),
            version_id: Some(version_id.clone()),
            install_id: Some(install_id.clone()),
            loader_kind: loader_kind.clone(),
            with_fabric_api,
            content_kind: None,
            is_modpack: Some(has_modpack),
        },
    );

    let downloader = MinecraftDownloader::new(
        app.clone(),
        config,
        cancel.clone(),
        dir_name.clone(),
        install_id.clone(),
    );
    let result = run_install_with_loader(
        &downloader,
        &app,
        &version_id,
        &dir_name,
        &install_id,
        &cancel,
        instance_name.clone(),
        instance_config,
        &defaults,
        loader,
        modpack,
    )
    .await;
    let cancelled = cancel.load(Ordering::Relaxed);
    let (success, error, toast) = if cancelled {
        (
            false,
            Some("下载已取消".into()),
            ToastPayload {
                level: "warning".into(),
                title: if has_loader {
                    format!("下载并安装已取消 {}", version_id)
                } else {
                    format!("下载已取消 {}", version_id)
                },
                message: Some("下载已取消".into()),
                kind: Some("download".into()),
                version_id: Some(version_id.clone()),
                install_id: Some(install_id.clone()),
                loader_kind: loader_kind.clone(),
                with_fabric_api,
                content_kind: None,
                is_modpack: Some(has_modpack),
            },
        )
    } else {
        match result {
            Ok(_) => (
                true,
                None,
                ToastPayload {
                    level: "success".into(),
                    title: if has_loader {
                        format!("下载并安装完成 {}", version_id)
                    } else {
                        format!("下载完成 {}", version_id)
                    },
                    message: Some(if has_loader {
                        "下载并安装完成".into()
                    } else {
                        "下载完成".into()
                    }),
                    kind: Some("download".into()),
                    version_id: Some(version_id.clone()),
                    install_id: Some(install_id.clone()),
                    loader_kind: loader_kind.clone(),
                    with_fabric_api,
                    content_kind: None,
                    is_modpack: Some(has_modpack),
                },
            ),
            Err(e) => {
                // `{:#}` 打印 anyhow 的完整因果链：只输出最外层 context 会把真正的
                // 原因（HTTP 状态码 / 超时 / 解析失败）吞掉，导致日志无法定位问题
                tracing::error!("下载 {} 失败: {:#}", version_id, e);
                (
                    false,
                    Some(format!("{:#}", e)),
                    ToastPayload {
                        level: "error".into(),
                        title: if has_loader {
                            format!("下载或安装失败 {}", version_id)
                        } else {
                            format!("下载失败 {}", version_id)
                        },
                        message: Some(format!("{:#}", e)),
                        kind: Some("download".into()),
                        version_id: Some(version_id.clone()),
                        install_id: Some(install_id.clone()),
                        loader_kind: loader_kind.clone(),
                        with_fabric_api,
                        content_kind: None,
                        is_modpack: Some(has_modpack),
                    },
                )
            }
        }
    };
    let _ = app.emit(TOAST_EVENT, &toast);
    let _ = app.emit(
        DOWNLOAD_FINISHED_EVENT,
        &DownloadFinished {
            version_id: version_id.clone(),
            install_id: install_id.clone(),
            success,
            error: error.clone(),
        },
    );
    drop(registration);
    match error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// 下载原版 ->（可选）安装加载器 ->（可选）应用整合包 -> 创建实例 的完整链路
#[allow(clippy::too_many_arguments)]
async fn run_install_with_loader(
    downloader: &MinecraftDownloader,
    app: &tauri::AppHandle,
    version_id: &str,
    dir_name: &str,
    install_id: &str,
    cancel: &Arc<AtomicBool>,
    instance_name: Option<String>,
    instance_config: Option<instance::InstanceConfig>,
    defaults: &instance::InstanceConfig,
    loader: Option<loader::LoaderRequest>,
    modpack: Option<content::ModpackRequest>,
) -> anyhow::Result<()> {
    // Resolve the pack's exact dependencies during installation, before writing vanilla files.
    let mut loader = loader;
    let prepared = if let Some(req) = &modpack {
        let pack = content::modpack::prepare(req.source, &req.version_id, Some(cancel)).await?;
        loader = Some(content::modpack::resolve_loader(
            &pack.info,
            version_id,
            loader.as_ref(),
        )?);
        Some(pack)
    } else {
        None
    };
    // 1. 下载原版
    let content = downloader.download_version(version_id).await?;

    let dot_minecraft = dirs::dot_minecraft()?;
    let game_dir = dot_minecraft.join("versions").join(dir_name);

    // 2. 安装加载器（若选择）
    if let Some(req) = loader {
        let java_bin = {
            let cfg_java = instance_config.as_ref().and_then(|c| c.java_path.clone());
            cfg_java
                .or_else(|| defaults.java_path.clone())
                .unwrap_or_else(|| "java".to_string())
        };
        let ctx = loader::InstallContext {
            game_dir: game_dir.clone(),
            libraries_dir: dot_minecraft.join("libraries"),
            dot_minecraft,
            client_jar: game_dir.join(format!("{}.jar", version_id)),
            java_bin,
            base: content.clone(),
            app: app.clone(),
            version_id: version_id.to_string(),
            install_id: install_id.to_string(),
            cancel: cancel.clone(),
        };
        loader::install_loader(
            req.kind,
            version_id,
            &req.version,
            req.with_fabric_api,
            &ctx,
        )
        .await?;
    }

    // 3. 应用整合包（若选择）：在原版与加载器就绪后，把整合包内容铺入同一实例目录
    if let Some(pack) = prepared {
        content::modpack::apply(app, &game_dir, pack, version_id, install_id, cancel.clone())
            .await?;
    }

    // 4. 创建实例（注册到实例列表）
    instance::create(
        version_id,
        instance_name,
        instance_config,
        defaults,
        dir_name,
    )?;
    Ok(())
}

/// 列出指定 Minecraft 版本可用的加载器版本
#[tauri::command]
async fn list_loader_versions(
    kind: loader::LoaderKind,
    minecraft_version: String,
) -> Result<Vec<loader::LoaderVersion>, String> {
    loader::list_loader_versions(kind, &minecraft_version)
        .await
        .map_err(|e| e.to_string())
}

/// 按安装尝试 ID 取消，原版下载、加载器与附加项共用同一标识。
#[tauri::command]
async fn cancel_minecraft_download(install_id: String) -> Result<(), String> {
    tasks::cancel(&install_id);
    Ok(())
}

/// 获取全部已创建的 Minecraft 实例
#[tauri::command]
async fn list_instances() -> Result<Vec<instance::MinecraftInstance>, String> {
    instance::list().map_err(|e| e.to_string())
}

/// 获取全部实例（附带加载器探测结果），供附加项安装向导选择目标实例
#[tauri::command]
async fn list_instances_detailed() -> Result<Vec<instance::InstanceSummary>, String> {
    instance::list_detailed().map_err(|e| e.to_string())
}

// | 内容下载（模组 / 整合包 / 资源包 / 光影 / 地图） |

/// 搜索内容（分页）。`source` 目前仅 Modrinth 可用，CurseForge 会返回明确错误
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn search_content(
    source: content::ContentSource,
    kind: content::ContentKind,
    query: Option<String>,
    game_version: Option<String>,
    loader: Option<String>,
    sort: Option<String>,
    offset: Option<u32>,
    limit: Option<u32>,
) -> Result<content::ContentPage, String> {
    content::search(
        source,
        kind,
        query,
        game_version,
        loader,
        sort,
        offset,
        limit,
    )
    .await
    .map_err(|e| e.to_string())
}

/// 列出某项目的全部版本（可按游戏版本 / 加载器过滤）
#[tauri::command]
async fn list_content_versions(
    source: content::ContentSource,
    kind: content::ContentKind,
    project_id: String,
    game_version: Option<String>,
    loader: Option<String>,
) -> Result<Vec<content::ContentVersion>, String> {
    content::list_versions(source, kind, project_id, game_version, loader)
        .await
        .map_err(|e| e.to_string())
}

/// 读取单个内容版本详情
#[tauri::command]
async fn get_content_version(
    source: content::ContentSource,
    version_id: String,
) -> Result<content::ContentVersion, String> {
    content::get_version(source, version_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_modpack_metadata(
    source: content::ContentSource,
    version_id: String,
) -> Result<content::modpack::ModpackMetadata, String> {
    content::modpack::metadata(source, &version_id)
        .await
        .map_err(|e| format!("{e:#}"))
}

/// 递归解析所选版本的依赖，返回待安装文件清单
#[tauri::command]
async fn resolve_content_dependencies(
    source: content::ContentSource,
    kind: content::ContentKind,
    version_id: String,
    game_version: Option<String>,
    loader: Option<String>,
    include_optional: Option<bool>,
) -> Result<Vec<content::InstallFile>, String> {
    content::resolve_dependencies(
        source,
        kind,
        version_id,
        game_version,
        loader,
        include_optional.unwrap_or(false),
    )
    .await
    .map_err(|e| e.to_string())
}

/// 把内容文件安装进指定实例（复用同一套进度事件与取消机制）
#[tauri::command]
async fn install_content(
    app: tauri::AppHandle,
    instance_id: String,
    kind: content::ContentKind,
    files: Vec<content::InstallFile>,
    install_id: String,
    upgrade: Option<content::install::ContentUpgrade>,
) -> Result<String, String> {
    if files.is_empty() || kind.install_dir().is_none() {
        return Err("没有可安装的内容文件".into());
    }
    for file in &files {
        content::install::sanitize_file_name(&file.filename).map_err(|e| e.to_string())?;
    }
    if let Some(request) = &upgrade {
        content::install::validate_upgrade_request(&instance_id, kind, request, &files)
            .map_err(|e| format!("{e:#}"))?;
    }
    let info = instance::get(&instance_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "目标实例不存在".to_string())?;
    let target_dir = instance::game_dir(&instance_id).map_err(|e| e.to_string())?;
    if !target_dir.is_dir() {
        return Err("目标实例目录不存在".into());
    }
    // Resolve registry aliases to the same directory key used by vanilla installs.
    let target = target_dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "目标实例目录名无效".to_string())?;
    let registration = tasks::register(&install_id, target)?;
    let accepted_id = install_id.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = content::install::install_content(
            app,
            instance_id,
            kind,
            files,
            install_id,
            info,
            registration,
            upgrade,
        )
        .await
        {
            tracing::warn!(%error, "内容安装任务结束");
        }
    });
    Ok(accepted_id)
}

/// 获取单个实例的完整信息（含配置），不存在返回 null
/// `instance_id` 为实例标识（＝实例目录名）
#[tauri::command]
async fn get_instance(instance_id: String) -> Result<Option<instance::InstanceInfo>, String> {
    instance::get(&instance_id).map_err(|e| e.to_string())
}

/// 更新实例的名称与配置
#[tauri::command]
async fn update_instance(
    instance_id: String,
    name: Option<String>,
    config: Option<instance::InstanceConfig>,
) -> Result<instance::InstanceInfo, String> {
    let defaults = MainConfig::get().await.instance_defaults();
    instance::update(&instance_id, name, config, &defaults).map_err(|e| e.to_string())
}

/// 永久删除实例及其独立游戏目录。
#[tauri::command]
async fn delete_instance(instance_id: String) -> Result<(), String> {
    let target_dir = instance::game_dir(&instance_id).map_err(|e| e.to_string())?;
    let target = target_dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "目标实例目录名无效".to_string())?;
    // Hold the same target reservation as installation tasks until deletion completes.
    let _reservation = tasks::register(&format!("delete-{}", uuid::Uuid::new_v4()), target)?;
    let _guard = instance::LIFECYCLE_LOCK.lock().map_err(|e| e.to_string())?;
    if launcher::has_active_instance(&instance_id) {
        return Err("请先停止此实例的游戏会话，再删除实例".to_string());
    }
    instance::delete(&instance_id).map_err(|e| e.to_string())
}

/// 列出全部游戏档案
#[tauri::command]
async fn list_game_profiles() -> Result<Vec<profile::GameProfile>, String> {
    profile::list().map_err(|e| e.to_string())
}

#[tauri::command]
async fn create_offline_profile(
    username: String,
    skin_data: Option<String>,
    skin_model: Option<String>,
) -> Result<profile::GameProfile, String> {
    tauri::async_runtime::spawn_blocking(move || {
        profile::create_offline(&username, skin_data.as_deref(), skin_model.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn preview_offline_skin(username: String) -> Result<skin::SkinPreview, String> {
    skin::preview_offline(username.trim())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn preview_authenticated_skin(
    flow_id: String,
    uuid: String,
) -> Result<profile_auth::SkinPreview, String> {
    profile_auth::preview_authenticated(&flow_id, &uuid)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn begin_microsoft_login(flow_id: String) -> Result<auth_microsoft::DeviceCode, String> {
    profile_auth::begin_microsoft(flow_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn wait_microsoft_login(flow_id: String) -> Result<profile_auth::Player, String> {
    profile_auth::wait_microsoft(&flow_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn cancel_profile_login(flow_id: String) -> Result<(), String> {
    profile_auth::cancel(&flow_id).map_err(|e| e.to_string())
}

#[tauri::command]
async fn create_authenticated_profile(
    flow_id: String,
    uuid: String,
) -> Result<profile::GameProfile, String> {
    profile_auth::commit(flow_id, uuid)
        .await
        .map_err(|e| e.to_string())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SkinProviderView {
    #[serde(flatten)]
    provider: auth_yggdrasil::Provider,
    in_use: bool,
}

#[tauri::command]
async fn list_skin_providers() -> Result<Vec<SkinProviderView>, String> {
    let used = referenced_skin_providers().map_err(|e| e.to_string())?;
    Ok(auth_yggdrasil::list()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|provider| SkinProviderView {
            in_use: used.contains(&provider.id),
            provider,
        })
        .collect())
}

fn referenced_skin_providers() -> anyhow::Result<std::collections::HashSet<String>> {
    Ok(profile::list()?
        .into_iter()
        .filter_map(|p| p.provider_id)
        .collect())
}

#[tauri::command]
async fn add_skin_provider(
    name: String,
    api_url: String,
    description: Option<String>,
) -> Result<auth_yggdrasil::Provider, String> {
    auth_yggdrasil::add(name, api_url, description)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn probe_skin_providers() -> Result<Vec<auth_yggdrasil::ProviderStatus>, String> {
    auth_yggdrasil::probe().await.map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_skin_providers(ids: Vec<String>) -> Result<(), String> {
    let _guard = profile::lock_writes().map_err(|e| e.to_string())?;
    let used = referenced_skin_providers().map_err(|e| e.to_string())?;
    auth_yggdrasil::remove(ids, &used).map_err(|e| e.to_string())
}

#[tauri::command]
async fn authenticate_skin_provider(
    flow_id: String,
    provider_id: String,
    account: String,
    password: String,
) -> Result<Vec<profile_auth::Player>, String> {
    profile_auth::authenticate_ygg(&flow_id, &provider_id, &account, &password)
        .await
        .map_err(|e| e.to_string())
}

/// 删除游戏档案（若为默认/当前档案则同步清空）
#[tauri::command]
async fn delete_game_profile(id: String) -> Result<(), String> {
    profile::delete(&id).await.map_err(|e| e.to_string())
}

/// 获取当前激活的游戏档案
#[tauri::command]
async fn get_current_profile() -> Result<Option<profile::GameProfile>, String> {
    Ok(profile::get_current().await)
}

/// 获取玩家皮肤的脸部头像（Base64 data URL），查不到皮肤/玩家时返回 null
#[tauri::command]
async fn get_profile_avatar(
    username: String,
    profile_id: Option<String>,
) -> Result<Option<String>, String> {
    if let Some(profile_id) = profile_id {
        let profile = profile::get(&profile_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "游戏档案不存在".to_owned())?;
        return profile::get_avatar(&profile)
            .await
            .map_err(|e| e.to_string());
    }
    skin::get_profile_avatar(&username)
        .await
        .map_err(|e| e.to_string())
}

/// 设置默认游戏档案（并立即切换当前档案）；None/空串表示清除
#[tauri::command]
async fn set_default_profile(profile_id: Option<String>) -> Result<(), String> {
    let id = profile_id
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    let current = match &id {
        Some(id) => Some(
            profile::get(id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "游戏档案不存在".to_string())?,
        ),
        None => None,
    };
    MainConfig::update(|config| {
        config.default_profile_id = id;
    })
    .await
    .map_err(|e| e.to_string())?;
    profile::set_current(current).await;
    Ok(())
}

/// 获取最后一次启动的实例记录（可能为 null）
#[tauri::command]
async fn get_last_launched_instance() -> Result<Option<runtime::LastLaunchedInstance>, String> {
    runtime::get_last_launched()
        .await
        .map_err(|e| e.to_string())
}

/// 获取实例自动识别到的图标（data URL），不存在返回 null。
///
/// 图标来源为实例目录下的 `tmml_instance_icon.png`（如安装整合包时写入的项目图标），
/// 前端在实例列表、启动会话与标题栏中直接取用。
#[tauri::command]
async fn get_instance_icon(dir_name: String) -> Result<Option<String>, String> {
    instance::get_instance_icon(&dir_name).map_err(|e| e.to_string())
}

/// 获取当前主配置
#[tauri::command]
async fn get_main_config() -> Result<MainConfig, String> {
    Ok(MainConfig::get().await)
}

#[tauri::command]
async fn get_download_source_capabilities() -> Vec<downloader::sources::SourceCapability> {
    downloader::sources::capabilities().await
}

/// 主配置的局部更新字段
#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct MainConfigUpdate {
    accent_color: Option<u32>,
    download_concurrency: Option<u32>,
    mirror_url: Option<String>,
    download_sources: Option<config::DownloadSources>,
    default_width: Option<u32>,
    default_height: Option<u32>,
    default_jvm_args: Option<Vec<String>>,
    default_game_args: Option<Vec<String>>,
    default_launch_command_prefix: Option<Vec<String>>,
    default_launch_command_suffix: Option<Vec<String>>,
    default_java_path: Option<String>,
    default_profile_id: Option<String>,
    java_compatibility_check: Option<bool>,
    follow_system_accent: Option<bool>,
    appearance_scheme: Option<config::AppearanceScheme>,
    titlebar_image: Option<String>,
    titlebar_follow_body: Option<bool>,
    titlebar_anchor: Option<config::BackgroundAnchor>,
    titlebar_tint: Option<u32>,
    titlebar_blur: Option<u32>,
    body_image: Option<String>,
    body_tint: Option<u32>,
    body_blur: Option<u32>,
}

/// 修改主配置并持久化，仅更新传入的字段
#[tauri::command]
async fn set_main_config(mut update: MainConfigUpdate) -> Result<MainConfig, String> {
    if let Some(sources) = update.download_sources.as_mut() {
        sources.validate().map_err(|e| e.to_string())?;
    }
    if let Some(mirror) = update.mirror_url.as_ref().filter(|s| !s.trim().is_empty()) {
        config::normalize_source_url(mirror).map_err(|e| e.to_string())?;
    }
    MainConfig::update(|config| {
        if let Some(sources) = update.download_sources {
            config.download_sources = sources;
        }
        if let Some(color) = update.accent_color {
            config.accent_color = color;
        }
        if let Some(concurrency) = update.download_concurrency {
            config.download_concurrency = concurrency.max(1);
        }
        if let Some(mirror) = update.mirror_url {
            config.mirror_url = if mirror.trim().is_empty() {
                None
            } else {
                Some(mirror.trim().to_string())
            };
        }
        if let Some(width) = update.default_width {
            config.default_width = width.max(1);
        }
        if let Some(height) = update.default_height {
            config.default_height = height.max(1);
        }
        if let Some(args) = update.default_jvm_args {
            config.default_jvm_args = args;
        }
        if let Some(args) = update.default_game_args {
            config.default_game_args = args;
        }
        if let Some(args) = update.default_launch_command_prefix {
            config.default_launch_command_prefix = args;
        }
        if let Some(args) = update.default_launch_command_suffix {
            config.default_launch_command_suffix = args;
        }
        if let Some(java) = update.default_java_path {
            config.default_java_path = if java.trim().is_empty() {
                None
            } else {
                Some(java.trim().to_string())
            };
        }
        if let Some(profile) = update.default_profile_id {
            config.default_profile_id = if profile.trim().is_empty() {
                None
            } else {
                Some(profile.trim().to_string())
            };
        }
        if let Some(enabled) = update.java_compatibility_check {
            config.java_compatibility_check = enabled;
        }
        if let Some(enabled) = update.follow_system_accent {
            config.follow_system_accent = enabled;
        }
        if let Some(scheme) = update.appearance_scheme {
            config.appearance_scheme = scheme;
        }
        if let Some(name) = update.titlebar_image {
            config.titlebar_image = normalize_background_name(&name);
        }
        if let Some(enabled) = update.titlebar_follow_body {
            config.titlebar_follow_body = enabled;
        }
        if let Some(anchor) = update.titlebar_anchor {
            config.titlebar_anchor = anchor;
        }
        if let Some(tint) = update.titlebar_tint {
            config.titlebar_tint = tint.min(100);
        }
        if let Some(blur) = update.titlebar_blur {
            config.titlebar_blur = blur.min(MAX_BACKGROUND_BLUR);
        }
        if let Some(name) = update.body_image {
            config.body_image = normalize_background_name(&name);
        }
        if let Some(tint) = update.body_tint {
            config.body_tint = tint.min(100);
        }
        if let Some(blur) = update.body_blur {
            config.body_blur = blur.min(MAX_BACKGROUND_BLUR);
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// 扫描本机已安装的 Java 运行时（只读，不修改系统内容）
#[tauri::command]
async fn list_local_javas() -> Vec<java::JavaInstallation> {
    java::list_local_javas().await
}

/// 下载并安装指定供应商 / 主版本的 JDK 到启动器目录。
///
/// `id` 由前端生成，用于把进度事件与取消请求关联到同一次下载；返回安装后的可执行文件路径。
#[tauri::command]
async fn download_jdk(
    app: tauri::AppHandle,
    vendor: jdk::JdkVendor,
    feature_version: u32,
    id: String,
) -> Result<String, String> {
    jdk::download_and_install(app, id, vendor, feature_version)
        .await
        .map_err(|e| e.to_string())
}

/// 取消进行中的 JDK 下载（清理临时分片）
#[tauri::command]
async fn cancel_jdk_download(id: String) {
    jdk::cancel_download(&id).await;
}

/// 删除启动器自建目录中的 Java 运行时（系统安装的 Java 会被拒绝）
#[tauri::command]
async fn delete_managed_jdk(java_path: String) -> Result<(), String> {
    jdk::delete_managed_jdk(&java_path)
        .await
        .map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    log::init_logger();
    tauri::Builder::default()
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(
            tauri_plugin_tracing::Builder::new()
                .with_max_level(LevelFilter::DEBUG)
                .build(),
        )
        .setup(|app| {
            // 启动时从本地缓存填充版本清单，避免离线时无法获取；并确保生成默认 config.json、切换默认游戏档案
            tauri::async_runtime::spawn(async {
                crate::downloader::provider::load_local_manifest().await;
                let _ = MainConfig::get().await;
                if let Err(e) = profile::init_current().await {
                    tracing::warn!("初始化当前游戏档案失败: {}", e);
                }
            });
            tauri::async_runtime::spawn(async {
                // Populate the cache opportunistically without delaying startup or listing providers.
                if let Err(error) = auth_yggdrasil::refresh_icons(false).await {
                    tracing::debug!(%error, "更新皮肤站图标缓存失败");
                }
            });
            // 配置文件双向同步：外部修改 → 重载并广播；系统强调色变化 → 跟随写入并广播
            config::spawn_watcher(app.handle().clone());
            theme::spawn_system_accent_watcher(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_system_color,
            get_system_stats,
            refresh_minecraft_versions,
            get_minecraft_version,
            get_version,
            download_minecraft_version,
            cancel_minecraft_download,
            list_loader_versions,
            list_instances,
            list_instances_detailed,
            get_instance,
            update_instance,
            delete_instance,
            search_content,
            list_content_versions,
            get_content_version,
            get_modpack_metadata,
            resolve_content_dependencies,
            install_content,
            list_game_profiles,
            create_offline_profile,
            preview_offline_skin,
            preview_authenticated_skin,
            begin_microsoft_login,
            wait_microsoft_login,
            cancel_profile_login,
            create_authenticated_profile,
            list_skin_providers,
            add_skin_provider,
            probe_skin_providers,
            delete_skin_providers,
            authenticate_skin_provider,
            delete_game_profile,
            get_current_profile,
            set_default_profile,
            get_profile_avatar,
            get_last_launched_instance,
            get_instance_icon,
            instance_browser::list_instance_installed,
            instance_browser::read_instance_screenshot,
            instance_browser::open_instance_content_directory,
            instance_browser::open_minecraft_directory,
            instance_browser::get_instance_content_context,
            content::match_instance::match_instance_resource,
            instance_browser::delete_instance_resource,
            instance_browser::open_instance_screenshot,
            launcher::launch_minecraft,
            launcher::stop_minecraft_session,
            performance::get_game_performance,
            performance::get_device_summary,
            maintenance_cache::get_cache_usage,
            maintenance_cache::clear_cache,
            log::get_log_settings,
            log::set_log_settings,
            log::get_log_status,
            log::cleanup_launcher_logs,
            get_main_config,
            get_download_source_capabilities,
            set_main_config,
            list_local_javas,
            download_jdk,
            cancel_jdk_download,
            delete_managed_jdk,
            appearance::import_background_image,
            appearance::read_background_image,
            appearance::delete_background_image,
            appearance::apply_window_appearance
        ])
        .build(tauri::generate_context!())
        .expect("初始化 Tauri 框架时遇到错误")
        .run(|_app, event| {
            if matches!(
                event,
                tauri::RunEvent::Exit | tauri::RunEvent::ExitRequested { .. }
            ) {
                crate::launcher::kill_all_sessions();
            }
        });
}
