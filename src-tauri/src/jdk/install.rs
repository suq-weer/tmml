//! JDK 的下载、解压、落盘与取消。
//!
//! - 落盘位置：`<config_dir>/jdk/<vendor>-<major>/`，临时文件在 `<config_dir>/jdk/.tmp/<id>/`；
//! - 下载为单文件流式写盘，支持断点续传与取消，进度按约 150ms 节流上报；
//! - 解压 Windows 用 `zip`、Linux 用 `flate2 + tar`，两者均拒绝路径穿越；
//! - 解压后必须定位到 `bin/java`（Windows 为 `bin/java.exe`）才算成功。
//!
//! 进度与完成走独立事件（`jdk-download-progress` / `jdk-download-finished`），
//! 不复用与 Minecraft 阶段强耦合的下载事件。

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock,
    },
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{lock::Mutex, StreamExt};
use sha1::{Digest, Sha1};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::{
    appfile::dirs,
    downloader::core::{part_path, HTTP_CLIENT},
};

use super::{
    platform::{current_arch, current_os},
    providers::resolve_package,
    JdkArchiveKind, JdkVendor,
};

pub const JDK_PROGRESS_EVENT: &str = "jdk-download-progress";
pub const JDK_FINISHED_EVENT: &str = "jdk-download-finished";

/// 进度上报节流间隔
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);

// | 事件载荷 |

#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JdkProgressPayload {
    /// 本次下载的唯一标识（由前端生成，用于取消）
    pub id: String,
    pub vendor: String,
    /// download | extract
    pub phase: String,
    pub file_name: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub speed: u64,
    pub finished: bool,
}

#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JdkFinishedPayload {
    pub id: String,
    pub vendor: String,
    pub feature_version: u32,
    pub success: bool,
    pub error: Option<String>,
    /// 安装完成后可执行文件路径
    pub java_path: Option<String>,
}

// | 取消注册表 |

static JDK_CANCELS: LazyLock<Mutex<HashMap<String, Arc<AtomicBool>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 请求取消指定下载（置取消位；正在写盘的临时文件会被清理）
pub async fn cancel_download(id: &str) {
    let registry = JDK_CANCELS.lock().await;
    if let Some(flag) = registry.get(id) {
        flag.store(true, Ordering::Relaxed);
    }
}

// | 事件发送 |

#[allow(clippy::too_many_arguments)]
fn emit_progress(
    app: &AppHandle,
    id: &str,
    vendor: JdkVendor,
    phase: &str,
    file_name: &str,
    bytes_done: u64,
    bytes_total: u64,
    speed: u64,
    finished: bool,
) {
    let payload = JdkProgressPayload {
        id: id.to_string(),
        vendor: vendor.id().to_string(),
        phase: phase.to_string(),
        file_name: file_name.to_string(),
        bytes_done,
        bytes_total,
        speed,
        finished,
    };
    if let Err(e) = app.emit(JDK_PROGRESS_EVENT, &payload) {
        tracing::warn!("发送 JDK 下载进度事件失败: {}", e);
    }
}

fn emit_finished(
    app: &AppHandle,
    id: &str,
    vendor: JdkVendor,
    feature_version: u32,
    success: bool,
    error: Option<String>,
    java_path: Option<String>,
) {
    let payload = JdkFinishedPayload {
        id: id.to_string(),
        vendor: vendor.id().to_string(),
        feature_version,
        success,
        error,
        java_path,
    };
    if let Err(e) = app.emit(JDK_FINISHED_EVENT, &payload) {
        tracing::warn!("发送 JDK 下载完成事件失败: {}", e);
    }
}

// | 下载 |

fn java_bin_name() -> &'static str {
    if cfg!(windows) {
        "java.exe"
    } else {
        "java"
    }
}

async fn hash_existing(path: &Path, hasher: &mut Sha1) -> Result<()> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(())
}

/// 流式下载到 `dest`：支持断点续传（`Range`）、取消、以及可选的 SHA-1 校验。
///
/// 落盘契约与 `downloader::core` 一致：先写 `<dest>.tmml-part`，校验通过后再原子改名。
async fn download_file<F: FnMut(u64, u64, u64)>(
    url: &str,
    dest: &Path,
    expected_sha1: Option<&str>,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<()> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = part_path(dest);
    let existing = tokio::fs::metadata(&tmp).await.map(|m| m.len()).unwrap_or(0);

    let mut request = HTTP_CLIENT.get(url);
    if existing > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={}-", existing));
    }
    let response = request
        .send()
        .await
        .with_context(|| format!("请求失败: {}", url))?;
    let status = response.status();
    let resume = existing > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT;
    if !resume && !status.is_success() {
        bail!("HTTP {} {}", status, url);
    }
    if !resume && existing > 0 {
        // 服务端不支持续传：丢弃旧分片重下
        let _ = tokio::fs::remove_file(&tmp).await;
    }

    let skip = if resume { existing } else { 0 };
    let total = response.content_length().unwrap_or(0) + skip;

    let mut hasher = Sha1::new();
    let mut file = if resume {
        hash_existing(&tmp, &mut hasher).await?;
        tokio::fs::OpenOptions::new().append(true).open(&tmp).await?
    } else {
        tokio::fs::File::create(&tmp).await?
    };

    let mut stream = response.bytes_stream();
    let mut written = skip;
    let mut last_emit = Instant::now();
    let mut bytes_since_emit = 0u64;
    while let Some(chunk) = stream.next().await {
        if cancel.load(Ordering::Relaxed) {
            let _ = tokio::fs::remove_file(&tmp).await;
            bail!("下载已取消");
        }
        let chunk = chunk?;
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        written += chunk.len() as u64;
        bytes_since_emit += chunk.len() as u64;

        if last_emit.elapsed() >= PROGRESS_INTERVAL {
            let speed =
                (bytes_since_emit as f64 / last_emit.elapsed().as_secs_f64()).round() as u64;
            on_progress(written, total, speed);
            last_emit = Instant::now();
            bytes_since_emit = 0;
        }
    }
    file.flush().await?;
    drop(file);

    if let Some(expected) = expected_sha1 {
        let digest = format!("{:x}", hasher.finalize());
        if !digest.eq_ignore_ascii_case(expected) {
            let _ = tokio::fs::remove_file(&tmp).await;
            bail!("SHA-1 校验失败（期望 {}，实际 {}）", expected, digest);
        }
    }

    tokio::fs::rename(&tmp, dest).await?;
    on_progress(written, total.max(written), 0);
    Ok(())
}

// | 解压 |

fn extract_zip(archive: &Path, dest: &Path) -> Result<()> {
    let file =
        std::fs::File::open(archive).with_context(|| format!("打开 {} 失败", archive.display()))?;
    let mut zip = zip::ZipArchive::new(file).context("解析 zip 失败")?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let raw = entry.name().replace('\\', "/");
        if raw.split('/').any(|segment| segment == "..") {
            bail!("归档内文件路径不合法: {}", raw);
        }
        let out_path = dest.join(&raw);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)?;
            continue;
        }
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out_file = std::fs::File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out_file)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Some(mode) = entry.unix_mode() {
                let _ = std::fs::set_permissions(&out_path, std::fs::Permissions::from_mode(mode));
            }
        }
    }
    Ok(())
}

fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<()> {
    let file =
        std::fs::File::open(archive).with_context(|| format!("打开 {} 失败", archive.display()))?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut tar = tar::Archive::new(decoder);
    // tar 的 unpack 会拒绝逃逸出目标目录的条目
    tar.unpack(dest).context("解压 tar.gz 失败")?;
    Ok(())
}

/// 在解压目录中定位运行时根目录（含 `bin/java` 的那一层）
fn locate_java_home(dest: &Path) -> Option<PathBuf> {
    if dest.join("bin").join(java_bin_name()).is_file() {
        return Some(dest.to_path_buf());
    }
    let entries = std::fs::read_dir(dest).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && path.join("bin").join(java_bin_name()).is_file() {
            return Some(path);
        }
    }
    None
}

// | 安装主流程 |

/// 下载并安装指定供应商 / 主版本的 JDK，返回可执行文件绝对路径。
///
/// `id` 由调用方生成，用于把进度/完成事件与取消请求关联到同一次下载。
pub async fn download_and_install(
    app: AppHandle,
    id: String,
    vendor: JdkVendor,
    feature_version: u32,
) -> Result<String> {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut registry = JDK_CANCELS.lock().await;
        registry.insert(id.clone(), cancel.clone());
    }

    let result = run_install(&app, &id, vendor, feature_version, &cancel).await;

    {
        let mut registry = JDK_CANCELS.lock().await;
        registry.remove(&id);
    }

    match &result {
        Ok(java_path) => emit_finished(
            &app,
            &id,
            vendor,
            feature_version,
            true,
            None,
            Some(java_path.clone()),
        ),
        Err(e) => {
            tracing::warn!("JDK 安装失败（{} Java {}）: {}", vendor.id(), feature_version, e);
            emit_finished(
                &app,
                &id,
                vendor,
                feature_version,
                false,
                Some(e.to_string()),
                None,
            );
        }
    }
    result
}

async fn run_install(
    app: &AppHandle,
    id: &str,
    vendor: JdkVendor,
    feature_version: u32,
    cancel: &AtomicBool,
) -> Result<String> {
    let os = current_os()?;
    let arch = current_arch()?;
    let package = resolve_package(vendor, feature_version, os, arch).await?;
    tracing::info!(
        "开始安装 {} Java {}（{}，{}）: {}",
        vendor.label(),
        feature_version,
        os.token(),
        arch.token(),
        package.url
    );

    let root = dirs::jdk_root()?;
    let tmp_root = root.join(".tmp").join(id);
    let _ = tokio::fs::remove_dir_all(&tmp_root).await;
    tokio::fs::create_dir_all(&tmp_root).await?;

    let archive_path = tmp_root.join(&package.file_name);
    download_file(
        &package.url,
        &archive_path,
        package.sha1.as_deref(),
        cancel,
        |done, total, speed| {
            emit_progress(
                app,
                id,
                vendor,
                "download",
                &package.file_name,
                done,
                total,
                speed,
                false,
            );
        },
    )
    .await?;

    emit_progress(
        app,
        id,
        vendor,
        "extract",
        &package.file_name,
        0,
        0,
        0,
        false,
    );
    let extract_dir = tmp_root.join("extract");
    tokio::fs::create_dir_all(&extract_dir).await?;
    let archive_for_task = archive_path.clone();
    let dest_for_task = extract_dir.clone();
    let kind = package.archive;
    tokio::task::spawn_blocking(move || match kind {
        JdkArchiveKind::Zip => extract_zip(&archive_for_task, &dest_for_task),
        JdkArchiveKind::TarGz => extract_tar_gz(&archive_for_task, &dest_for_task),
    })
    .await
    .context("解压任务异常终止")??;

    let home = locate_java_home(&extract_dir).ok_or_else(|| {
        anyhow!(
            "解压后未找到 bin/{}，归档结构可能已变化",
            java_bin_name()
        )
    })?;

    let target = root.join(format!("{}-{}", vendor.id(), feature_version));
    if tokio::fs::try_exists(&target).await.unwrap_or(false) {
        tokio::fs::remove_dir_all(&target)
            .await
            .with_context(|| {
                format!(
                    "清理既有目录 {} 失败（请先关闭正在使用该 Java 的实例）",
                    target.display()
                )
            })?;
    }
    tokio::fs::rename(&home, &target)
        .await
        .with_context(|| format!("移动解压结果到 {} 失败", target.display()))?;

    let java_bin = target.join("bin").join(java_bin_name());
    if !java_bin.is_file() {
        bail!("安装后未找到可执行文件 {}", java_bin.display());
    }

    let _ = tokio::fs::remove_dir_all(&tmp_root).await;
    tracing::info!("JDK 安装完成: {}", java_bin.display());
    Ok(java_bin.display().to_string())
}

// | 删除 |

/// 删除启动器自建目录下的某个运行时（按可执行文件路径定位其顶层目录）。
///
/// 仅允许删除 `dirs::jdk_root()` 之下的内容，系统安装的 Java 一律拒绝。
pub async fn delete_managed_jdk(java_path: &str) -> Result<()> {
    let root = dirs::jdk_root()?;
    let root_canonical = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let target = std::fs::canonicalize(java_path).unwrap_or_else(|_| PathBuf::from(java_path));

    let relative = target
        .strip_prefix(&root_canonical)
        .map_err(|_| anyhow!("仅允许删除启动器自建目录中的运行时，系统安装的 Java 不会被修改"))?;
    let first = relative
        .components()
        .next()
        .ok_or_else(|| anyhow!("无效的运行时路径"))?;
    if first.as_os_str() == ".tmp" {
        bail!("该目录由启动器内部管理，不可删除");
    }

    let dir = root_canonical.join(first.as_os_str());
    if dir == root_canonical {
        bail!("无效的运行时路径");
    }

    tokio::fs::remove_dir_all(&dir)
        .await
        .with_context(|| format!("删除 {} 失败（可能正被其他实例占用）", dir.display()))?;
    tracing::info!("已删除启动器自建运行时: {}", dir.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tmml-jdk-test-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn locates_nested_runtime_home() {
        let dir = temp_dir("nested");
        let home = dir.join("jdk-21.0.2");
        std::fs::create_dir_all(home.join("bin")).unwrap();
        std::fs::write(home.join("bin").join(java_bin_name()), b"x").unwrap();
        assert_eq!(locate_java_home(&dir), Some(home));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn locates_flat_runtime_home() {
        let dir = temp_dir("flat");
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin").join(java_bin_name()), b"x").unwrap();
        assert_eq!(locate_java_home(&dir), Some(dir.clone()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_java_binary_is_not_a_home() {
        let dir = temp_dir("missing");
        std::fs::create_dir_all(dir.join("jdk/bin")).unwrap();
        assert_eq!(locate_java_home(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
