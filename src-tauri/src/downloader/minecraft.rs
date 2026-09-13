use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{stream, StreamExt};
use tauri::AppHandle;
use tokio::fs;

use crate::{
    appfile::dirs,
    config::MainConfig,
    downloader::{
        core,
        deserializer::{AssetsIndexContent, VersionContent},
        provider::{ensure_manifest_loaded, VER_ALL},
        urls::RESOURCES_API,
    },
    platform::{features_default, native_classifier_candidates, rules_allow},
};

pub use crate::downloader::core::{
    DownloadFinished, DownloadPhase, DownloadProgress, PhaseProgress, DOWNLOAD_FINISHED_EVENT,
    DOWNLOAD_PROGRESS_EVENT,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum TaskKind {
    VersionJson,
    ClientJar,
    Library,
    Native,
    AssetsIndex,
    Logging,
    Asset,
}

struct DownloadTask {
    kind: TaskKind,
    url: String,
    dest: PathBuf,
    sha1: Option<String>,
    size: u64,
    legacy: Option<PathBuf>,
}

// | 镜像 URL 重写 |

/// 去掉 URL 的 scheme 与主机名，改用镜像前缀重写路径
fn rewrite_path(official: &str, prefix: &str) -> String {
    match official.split_once("://") {
        Some((_, rest)) => match rest.split_once('/') {
            Some((_, path)) => format!("{}/{}", prefix.trim_end_matches('/'), path),
            None => prefix.trim_end_matches('/').to_string(),
        },
        None => official.to_string(),
    }
}

/// 根据镜像配置将官方 URL 重写为镜像 URL；未配置镜像时原样返回
fn resolve_url(mirror: Option<&str>, kind: TaskKind, official: &str, version_id: &str) -> String {
    let Some(mirror) = mirror.filter(|m| !m.is_empty()) else {
        return official.to_string();
    };
    let mirror = mirror.trim_end_matches('/');
    match kind {
        TaskKind::VersionJson => format!("{}/version/{}/json", mirror, version_id),
        TaskKind::ClientJar => format!("{}/version/{}/client", mirror, version_id),
        TaskKind::Library | TaskKind::Native => {
            rewrite_path(official, &format!("{}/maven", mirror))
        }
        TaskKind::AssetsIndex => rewrite_path(official, mirror),
        TaskKind::Logging => official.to_string(),
        TaskKind::Asset => rewrite_path(official, &format!("{}/assets", mirror)),
    }
}

// | 路径工具 |

async fn versions_dir(dir_name: &str) -> Result<PathBuf> {
    let dir = dirs::dot_minecraft()?.join("versions").join(dir_name);
    fs::create_dir_all(&dir).await?;
    Ok(dir)
}

fn libraries_dir() -> Result<PathBuf> {
    Ok(dirs::dot_minecraft()?.join("libraries"))
}

fn assets_dir() -> Result<PathBuf> {
    Ok(dirs::dot_minecraft()?.join("assets"))
}

// | 主下载器 |

pub struct MinecraftDownloader {
    app: AppHandle,
    config: MainConfig,
    cancel: Arc<AtomicBool>,
    /// 实例文件存放目录名（通常为实例名或版本号），同时作为本次安装的 install_id
    dir_name: String,
}

impl MinecraftDownloader {
    pub fn new(
        app: AppHandle,
        config: MainConfig,
        cancel: Arc<AtomicBool>,
        dir_name: String,
    ) -> Self {
        Self {
            app,
            config,
            cancel,
            dir_name,
        }
    }

    fn mirror(&self) -> Option<&str> {
        self.config.mirror_url.as_deref()
    }

    fn concurrency(&self) -> usize {
        self.config.download_concurrency.max(1) as usize
    }

    fn check_cancel(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            bail!("下载已取消");
        }
        Ok(())
    }

    /// 完整流程：查找版本 json -> 下载 version.json -> 下载客户端/依赖库/资源等
    pub async fn download_version(&self, version_id: &str) -> Result<VersionContent> {
        let official_url: String = self.find_version_url(version_id).await?;
        let content: VersionContent = self
            .download_version_json(version_id, &official_url)
            .await?;
        let tasks: Vec<DownloadTask> = self.build_tasks(&content).await?;
        self.run_tasks(version_id, tasks).await?;
        self.download_assets(version_id, &content).await?;
        Ok(content)
    }

    /// 从 version_manifest.json 中查找指定版本的 <version>.json 官方 URL。
    /// 先确保清单已就绪（可能联网刷新，但不会持锁跨 await），再短暂上锁查找。
    async fn find_version_url(&self, version_id: &str) -> Result<String> {
        ensure_manifest_loaded()
            .await
            .context("拉取 version_manifest 失败")?;
        let url = {
            let provider = VER_ALL.lock().await;
            let manifest = provider
                .ver
                .as_ref()
                .expect("ensure_manifest_loaded 已确保清单就绪");
            manifest
                .versions
                .iter()
                .find(|v| v.id == version_id)
                .map(|v| v.url.clone())
        };
        url.ok_or_else(|| anyhow!("版本列表中未找到 {}", version_id))
    }

    /// 下载 <version>.json 到 .minecraft/versions/<dir>/<id>.json。
    ///
    /// 该文件是加载器合并的基底，**总是强制重新下载**（不走复用判定），
    /// 不再依赖 `size=0` 之类的隐式副作用，因此也不会复用中断残留的 0 字节文件。
    async fn download_version_json(
        &self,
        version_id: &str,
        official_url: &str,
    ) -> Result<VersionContent> {
        let url = resolve_url(
            self.mirror(),
            TaskKind::VersionJson,
            official_url,
            version_id,
        );
        let dest = versions_dir(&self.dir_name)
            .await?
            .join(format!("{}.json", version_id));
        let progress = PhaseProgress::new(
            self.app.clone(),
            version_id.to_string(),
            self.dir_name.clone(),
            DownloadPhase::VersionJson,
            1,
            0,
        );
        core::download_to_file(&url, &dest, None, Some(&progress), Some(&self.cancel)).await?;
        let bytes: Vec<u8> = fs::read(&dest).await?;
        let content: VersionContent =
            serde_json::from_slice(&bytes).context("解析 <version>.json 失败")?;
        Ok(content)
    }

    /// 依据 <version>.json 构建下载任务（客户端、依赖库、natives、资源索引、日志配置）
    async fn build_tasks(&self, content: &VersionContent) -> Result<Vec<DownloadTask>> {
        let version_id = &content.id;
        let mut tasks = Vec::new();

        let Some(client) = &content.downloads.client else {
            bail!("该版本缺少 downloads.client，无法下载客户端");
        };
        let jar_dest = versions_dir(&self.dir_name)
            .await?
            .join(format!("{}.jar", version_id));
        tasks.push(DownloadTask {
            kind: TaskKind::ClientJar,
            url: resolve_url(self.mirror(), TaskKind::ClientJar, &client.url, version_id),
            dest: jar_dest,
            sha1: Some(client.sha1.clone()),
            size: client.size,
            legacy: None,
        });

        for library in &content.libraries {
            if !rules_allow(library.rules.as_deref(), &features_default(), true) {
                continue;
            }
            let artifact = &library.downloads.artifact;
            tasks.push(DownloadTask {
                kind: TaskKind::Library,
                url: resolve_url(self.mirror(), TaskKind::Library, &artifact.url, version_id),
                dest: libraries_dir()?.join(&artifact.path),
                sha1: Some(artifact.sha1.clone()),
                size: artifact.size,
                legacy: None,
            });
            if let Some(classifiers) = &library.classifiers {
                for key in native_classifier_candidates() {
                    if let Some(native) = classifiers.get(&key) {
                        tasks.push(DownloadTask {
                            kind: TaskKind::Native,
                            url: resolve_url(
                                self.mirror(),
                                TaskKind::Native,
                                &native.url,
                                version_id,
                            ),
                            dest: libraries_dir()?.join(&native.path),
                            sha1: Some(native.sha1.clone()),
                            size: native.size,
                            legacy: None,
                        });
                        break;
                    }
                }
            }
        }

        let index = &content.assets_index;
        let index_dest = assets_dir()?
            .join("indexes")
            .join(format!("{}.json", index.id));
        tasks.push(DownloadTask {
            kind: TaskKind::AssetsIndex,
            url: resolve_url(self.mirror(), TaskKind::AssetsIndex, &index.url, version_id),
            dest: index_dest,
            sha1: Some(index.sha1.clone()),
            size: index.size,
            legacy: None,
        });

        let logging = &content.logging.client;
        let logging_dest = assets_dir()?.join("log_configs").join(&logging.file.id);
        tasks.push(DownloadTask {
            kind: TaskKind::Logging,
            url: resolve_url(
                self.mirror(),
                TaskKind::Logging,
                &logging.file.url,
                version_id,
            ),
            dest: logging_dest,
            sha1: Some(logging.file.sha1.clone()),
            size: logging.file.size,
            legacy: None,
        });

        Ok(tasks)
    }

    /// 分阶段执行客户端、依赖库、资源索引与日志配置的下载
    async fn run_tasks(&self, version_id: &str, tasks: Vec<DownloadTask>) -> Result<()> {
        let mut clients = Vec::new();
        let mut libraries = Vec::new();
        let mut indexes = Vec::new();
        let mut loggings = Vec::new();
        for task in tasks {
            match task.kind {
                TaskKind::ClientJar => clients.push(task),
                TaskKind::Library | TaskKind::Native => libraries.push(task),
                TaskKind::AssetsIndex => indexes.push(task),
                TaskKind::Logging => loggings.push(task),
                _ => {}
            }
        }
        self.run_phase(version_id, DownloadPhase::ClientJar, clients)
            .await?;
        self.run_phase(version_id, DownloadPhase::Libraries, libraries)
            .await?;
        self.run_phase(version_id, DownloadPhase::AssetsIndex, indexes)
            .await?;
        self.run_phase(version_id, DownloadPhase::Logging, loggings)
            .await?;
        Ok(())
    }

    /// 有界并行的阶段下载
    async fn run_phase(
        &self,
        version_id: &str,
        phase: DownloadPhase,
        tasks: Vec<DownloadTask>,
    ) -> Result<()> {
        if tasks.is_empty() {
            return Ok(());
        }
        let bytes_total: u64 = tasks.iter().map(|t| t.size).sum();
        let progress = PhaseProgress::new(
            self.app.clone(),
            version_id.to_string(),
            self.dir_name.clone(),
            phase,
            tasks.len() as u64,
            bytes_total,
        );
        let results: Vec<Result<()>> = stream::iter(tasks)
            .map(|task| {
                let progress = progress.clone();
                let name = task.dest.display().to_string();
                async move { self.download_one(&task, &progress, name).await }
            })
            .buffer_unordered(self.concurrency())
            .collect()
            .await;
        for result in results {
            result?;
        }
        // 阶段结束：无条件 emit 一次 finished=true，携带累计复用数，保证前端最终状态一致
        progress.emit(String::new(), 0, 0, 0, true, false);
        Ok(())
    }

    /// 下载资源索引后，解析并下载所有资源文件（含 virtual/legacy 副本）
    async fn download_assets(&self, version_id: &str, content: &VersionContent) -> Result<()> {
        let index = &content.assets_index;
        let index_path = assets_dir()?
            .join("indexes")
            .join(format!("{}.json", index.id));
        let data = fs::read(&index_path).await.context("读取资源索引失败")?;
        let assets_index: AssetsIndexContent =
            serde_json::from_slice(&data).context("解析资源索引失败")?;

        let mut tasks = Vec::new();
        let legacy_root = if assets_index.virtual_ {
            Some(assets_dir()?.join("virtual").join("legacy"))
        } else {
            None
        };
        for (legacy_path, object) in assets_index.objects {
            let hash = object.hash;
            let url = format!("{}{}/{}", RESOURCES_API, &hash[..2], hash);
            tasks.push(DownloadTask {
                kind: TaskKind::Asset,
                url,
                dest: assets_dir()?.join("objects").join(&hash[..2]).join(&hash),
                sha1: Some(hash),
                size: object.size,
                legacy: legacy_root.clone().map(|root| root.join(&legacy_path)),
            });
        }
        self.run_phase(version_id, DownloadPhase::Assets, tasks)
            .await?;
        Ok(())
    }

    /// 单个文件下载：命中复用则跳过，否则交给共享下载原语（退避 + 续传 + 校验 + 原子改名）
    async fn download_one(
        &self,
        task: &DownloadTask,
        progress: &PhaseProgress,
        name: String,
    ) -> Result<()> {
        self.check_cancel()?;
        let skip_sha1 = task.kind == TaskKind::Asset;
        if core::file_matches(&task.dest, Some(task.size), task.sha1.as_deref(), skip_sha1).await {
            if let Some(legacy) = &task.legacy {
                copy_legacy(&task.dest, legacy).await;
            }
            progress.add_reused(task.size);
            progress.emit(name, task.size, task.size, 0, true, true);
            return Ok(());
        }

        core::download_to_file(
            &task.url,
            &task.dest,
            task.sha1.as_deref(),
            Some(progress),
            Some(&self.cancel),
        )
        .await?;

        if let Some(legacy) = &task.legacy {
            copy_legacy(&task.dest, legacy).await;
        }
        Ok(())
    }
}

/// 把资源文件复制到 legacy/virtual 目录（已存在则跳过）
async fn copy_legacy(src: &Path, legacy: &Path) {
    if legacy.exists() {
        return;
    }
    if let Some(parent) = legacy.parent() {
        let _ = fs::create_dir_all(parent).await;
    }
    if let Err(e) = fs::copy(src, legacy).await {
        tracing::warn!(
            "复制资源副本失败 {} -> {}: {}",
            src.display(),
            legacy.display(),
            e
        );
    }
}
