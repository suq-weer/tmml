//! 加载器安装通用下载原语。
//!
//! 具体落盘（临时文件 -> SHA-1 -> 原子改名、退避重试、断点续传）统一由
//! [`crate::downloader::core`] 提供，本模块只负责「Maven 制品定位与复用判定」。

use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use anyhow::{anyhow, Result};

use crate::downloader::core::{self, PhaseProgress};

pub use crate::downloader::core::{sha1_hex, sha1_hex_file};
pub use crate::downloader::sources::download_to_file;

/// 保留加载器侧的无请求头接口，统一交给下载源路由与回退。
pub async fn fetch_bytes(url: &str) -> Result<Vec<u8>> {
    crate::downloader::sources::fetch_bytes(url, &[]).await
}

/// 准备下载一个 Maven 制品到库目录；文件已就绪则直接返回。
///
/// `exact_url` 优先；否则按 `bases` 依序尝试「base + 相对路径」。
pub struct RepoArtifact {
    pub rel_path: PathBuf,
    pub bases: Vec<String>,
    pub exact_url: Option<String>,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

pub(crate) async fn ensure_artifact(
    a: &RepoArtifact,
    libs_dir: &Path,
    progress: Option<&PhaseProgress>,
    cancel: Option<&AtomicBool>,
) -> Result<PathBuf> {
    let dest = libs_dir.join(&a.rel_path);

    // 复用：大小 + SHA-1 双重校验（此前只比大小，损坏文件会被静默复用）
    if core::file_matches(&dest, a.size, a.sha1.as_deref(), false).await {
        let size = tokio::fs::metadata(&dest)
            .await
            .map(|m| m.len())
            .unwrap_or(0);
        if let Some(p) = progress {
            p.add_reused(size);
            p.emit(dest.display().to_string(), size, size, 0, true, true);
        }
        return Ok(dest);
    }

    let urls: Vec<String> = match &a.exact_url {
        Some(url) => vec![url.clone()],
        None => a
            .bases
            .iter()
            .map(|base| {
                format!(
                    "{}/{}",
                    base.trim_end_matches('/'),
                    a.rel_path.to_string_lossy().replace('\\', "/")
                )
            })
            .collect(),
    };

    let mut last_error: Option<anyhow::Error> = None;
    for url in &urls {
        match download_to_file(url, &dest, a.sha1.as_deref(), progress, cancel).await {
            Ok(()) => return Ok(dest),
            Err(e) => {
                // 取消时不再尝试后续镜像源
                if core::is_cancelled(cancel) {
                    return Err(e);
                }
                tracing::debug!("下载 {} 失败: {}", url, e);
                last_error = Some(e);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow!("没有可用下载源: {}", dest.display())))
}
