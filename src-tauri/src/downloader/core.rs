//! 共享下载原语：进度上报、HTTP 客户端、SHA-1 校验与原子写盘。
//!
//! 原版下载（`downloader::minecraft`）与加载器下载（`loader::download`）共用本模块，
//! 避免两份重复实现出现行为漂移。
//!
//! 落盘契约：写入 `<dest>.tmml-part` 临时文件 -> 流式 SHA-1 -> 校验通过后原子 rename；
//! 校验失败或取消时删除临时文件；普通重试期间保留临时文件以支持断点续传。

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, LazyLock,
    },
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use reqwest::Client;
use sha1::{Digest, Sha1};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const DOWNLOAD_PROGRESS_EVENT: &str = "minecraft-download-progress";
pub const DOWNLOAD_FINISHED_EVENT: &str = "minecraft-download-finished";

/// 临时分片后缀。使用「追加」而非 `with_extension`，避免把扩展名替换掉导致
/// `a.jar` 与 `a.dat` 归一化成同一个临时文件而互相覆盖。
const PART_SUFFIX: &str = ".tmml-part";
/// 单文件最大尝试次数
const MAX_ATTEMPTS: u32 = 3;
/// 指数退避基数与上限
const BACKOFF_BASE_MS: u64 = 300;
const BACKOFF_MAX_MS: u64 = 10_000;

/// 全局共享的 HTTP 客户端（统一超时与连接池）
pub static HTTP_CLIENT: LazyLock<Client> = LazyLock::new(|| {
    Client::builder()
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(15))
        .build()
        .expect("构建 HTTP 客户端失败")
});

// | 进度事件数据结构 |

#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub enum DownloadPhase {
    VersionJson,
    ClientJar,
    Libraries,
    AssetsIndex,
    Logging,
    Assets,
    /// 下载加载器安装器 / 拉取加载器元数据
    LoaderInstaller,
    /// 下载加载器所需库文件
    LoaderLibraries,
    /// 执行加载器安装处理器（NeoForge）
    LoaderProcessors,
    /// 安装 Fabric API 模组
    LoaderFabricApi,
}

#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub version_id: String,
    /// 本次安装的唯一标识（＝实例目录名），用于多实例并发时区分进度与取消
    pub install_id: String,
    pub phase: DownloadPhase,
    pub name: String,
    pub index: u64,
    pub count: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub speed: u64,
    pub finished: bool,
    pub file_bytes_done: u64,
    pub file_size: u64,
    pub reused: bool,
    pub reused_count: u64,
}

#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DownloadFinished {
    pub version_id: String,
    pub install_id: String,
    pub success: bool,
    pub error: Option<String>,
}

// | 进度上报 |

#[derive(Clone)]
pub struct PhaseProgress {
    app: AppHandle,
    version_id: String,
    install_id: String,
    phase: DownloadPhase,
    count: u64,
    files_done: Arc<AtomicUsize>,
    bytes_done: Arc<AtomicU64>,
    bytes_total: u64,
    reused: Arc<AtomicUsize>,
    last_emit: Arc<AtomicU64>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl PhaseProgress {
    /// 构造一个阶段进度上报器，供原版下载与加载器安装共用
    pub fn new(
        app: AppHandle,
        version_id: String,
        install_id: String,
        phase: DownloadPhase,
        count: u64,
        bytes_total: u64,
    ) -> Self {
        Self {
            app,
            version_id,
            install_id,
            phase,
            count,
            files_done: Arc::new(AtomicUsize::new(0)),
            bytes_done: Arc::new(AtomicU64::new(0)),
            bytes_total,
            reused: Arc::new(AtomicUsize::new(0)),
            last_emit: Arc::new(AtomicU64::new(0)),
        }
    }

    /// 记录一个已下载完成（或复用）的文件，累加字节与计数
    pub fn add_done(&self, size: u64) {
        self.bytes_done.fetch_add(size, Ordering::Relaxed);
        self.files_done.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录一个被复用的文件（已存在无需下载）
    pub fn add_reused(&self, size: u64) {
        self.bytes_done.fetch_add(size, Ordering::Relaxed);
        self.files_done.fetch_add(1, Ordering::Relaxed);
        self.reused.fetch_add(1, Ordering::Relaxed);
    }

    /// 只累加文件计数（用于无字节量的步骤，如处理器）
    pub fn add_file(&self) {
        self.files_done.fetch_add(1, Ordering::Relaxed);
    }

    pub fn emit(
        &self,
        name: String,
        file_bytes_done: u64,
        file_size: u64,
        speed: u64,
        finished: bool,
        reused: bool,
    ) {
        let index = self.files_done.load(Ordering::Relaxed) as u64;
        let bytes_done = self.bytes_done.load(Ordering::Relaxed) + file_bytes_done;
        let payload = DownloadProgress {
            version_id: self.version_id.clone(),
            install_id: self.install_id.clone(),
            phase: self.phase.clone(),
            name,
            index,
            count: self.count,
            bytes_done,
            bytes_total: self.bytes_total,
            speed,
            finished,
            file_bytes_done,
            file_size,
            reused,
            reused_count: self.reused.load(Ordering::Relaxed) as u64,
        };
        if let Err(e) = self.app.emit(DOWNLOAD_PROGRESS_EVENT, &payload) {
            tracing::warn!("发送下载进度事件失败: {}", e);
        }
    }

    /// 节流 emit：同一阶段 150ms 内最多 emit 一次，避免复用/完成大量文件时的事件洪泛
    pub fn emit_throttled(
        &self,
        name: String,
        file_bytes_done: u64,
        file_size: u64,
        speed: u64,
        finished: bool,
        reused: bool,
    ) {
        let now = now_ms();
        if now.saturating_sub(self.last_emit.load(Ordering::Relaxed)) < 150 {
            return;
        }
        self.last_emit.store(now, Ordering::Relaxed);
        self.emit(name, file_bytes_done, file_size, speed, finished, reused);
    }
}

// | 取消与临时文件 |

/// 取消标志是否已置位
pub fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false)
}

/// 临时分片文件路径（在目标路径后追加固定后缀）
pub fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_os_string();
    s.push(PART_SUFFIX);
    PathBuf::from(s)
}

/// 指数退避时长：`300ms * 3^attempt`，并设上限，避免重试间隔无限增长
pub(crate) fn backoff_delay(attempt: u32) -> Duration {
    let factor = 3u64.saturating_pow(attempt);
    Duration::from_millis(
        BACKOFF_BASE_MS
            .saturating_mul(factor)
            .min(BACKOFF_MAX_MS),
    )
}

// | 哈希与轻量请求 |

/// 计算单个字节块的 SHA-1 十六进制摘要
pub fn sha1_hex(data: &[u8]) -> String {
    format!("{:x}", Sha1::digest(data))
}

/// 异步读取文件并计算 SHA-1（避免在 async 上下文中阻塞运行时）
pub async fn sha1_hex_file(path: &Path) -> Result<String> {
    let data = tokio::fs::read(path)
        .await
        .with_context(|| format!("读取 {} 失败", path.display()))?;
    Ok(sha1_hex(&data))
}

/// 整块下载并返回字节（适用于 JSON/小型文件）
pub async fn fetch_bytes(url: &str) -> Result<Vec<u8>> {
    let response = HTTP_CLIENT
        .get(url)
        .send()
        .await
        .with_context(|| format!("请求失败: {}", url))?;
    if !response.status().is_success() {
        bail!("HTTP {} {}", response.status(), url);
    }
    Ok(response.bytes().await?.to_vec())
}

// | 复用判定 |

/// 判断本地文件可否复用：存在 + 大小匹配（若给定）+ SHA-1 匹配（若给定且未跳过）。
///
/// 无哈希兜底时空文件一律判为不可复用，避免把中断残留的 0 字节文件当作有效文件。
pub async fn file_matches(
    path: &Path,
    expected_size: Option<u64>,
    expected_sha1: Option<&str>,
    skip_sha1: bool,
) -> bool {
    let Ok(meta) = tokio::fs::metadata(path).await else {
        return false;
    };
    if let Some(size) = expected_size {
        if meta.len() != size {
            return false;
        }
    }
    if skip_sha1 || expected_sha1.is_none() {
        return meta.len() > 0;
    }
    match tokio::fs::read(path).await {
        Ok(data) => sha1_hex(&data).eq_ignore_ascii_case(expected_sha1.unwrap()),
        Err(_) => false,
    }
}

// | 下载与落盘 |

/// 下载一个文件到目标位置：指数退避重试 + 断点续传 + 流式 SHA-1 + 原子改名。
///
/// - 临时文件写在 `<dest>.tmml-part`；
/// - 若临时文件已存在且服务端支持 `Range`，则续传（206），否则从头重下；
/// - `cancel` 置位时删除临时文件并返回错误；
/// - `progress` 非空时推送字节级进度。
pub async fn download_to_file(
    url: &str,
    dest: &Path,
    expected_sha1: Option<&str>,
    progress: Option<&PhaseProgress>,
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    let mut last_error: Option<anyhow::Error> = None;
    for attempt in 0..MAX_ATTEMPTS {
        if is_cancelled(cancel) {
            bail!("下载已取消");
        }
        match download_once(url, dest, expected_sha1, progress, cancel).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                if is_cancelled(cancel) {
                    return Err(e);
                }
                let delay = backoff_delay(attempt);
                if attempt + 1 < MAX_ATTEMPTS {
                    tracing::warn!(
                        "下载 {} 失败(第 {}/{} 次)，{}ms 后重试: {}",
                        url,
                        attempt + 1,
                        MAX_ATTEMPTS,
                        delay.as_millis(),
                        e
                    );
                }
                last_error = Some(e);
                if attempt + 1 < MAX_ATTEMPTS {
                    tokio::time::sleep(delay).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow!("下载失败: {}", url)))
}

/// 把已存在的临时分片内容喂给 hasher（用于续传时补齐前缀哈希）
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

async fn download_once(
    url: &str,
    dest: &Path,
    expected_sha1: Option<&str>,
    progress: Option<&PhaseProgress>,
    cancel: Option<&AtomicBool>,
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
    let response = request.send().await?;
    let status = response.status();

    let resume = existing > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT;
    if !resume && !status.is_success() {
        bail!("HTTP {} {}", status, url);
    }
    let skip = if resume { existing } else { 0 };
    let file_size = response.content_length().unwrap_or(0) + skip;
    let name = dest.display().to_string();

    let mut hasher = Sha1::new();
    let mut file = if resume {
        // 续传：先补齐已落盘部分的哈希，再追加写入
        hash_existing(&tmp, &mut hasher).await?;
        tokio::fs::OpenOptions::new().append(true).open(&tmp).await?
    } else {
        tokio::fs::File::create(&tmp).await?
    };

    let mut stream = response.bytes_stream();
    let mut written: u64 = skip;
    let mut last_emit = Instant::now();
    let mut bytes_since_last: u64 = 0;
    while let Some(chunk) = stream.next().await {
        if is_cancelled(cancel) {
            let _ = tokio::fs::remove_file(&tmp).await;
            bail!("下载已取消");
        }
        let chunk = chunk?;
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        written += chunk.len() as u64;
        bytes_since_last += chunk.len() as u64;

        if let Some(p) = progress {
            if last_emit.elapsed() >= Duration::from_millis(150) {
                let speed =
                    (bytes_since_last as f64 / last_emit.elapsed().as_secs_f64()).round() as u64;
                p.emit_throttled(name.clone(), written, file_size, speed, false, false);
                last_emit = Instant::now();
                bytes_since_last = 0;
            }
        }
    }
    file.flush().await?;
    drop(file);

    if let Some(expected) = expected_sha1 {
        let digest = format!("{:x}", hasher.finalize());
        if !digest.eq_ignore_ascii_case(expected) {
            let _ = tokio::fs::remove_file(&tmp).await;
            bail!("sha1 校验失败: {} (期望 {} 实际 {})", url, expected, digest);
        }
    }

    tokio::fs::rename(&tmp, dest).await?;

    if let Some(p) = progress {
        p.add_done(written);
        p.emit(name, written, file_size.max(written), 0, true, false);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_known_vector() {
        assert_eq!(
            sha1_hex(b"hello world"),
            "2aae6c35c94fcfb415dbe95f408b9ce91ee846ed"
        );
    }

    #[test]
    fn backoff_grows_then_caps() {
        // 300ms * 3^n
        assert_eq!(backoff_delay(0), Duration::from_millis(300));
        assert_eq!(backoff_delay(1), Duration::from_millis(900));
        assert_eq!(backoff_delay(2), Duration::from_millis(2_700));
        // 上限保护：足够大的次数不会溢出，也不会超过上限
        assert_eq!(backoff_delay(30), Duration::from_millis(BACKOFF_MAX_MS));
    }

    #[test]
    fn part_path_appends_suffix_without_clobbering_extension() {
        let a = part_path(Path::new("/tmp/a.jar"));
        let b = part_path(Path::new("/tmp/a.dat"));
        assert_ne!(a, b);
        assert!(a.to_string_lossy().ends_with("a.jar.tmml-part"));
        // 无扩展名文件也不会丢名字
        let c = part_path(Path::new("/tmp/blob"));
        assert!(c.to_string_lossy().ends_with("blob.tmml-part"));
    }

    #[tokio::test]
    async fn file_matches_rejects_missing_and_empty() {
        let dir = std::env::temp_dir().join(format!("tmml-core-test-{}", std::process::id()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let missing = dir.join("nope.bin");
        assert!(!file_matches(&missing, None, None, false).await);

        let empty = dir.join("empty.bin");
        tokio::fs::write(&empty, b"").await.unwrap();
        // 无 sha1 时空文件必须判为不可复用
        assert!(!file_matches(&empty, None, None, false).await);
        assert!(!file_matches(&empty, None, None, true).await);

        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn file_matches_checks_size_and_sha1() {
        let dir = std::env::temp_dir().join(format!("tmml-core-test2-{}", std::process::id()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let path = dir.join("data.bin");
        tokio::fs::write(&path, b"hello world").await.unwrap();
        let sha = sha1_hex(b"hello world");

        // 大小匹配 + 哈希匹配 -> 复用
        assert!(file_matches(&path, Some(11), Some(&sha), false).await);
        // 大小不匹配 -> 拒绝
        assert!(!file_matches(&path, Some(99), Some(&sha), false).await);
        // 哈希不匹配 -> 拒绝
        assert!(!file_matches(&path, Some(11), Some("deadbeef"), false).await);
        // skip_sha1 时只看大小
        assert!(file_matches(&path, Some(11), None, true).await);

        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
