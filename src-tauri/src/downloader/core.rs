//! 共享下载原语：进度上报、HTTP 客户端、SHA-1 校验与原子写盘。
//!
//! 原版下载（`downloader::minecraft`）与加载器下载（`loader::download`）共用本模块，
//! 避免两份重复实现出现行为漂移。
//!
//! 落盘契约：写入 `<dest>.tmml-part` 临时文件 -> 流式 SHA-1 -> 校验通过后原子 rename；
//! 校验失败或取消时删除临时文件；普通重试期间保留临时文件以支持断点续传。

use std::{
    fmt::Debug,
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
use serde::de::DeserializeOwned;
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
        .user_agent(concat!(
            env!("CARGO_PKG_NAME"),
            "/",
            env!("CARGO_PKG_VERSION")
        ))
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(15))
        .build()
        .expect("构建 HTTP 客户端失败")
});

// Custom credentials must never be forwarded by reqwest to a redirect target.
static AUTH_HTTP_CLIENT: LazyLock<Client> = LazyLock::new(|| {
    Client::builder()
        .user_agent(concat!(
            env!("CARGO_PKG_NAME"),
            "/",
            env!("CARGO_PKG_VERSION")
        ))
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("构建安全 HTTP 客户端失败")
});
fn client_for(headers: &[(&str, &str)]) -> &'static Client {
    if headers.iter().any(|(name, _)| {
        name.eq_ignore_ascii_case("x-api-key") || name.eq_ignore_ascii_case("authorization")
    }) {
        &AUTH_HTTP_CLIENT
    } else {
        &HTTP_CLIENT
    }
}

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
    /// 安装内容文件（模组 / 资源包 / 光影 / 地图及其依赖）
    ContentFiles,
    /// 下载整合包内声明的文件
    ModpackFiles,
    /// 解压整合包 overrides 覆盖层
    ModpackOverrides,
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
    Duration::from_millis(BACKOFF_BASE_MS.saturating_mul(factor).min(BACKOFF_MAX_MS))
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

/// 单个 GET 请求的最大尝试次数（与文件下载一致的退避策略）
const FETCH_MAX_ATTEMPTS: u32 = 3;
/// 非 2xx 时最多把响应体的多少字符放进错误信息
const ERROR_BODY_SNIPPET_LIMIT: usize = 300;

/// 该状态码是否属于「瞬时、值得重试」：限流与 5xx
fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status == reqwest::StatusCode::REQUEST_TIMEOUT
        || status.is_server_error()
}

/// 解析 `Retry-After` 响应头（秒数形式），并做上限保护
fn parse_retry_after(response: &reqwest::Response) -> Option<Duration> {
    response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(|secs| Duration::from_secs(secs.min(30)))
}

/// 单次请求的失败信息：是否值得重试、以及服务端建议的间隔
struct FetchAttemptError {
    error: anyhow::Error,
    retryable: bool,
    retry_after: Option<Duration>,
}

/// 发一次 GET 请求并读取全部响应体
async fn fetch_bytes_once(
    url: &str,
    headers: &[(&str, &str)],
) -> std::result::Result<Vec<u8>, FetchAttemptError> {
    let mut request = client_for(headers).get(url);
    for (key, value) in headers {
        request = request.header(*key, *value);
    }
    let response = match request.send().await {
        Ok(response) => response,
        // 连接类错误（超时 / DNS / 连接重置）通常瞬时，值得重试
        Err(e) => {
            return Err(FetchAttemptError {
                error: anyhow!(e).context(format!("请求失败: {}", url)),
                retryable: true,
                retry_after: None,
            })
        }
    };

    let status = response.status();
    let retry_after = parse_retry_after(&response);
    if !status.is_success() {
        // 失败响应体通常带原因（Modrinth 返回 {"error":..,"description":..}），
        // 一并带上，避免只看到干巴巴的状态码而无从判断
        let body = if headers.iter().any(|(name, _)| {
            name.eq_ignore_ascii_case("x-api-key") || name.eq_ignore_ascii_case("authorization")
        }) {
            // Authenticated upstream errors may echo request credentials.
            String::new()
        } else {
            response.text().await.unwrap_or_default()
        };
        let snippet: String = body.chars().take(ERROR_BODY_SNIPPET_LIMIT).collect();
        let message = if snippet.trim().is_empty() {
            format!("HTTP {} {}", status, url)
        } else {
            format!("HTTP {} {}：{}", status, url, snippet.trim())
        };
        return Err(FetchAttemptError {
            error: anyhow!(message),
            retryable: is_retryable_status(status),
            retry_after,
        });
    }

    match response.bytes().await {
        Ok(bytes) => Ok(bytes.to_vec()),
        // 读体中断同样按瞬时错误处理
        Err(e) => Err(FetchAttemptError {
            error: anyhow!(e).context(format!("读取响应失败: {}", url)),
            retryable: true,
            retry_after: None,
        }),
    }
}

/// 整块下载并返回字节（适用于 JSON/小型文件）
pub async fn fetch_bytes(url: &str) -> Result<Vec<u8>> {
    fetch_bytes_with_headers(url, &[]).await
}

/// 带自定义请求头地整块下载并返回字节。
///
/// 内容源（Modrinth 需 `User-Agent`、CurseForge 需 `x-api-key`）复用同一实现，
/// 避免各自手写 reqwest 逻辑造成超时/错误处理漂移。
///
/// 对瞬时失败（网络错误 / 429 / 5xx）做有界指数退避重试，并尊重 `Retry-After`：
/// 这类请求常处在「原版已下载数百 MB 之后的最后一步」，一次抖动就让整段安装
/// 前功尽弃并不合理（文件下载早有同样策略，接口层此前却是单次请求）。
pub async fn fetch_bytes_with_headers(url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>> {
    for attempt in 0..FETCH_MAX_ATTEMPTS {
        match fetch_bytes_once(url, headers).await {
            Ok(bytes) => return Ok(bytes),
            Err(failure) => {
                let last_attempt = attempt + 1 >= FETCH_MAX_ATTEMPTS;
                // 不可重试（如 404 / 参数错误）或已是最后一次，直接上抛完整错误
                if !failure.retryable || last_attempt {
                    return Err(failure.error);
                }
                let delay = failure
                    .retry_after
                    .unwrap_or_else(|| backoff_delay(attempt));
                tracing::warn!(
                    "请求 {} 失败(第 {}/{} 次)，{}ms 后重试: {:#}",
                    url,
                    attempt + 1,
                    FETCH_MAX_ATTEMPTS,
                    delay.as_millis(),
                    failure.error
                );
                tokio::time::sleep(delay).await;
            }
        }
    }
    // 循环必然在上面 return；此处仅为满足类型检查
    bail!("请求失败: {}", url)
}

/// 带自定义请求头地请求并解析 JSON
pub async fn fetch_json_with_headers<T: DeserializeOwned + Debug>(
    url: &str,
    headers: &[(&str, &str)],
) -> Result<T> {
    let bytes = fetch_bytes_with_headers(url, headers).await?;
    serde_json::from_slice::<T>(&bytes).with_context(|| {
        format!(
            "解析 JSON 失败: {}（响应开头: {}）",
            url,
            String::from_utf8_lossy(&bytes[..bytes.len().min(200)])
        )
    })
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
    download_to_file_with_headers(url, dest, expected_sha1, &[], progress, cancel).await
}

/// 与 [`download_to_file`] 相同，但可携带自定义请求头（内容源 / 镜像鉴权场景）。
pub async fn download_to_file_with_headers(
    url: &str,
    dest: &Path,
    expected_sha1: Option<&str>,
    headers: &[(&str, &str)],
    progress: Option<&PhaseProgress>,
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    let mut last_error: Option<anyhow::Error> = None;
    for attempt in 0..MAX_ATTEMPTS {
        if is_cancelled(cancel) {
            let _ = tokio::fs::remove_file(part_path(dest)).await;
            bail!("下载已取消");
        }
        match download_once(url, dest, expected_sha1, headers, progress, cancel).await {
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
    headers: &[(&str, &str)],
    progress: Option<&PhaseProgress>,
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = part_path(dest);
    let existing = tokio::fs::metadata(&tmp)
        .await
        .map(|m| m.len())
        .unwrap_or(0);

    let mut request = client_for(headers).get(url);
    for (key, value) in headers {
        request = request.header(*key, *value);
    }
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
        tokio::fs::OpenOptions::new()
            .append(true)
            .open(&tmp)
            .await?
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

    if is_cancelled(cancel) {
        let _ = tokio::fs::remove_file(&tmp).await;
        bail!("下载已取消");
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

    #[tokio::test]
    async fn authenticated_requests_do_not_follow_redirects_or_echo_keys() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0; 8192];
            let _ = stream.read(&mut buffer).await.unwrap();
            stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/leak\r\nContent-Length: 10\r\nConnection: close\r\n\r\nsecret-key").await.unwrap();
        });
        let error = fetch_bytes_with_headers(&url, &[("x-api-key", "secret-key")])
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("302"));
        assert!(!error.contains("secret-key"));
        server.await.unwrap();
    }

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
    fn retryable_status_only_covers_transient_failures() {
        use reqwest::StatusCode;
        // 限流与服务端错误是瞬时的，应重试
        assert!(is_retryable_status(StatusCode::TOO_MANY_REQUESTS));
        assert!(is_retryable_status(StatusCode::REQUEST_TIMEOUT));
        assert!(is_retryable_status(StatusCode::INTERNAL_SERVER_ERROR));
        assert!(is_retryable_status(StatusCode::BAD_GATEWAY));
        assert!(is_retryable_status(StatusCode::SERVICE_UNAVAILABLE));
        // 参数 / 资源类错误重试也无济于事，应立即上抛，避免白等退避时间
        assert!(!is_retryable_status(StatusCode::BAD_REQUEST));
        assert!(!is_retryable_status(StatusCode::UNAUTHORIZED));
        assert!(!is_retryable_status(StatusCode::NOT_FOUND));
        assert!(!is_retryable_status(StatusCode::UNPROCESSABLE_ENTITY));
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
