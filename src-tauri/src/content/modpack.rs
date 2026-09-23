//! Modrinth 整合包（`.mrpack`）解析与实例应用。
//!
//! `.mrpack` 是一个 zip：根部的 `modrinth.index.json` 声明需要下载的文件
//! （含路径、哈希、下载地址与客户端/服务端适用性），`overrides/` 与
//! `client-overrides/` 为需要覆盖写入实例目录的资源层。
//!
//! 应用时机：原版 + 加载器安装完成后，把整合包内容铺到同一实例目录。

use std::{
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Arc},
};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use serde::Deserialize;

use super::{modrinth, ContentSource, ContentVersion};
use crate::config::MainConfig;
use crate::downloader::core::{self, DownloadPhase, PhaseProgress};

/// `modrinth.index.json` 中的单个待下载文件
#[derive(Deserialize, Debug, Clone)]
struct ModpackFile {
    /// 相对实例目录的路径（如 `mods/xxx.jar`）
    path: String,
    #[serde(default)]
    hashes: std::collections::HashMap<String, String>,
    #[serde(default)]
    env: ModpackEnv,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default, rename = "fileSize")]
    file_size: u64,
}

/// 客户端 / 服务端适用性（required / optional / unsupported）
#[derive(Deserialize, Debug, Clone, Default)]
struct ModpackEnv {
    #[serde(default)]
    client: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
struct ModpackIndex {
    #[serde(default)]
    name: String,
    #[serde(default)]
    files: Vec<ModpackFile>,
    #[serde(default)]
    dependencies: std::collections::HashMap<String, String>,
}

/// 归一化整合包内的相对路径并拒绝越界（`..`、绝对路径、盘符）
fn sanitize_rel_path(raw: &str) -> Result<PathBuf> {
    let normalized = raw.replace('\\', "/");
    let mut out = PathBuf::new();
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            bail!("整合包路径包含上级引用，已拒绝: {raw}");
        }
        if segment.contains(':') {
            bail!("整合包路径包含盘符/非法字符，已拒绝: {raw}");
        }
        out.push(segment);
    }
    if out.as_os_str().is_empty() {
        bail!("整合包路径为空");
    }
    Ok(out)
}

/// 下载 `.mrpack` 并读取其中声明的文件清单；同时返回版本信息（含所属项目 id）
async fn fetch_index(version_id: &str) -> Result<(ModpackIndex, Vec<u8>, ContentVersion)> {
    let version = modrinth::get_version(version_id).await?;
    let (file_url, file_name) = {
        let file = version
            .primary_file()
            .ok_or_else(|| anyhow!("整合包版本缺少可下载文件"))?;
        (file.url.clone(), file.filename.clone())
    };
    if !file_name.ends_with(".mrpack") {
        bail!("版本 {} 的主文件不是整合包（.mrpack）", version_id);
    }

    let bytes = core::fetch_bytes_with_headers(&file_url, &[])
        .await
        .with_context(|| format!("下载整合包 {} 失败", file_name))?;

    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.clone()))
        .context("整合包不是有效的 zip")?;
    let index = {
        let mut entry = archive
            .by_name("modrinth.index.json")
            .context("整合包缺少 modrinth.index.json")?;
        let mut text = String::new();
        entry
            .read_to_string(&mut text)
            .context("读取 modrinth.index.json 失败")?;
        serde_json::from_str::<ModpackIndex>(&text).context("解析 modrinth.index.json 失败")?
    };

    Ok((index, bytes, version))
}

/// 把整合包所属项目的图标写为实例图标。
///
/// 实例图标由 `instance::get_instance_icon` 自动识别（运行中的灵动岛与标题栏取用），
/// 因此这里只需把图标落到 `versions/<dir>/tmml_instance_icon.png`。
/// 项目未提供图标属正常情况，直接跳过。
async fn install_icon(game_dir: &Path, project_id: &str) -> Result<()> {
    let Some(url) = modrinth::project_icon_url(project_id).await? else {
        tracing::debug!("项目 {} 未提供图标，跳过实例图标写入", project_id);
        return Ok(());
    };
    let bytes = core::fetch_bytes_with_headers(&url, &[])
        .await
        .with_context(|| format!("下载整合包图标失败: {}", url))?;
    crate::instance::write_instance_icon(game_dir, &bytes)
}

/// 把整合包应用到实例目录：先下载 index 声明的文件，再解压 overrides 覆盖层。
pub async fn apply(
    app: &tauri::AppHandle,
    game_dir: &Path,
    source: ContentSource,
    modpack_version_id: &str,
    mc_version: &str,
    install_id: &str,
    cancel: Arc<AtomicBool>,
) -> Result<()> {
    if source != ContentSource::Modrinth {
        bail!("当前仅支持 Modrinth 整合包");
    }
    let (index, bytes, version) = fetch_index(modpack_version_id).await?;
    tracing::info!(
        name = %index.name,
        files = index.files.len(),
        deps = ?index.dependencies,
        "开始应用整合包「{}」到实例 {}",
        version.name,
        install_id
    );
    // index 中的 minecraft 版本是整合包的真实基线；与本实例不一致时给出告警但不阻断
    if let Some(mc) = index.dependencies.get("minecraft") {
        if mc != mc_version {
            tracing::warn!(
                "整合包基线 MC {} 与实例版本 {} 不一致，仍按实例版本安装",
                mc,
                mc_version
            );
        }
    }

    // 顺手把整合包图标写成实例图标：图标缺失 / 格式不支持都不应影响安装本身
    if let Err(e) = install_icon(game_dir, &version.project_id).await {
        tracing::warn!("整合包图标写入失败，已跳过: {:#}", e);
    }

    download_files(app, game_dir, &index, mc_version, install_id, &cancel).await?;
    extract_overrides(app, game_dir, bytes, mc_version, install_id, &cancel)?;

    tracing::info!(install_id, "整合包应用完成");
    Ok(())
}

/// 下载 index 声明的全部文件（跳过服务端专用的文件）
async fn download_files(
    app: &tauri::AppHandle,
    game_dir: &Path,
    index: &ModpackIndex,
    mc_version: &str,
    install_id: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<()> {
    let targets: Vec<&ModpackFile> = index
        .files
        .iter()
        .filter(|f| f.env.client.as_deref() != Some("unsupported"))
        .collect();
    if targets.is_empty() {
        return Ok(());
    }

    let total_bytes: u64 = targets.iter().map(|f| f.file_size).sum();
    let progress = PhaseProgress::new(
        app.clone(),
        mc_version.to_string(),
        install_id.to_string(),
        DownloadPhase::ModpackFiles,
        targets.len() as u64,
        total_bytes,
    );

    let concurrency = MainConfig::get().await.download_concurrency.max(1) as usize;
    let mut stream = futures_util::stream::iter(targets.into_iter().cloned())
        .map(|file| {
            let game_dir = game_dir.to_path_buf();
            let progress = progress.clone();
            let cancel = cancel.clone();
            async move { download_one(&game_dir, &file, &progress, &cancel).await }
        })
        .buffer_unordered(concurrency);

    while let Some(result) = stream.next().await {
        result?;
    }

    progress.emit(String::new(), 0, 0, 0, true, false);
    Ok(())
}

async fn download_one(
    game_dir: &Path,
    file: &ModpackFile,
    progress: &PhaseProgress,
    cancel: &AtomicBool,
) -> Result<()> {
    let rel = sanitize_rel_path(&file.path)?;
    let dest = game_dir.join(&rel);
    let sha1 = file.hashes.get("sha1").map(String::as_str);
    let expected_size = if file.file_size > 0 {
        Some(file.file_size)
    } else {
        None
    };

    if core::file_matches(&dest, expected_size, sha1, false).await {
        let size = tokio::fs::metadata(&dest)
            .await
            .map(|m| m.len())
            .unwrap_or(file.file_size);
        progress.add_reused(size);
        progress.emit_throttled(dest.display().to_string(), size, size, 0, false, true);
        return Ok(());
    }

    let url = file
        .downloads
        .first()
        .ok_or_else(|| anyhow!("整合包文件 {} 没有可用下载地址", file.path))?;

    core::download_to_file(url, &dest, sha1, Some(progress), Some(cancel))
        .await
        .with_context(|| format!("下载整合包文件 {} 失败", file.path))
}

/// 解压 `overrides/` 与 `client-overrides/` 覆盖层到实例目录
fn extract_overrides(
    app: &tauri::AppHandle,
    game_dir: &Path,
    bytes: Vec<u8>,
    mc_version: &str,
    install_id: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).context("整合包不是有效的 zip")?;

    // 先统计需解压的条目数，供进度条使用
    let mut total = 0u64;
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        if !entry.is_dir() && override_rel(entry.name()).is_some() {
            total += 1;
        }
    }
    if total == 0 {
        return Ok(());
    }

    let progress = PhaseProgress::new(
        app.clone(),
        mc_version.to_string(),
        install_id.to_string(),
        DownloadPhase::ModpackOverrides,
        total,
        0,
    );

    for i in 0..archive.len() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("安装已取消");
        }
        let mut entry = archive.by_index(i)?;
        let name = entry.name().to_string();
        let Some(rel) = override_rel(&name) else {
            continue;
        };
        let dest = game_dir.join(sanitize_rel_path(rel)?);

        if entry.is_dir() {
            std::fs::create_dir_all(&dest)
                .with_context(|| format!("创建目录 {} 失败", dest.display()))?;
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("创建目录 {} 失败", parent.display()))?;
        }
        let mut buffer = Vec::new();
        entry
            .read_to_end(&mut buffer)
            .with_context(|| format!("读取整合包条目 {} 失败", name))?;
        std::fs::write(&dest, &buffer)
            .with_context(|| format!("写入覆盖文件 {} 失败", dest.display()))?;
        progress.add_file();
        progress.emit_throttled(dest.display().to_string(), 0, 0, 0, false, false);
    }

    progress.emit(String::new(), 0, 0, 0, true, false);
    Ok(())
}

/// 命中 overrides / client-overrides 前缀则返回其相对路径
fn override_rel(name: &str) -> Option<&str> {
    name.strip_prefix("overrides/")
        .or_else(|| name.strip_prefix("client-overrides/"))
        .filter(|rel| !rel.is_empty())
}
