//! 内容文件落盘安装：把依赖解析产出的 [`InstallFile`] 清单写入目标实例目录。
//!
//! 复用 [`crate::downloader::core`] 的下载原语（临时分片 + SHA-1 校验 + 原子改名 +
//! 断点续传），并提供与「原版下载」一致的进度事件与取消语义。

use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use tauri::Emitter;

use super::{ContentKind, InstallFile};
use crate::config::MainConfig;
use crate::downloader::core::{
    self, DownloadFinished, DownloadPhase, PhaseProgress, DOWNLOAD_FINISHED_EVENT,
};
use crate::downloader::sources;
use crate::instance;
use crate::{ToastPayload, DOWNLOAD_CANCELS, TOAST_EVENT};

/// 清洗远端文件名：只接受纯文件名，拒绝路径分隔符、`..` 与绝对路径。
pub fn sanitize_file_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        bail!("文件名为空，已跳过");
    }
    if name.contains('/') || name.contains('\\') {
        bail!("文件名包含路径分隔符，已拒绝: {raw}");
    }
    if name == "." || name == ".." || name.contains('\0') {
        bail!("非法文件名: {raw}");
    }
    Ok(name.to_string())
}

fn toast(
    level: &str,
    title: String,
    message: Option<String>,
    version_id: &str,
    install_id: &str,
    content_kind: &str,
) -> ToastPayload {
    ToastPayload {
        level: level.to_string(),
        title,
        message,
        kind: Some("download".into()),
        version_id: Some(version_id.to_string()),
        install_id: Some(install_id.to_string()),
        loader_kind: None,
        with_fabric_api: None,
        content_kind: Some(content_kind.to_string()),
        is_modpack: None,
    }
}

/// 安装一批内容文件到实例目录；返回实际写入/复用的文件数。
pub async fn install_files(
    app: &tauri::AppHandle,
    instance_id: &str,
    kind: ContentKind,
    files: &[InstallFile],
    install_id: &str,
    cancel: Arc<AtomicBool>,
) -> Result<()> {
    if files.is_empty() {
        bail!("没有需要安装的文件");
    }
    let sub_dir = kind
        .install_dir()
        .ok_or_else(|| anyhow!("{} 不支持按文件安装", kind.label()))?;
    let info = instance::get(instance_id)?.ok_or_else(|| anyhow!("实例 {} 不存在", instance_id))?;
    let dir = instance::game_dir(instance_id)?.join(sub_dir);
    tokio::fs::create_dir_all(&dir)
        .await
        .with_context(|| format!("创建 {} 目录失败", dir.display()))?;

    let total_bytes: u64 = files.iter().map(|f| f.size).sum();
    let progress = PhaseProgress::new(
        app.clone(),
        info.version_id.clone(),
        install_id.to_string(),
        DownloadPhase::ContentFiles,
        files.len() as u64,
        total_bytes,
    );

    let concurrency = MainConfig::get().await.download_concurrency.max(1) as usize;
    let mut stream = futures_util::stream::iter(files.iter().cloned())
        .map(|file| {
            let dir = dir.clone();
            let progress = progress.clone();
            let cancel = cancel.clone();
            async move { install_one(&dir, &file, &progress, &cancel).await }
        })
        .buffer_unordered(concurrency);

    while let Some(result) = stream.next().await {
        result?;
    }

    progress.emit(String::new(), 0, 0, 0, true, false);
    tracing::info!(
        instance = instance_id,
        kind = kind.as_str(),
        count = files.len(),
        "内容文件安装完成"
    );
    Ok(())
}

/// 安装单个文件：命中复用判定则跳过，否则下载（含 SHA-1 校验与原子改名）。
async fn install_one(
    dir: &Path,
    file: &InstallFile,
    progress: &PhaseProgress,
    cancel: &AtomicBool,
) -> Result<()> {
    let name = sanitize_file_name(&file.filename)?;
    let dest = dir.join(&name);
    let expected_size = if file.size > 0 { Some(file.size) } else { None };

    if core::file_matches(&dest, expected_size, file.sha1.as_deref(), false).await {
        let size = tokio::fs::metadata(&dest)
            .await
            .map(|m| m.len())
            .unwrap_or(file.size);
        progress.add_reused(size);
        // 复用不产生字节事件，直接推进一次计数型进度
        progress.emit_throttled(dest.display().to_string(), size, size, 0, false, true);
        return Ok(());
    }

    sources::download_to_file(
        &file.url,
        &dest,
        file.sha1.as_deref(),
        Some(progress),
        Some(cancel),
    )
    .await
    .with_context(|| format!("下载 {} 失败", file.filename))
}

/// 附加项安装完整链路：发送开始/结束提示、注册取消标志、执行落盘。
///
/// `install_id` 由前端生成并作为本次安装的唯一标识，与原版下载共用同一套
/// 进度事件与取消机制（`cancel_minecraft_download`）。
pub async fn install_content(
    app: tauri::AppHandle,
    instance_id: String,
    kind: ContentKind,
    files: Vec<InstallFile>,
    install_id: String,
) -> Result<()> {
    let info =
        instance::get(&instance_id)?.ok_or_else(|| anyhow!("实例 {} 不存在", instance_id))?;
    let version_id = info.version_id.clone();
    let count = files.len();

    let _ = app.emit(
        TOAST_EVENT,
        &toast(
            "info",
            format!(
                "开始安装 {} 到实例「{}」（共 {} 个文件）",
                kind.label(),
                info.name,
                count
            ),
            None,
            &version_id,
            &install_id,
            kind.as_str(),
        ),
    );

    let cancel = Arc::new(AtomicBool::new(false));
    DOWNLOAD_CANCELS
        .lock()
        .await
        .insert(install_id.clone(), cancel.clone());

    let result = install_files(
        &app,
        &instance_id,
        kind,
        &files,
        &install_id,
        cancel.clone(),
    )
    .await;
    let cancelled = cancel.load(Ordering::Relaxed);

    // 仅当表中仍挂着本次的取消标志时才移除，避免并发安装误删他人的标志
    {
        let mut map = DOWNLOAD_CANCELS.lock().await;
        if map
            .get(&install_id)
            .is_some_and(|flag| Arc::ptr_eq(flag, &cancel))
        {
            map.remove(&install_id);
        }
    }

    let (success, error, payload) = if cancelled {
        (
            false,
            Some("安装已取消".to_string()),
            toast(
                "warning",
                format!("已取消安装 {} 到实例「{}」", kind.label(), info.name),
                Some("安装已取消".into()),
                &version_id,
                &install_id,
                kind.as_str(),
            ),
        )
    } else {
        match &result {
            Ok(()) => (
                true,
                None,
                toast(
                    "success",
                    format!("{} 安装完成（实例「{}」）", kind.label(), info.name),
                    Some(format!("共 {} 个文件已就绪", count)),
                    &version_id,
                    &install_id,
                    kind.as_str(),
                ),
            ),
            Err(e) => {
                // `{:#}` 打印 anyhow 的完整因果链，避免只看到最外层 context
                tracing::error!("安装内容到实例 {} 失败: {:#}", instance_id, e);
                (
                    false,
                    Some(format!("{:#}", e)),
                    toast(
                        "error",
                        format!("{} 安装失败（实例「{}」）", kind.label(), info.name),
                        Some(format!("{:#}", e)),
                        &version_id,
                        &install_id,
                        kind.as_str(),
                    ),
                )
            }
        }
    };

    let _ = app.emit(TOAST_EVENT, &payload);
    let _ = app.emit(
        DOWNLOAD_FINISHED_EVENT,
        &DownloadFinished {
            version_id: version_id.clone(),
            install_id: install_id.clone(),
            success,
            error: error.clone(),
        },
    );

    match error {
        Some(e) => Err(anyhow!(e)),
        None => Ok(()),
    }
}
