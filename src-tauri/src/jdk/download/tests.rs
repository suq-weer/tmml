//! `jdk::download::download_file` 的回归测试。
//!
//! 全部通过 localhost 上的真实 Tokio TCP HTTP 服务驱动，不 mock 全局 reqwest 客户端：
//! 服务端按请求序号返回脚本化响应；断流场景在写完 headers 与 body 前缀后立刻半关闭连接，
//! 让 reqwest 尽快看到流错误，避免测试靠 sleep 等待。
//!
//! 覆盖契约：
//! - 首次请求不带 Range；
//! - 断流后仅在稳定强 ETag（Range + If-Range）或预期 SHA-1 允许续传；
//! - 无验证器时从头重下，不带 Range；
//! - 206 的 Content-Range / ETag 不正确时拒绝旧字节并全量重下，不拼接；
//! - 忽略 Range 的 200 响应整体替换旧字节；
//! - 摘要不匹配或取消时不发布目标文件，并清理 `<dest>.tmml-part`。

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Notify,
};

use crate::downloader::core::part_path;

/// 单次下载的最长等待时间；用于让未收敛的重试快速失败而不是挂住测试。
const TEST_TIMEOUT: Duration = Duration::from_secs(5);

/// 完整文件长度与首次断流前已发送的前缀长度。
const TOTAL: usize = 32 * 1024;
const PREFIX: usize = 12 * 1024;

fn full_bytes() -> Vec<u8> {
    (0..TOTAL)
        .map(|index| ((index * 31 + 7) % 251) as u8)
        .collect()
}

fn sha1_hex(bytes: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    let mut hasher = Sha1::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "tmml-jdk-download-{tag}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn dest(&self) -> PathBuf {
        self.0.join("jdk-archive.tar.gz")
    }

    /// 临时目录下当前存在的文件（不含目录）。
    fn files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.0)
            .unwrap()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.is_file())
            .collect();
        files.sort();
        files
    }

    fn assert_only_published(&self, dest: &Path) {
        assert_eq!(
            self.files(),
            vec![dest.to_path_buf()],
            "成功后临时目录应只留下已发布的目标文件"
        );
        assert!(
            !part_path(dest).exists(),
            "成功后不得遗留 part 临时文件"
        );
    }

    fn assert_nothing_published(&self, dest: &Path) {
        assert!(!dest.exists(), "失败或取消时不得发布目标文件");
        assert!(
            !part_path(dest).exists(),
            "失败或取消后不得遗留 part 临时文件"
        );
        assert!(
            self.files().is_empty(),
            "失败或取消后临时目录应为空，实际: {:?}",
            self.files()
        );
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Debug)]
struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    fn range(&self) -> Option<&str> {
        self.header("range")
    }

    fn if_range(&self) -> Option<&str> {
        self.header("if-range")
    }

    /// 解析 `Range: bytes=<start>-` 起始偏移；其它形式一律视为 `None`。
    fn range_start(&self) -> Option<usize> {
        self.range()?
            .strip_prefix("bytes=")?
            .strip_suffix('-')?
            .parse()
            .ok()
    }
}

struct ResponseSpec {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    content_length: Option<usize>,
    hold_open: bool,
    sent: Option<Arc<Notify>>,
}

fn response(status: u16, body: impl AsRef<[u8]>) -> ResponseSpec {
    ResponseSpec {
        status,
        headers: Vec::new(),
        body: body.as_ref().to_vec(),
        content_length: None,
        hold_open: false,
        sent: None,
    }
}

impl ResponseSpec {
    fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_string(), value.into()));
        self
    }

    /// 声明比实际发送更长的 Content-Length：发送完 headers 与 body 前缀后立即关闭连接，
    /// 客户端会读到截断的响应体。
    fn truncated_to(mut self, declared_length: usize) -> Self {
        self.content_length = Some(declared_length);
        self
    }

    /// 写完后不关闭连接、也不补发剩余字节，让客户端一直等待响应体。
    fn hold_open(mut self) -> Self {
        self.hold_open = true;
        self
    }

    /// headers 与 body 已 flush 给客户端时触发一次通知（在 hold_open 的等待之前）。
    fn notify_when_sent(mut self, sent: Arc<Notify>) -> Self {
        self.sent = Some(sent);
        self
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        206 => "Partial Content",
        416 => "Range Not Satisfiable",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

async fn read_request(stream: &mut TcpStream) -> io::Result<Request> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "请求在 headers 完整前结束",
            ));
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position;
        }
        if buffer.len() > 64 * 1024 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "请求头过大"));
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]);
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next().unwrap_or("").split_whitespace();
    let method = request_line.next().unwrap_or("").to_string();
    let path = request_line.next().unwrap_or("").to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    Ok(Request {
        method,
        path,
        headers,
    })
}

async fn send_response(stream: &mut TcpStream, spec: ResponseSpec) -> io::Result<()> {
    let content_length = spec.content_length.unwrap_or(spec.body.len());
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nConnection: close\r\nContent-Length: {}\r\n",
        spec.status,
        reason_phrase(spec.status),
        content_length
    );
    for (name, value) in &spec.headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&spec.body).await?;
    stream.flush().await?;
    if let Some(sent) = &spec.sent {
        sent.notify_one();
    }
    if spec.hold_open {
        // 挂起响应体：连接保持打开，但不再发送剩余字节，直到测试结束运行被丢弃。
        tokio::time::sleep(Duration::from_secs(30)).await;
        return Ok(());
    }
    // 半关闭写端：完整响应正常 EOF；截断响应则让客户端立刻看到流错误。
    stream.shutdown().await?;
    Ok(())
}

struct MockServer {
    base: String,
    requests: Arc<Mutex<Vec<Request>>>,
    handle: tokio::task::JoinHandle<()>,
}

impl MockServer {
    async fn start<F>(handler: F) -> Self
    where
        F: Fn(usize, &Request) -> ResponseSpec + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let handler = Arc::new(handler);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let recorded = recorded.clone();
                let handler = handler.clone();
                tokio::spawn(async move {
                    let Ok(request) = read_request(&mut stream).await else {
                        return;
                    };
                    let index = {
                        let mut recorded = recorded.lock().unwrap();
                        recorded.push(request.clone());
                        recorded.len() - 1
                    };
                    let spec = handler(index, &request);
                    let _ = send_response(&mut stream, spec).await;
                });
            }
        });
        Self {
            base: format!("http://{addr}"),
            requests,
            handle,
        }
    }

    fn url(&self) -> String {
        format!("{}/jdk-archive.tar.gz", self.base)
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn timed<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(TEST_TIMEOUT, future)
        .await
        .expect("download_file 超过测试时限（可能重试未收敛）")
}

async fn call_download(
    server: &MockServer,
    dest: &Path,
    expected_sha1: Option<&str>,
    cancel: &AtomicBool,
) -> anyhow::Result<()> {
    timed(super::download_file(
        &server.url(),
        dest,
        expected_sha1,
        cancel,
        |_, _, _| {},
    ))
    .await
}

const ETAG: &str = "\"jdk-v1\"";

// | 基线 |

#[tokio::test]
async fn downloads_full_file_and_publishes_after_checksum() {
    let dir = TempDir::new("full");
    let dest = dir.dest();
    let full = full_bytes();
    let served = full.clone();
    let server = MockServer::start(move |_, _| response(200, &served)).await;
    let cancel = AtomicBool::new(false);
    let digest = sha1_hex(&full);

    call_download(&server, &dest, Some(&digest), &cancel)
        .await
        .expect("完整下载应成功");

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/jdk-archive.tar.gz");
    assert!(requests[0].range().is_none(), "首次请求不应带 Range");
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), full);
    dir.assert_only_published(&dest);
}

// | 断流续传 |

#[tokio::test]
async fn resumes_after_truncation_with_strong_etag_and_if_range() {
    let dir = TempDir::new("etag-resume");
    let dest = dir.dest();
    let full = full_bytes();
    let served = full.clone();
    let server = MockServer::start(move |index, _| match index {
        0 => response(200, &served[..PREFIX])
            .header("ETag", ETAG)
            .header("Accept-Ranges", "bytes")
            .truncated_to(TOTAL),
        1 => response(206, &served[PREFIX..])
            .header("ETag", ETAG)
            .header(
                "Content-Range",
                format!("bytes {PREFIX}-{}/{}", TOTAL - 1, TOTAL),
            ),
        _ => response(200, &served).header("ETag", ETAG),
    })
    .await;
    let cancel = AtomicBool::new(false);

    call_download(&server, &dest, None, &cancel)
        .await
        .expect("带稳定强 ETag 的断流应自动续传成功");

    let requests = server.requests();
    assert_eq!(requests.len(), 2, "请求序列异常: {requests:#?}");
    assert!(requests[0].range().is_none(), "首次请求不应带 Range");
    assert_eq!(
        requests[1].range(),
        Some(format!("bytes={PREFIX}-").as_str()),
        "续传请求应从已落盘前缀之后开始"
    );
    assert_eq!(
        requests[1].if_range(),
        Some(ETAG),
        "续传请求应携带稳定强 ETag 的 If-Range"
    );
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), full);
    dir.assert_only_published(&dest);
}

#[tokio::test]
async fn checksum_allows_resume_without_etag() {
    let dir = TempDir::new("checksum-resume");
    let dest = dir.dest();
    let full = full_bytes();
    let digest = sha1_hex(&full);
    let served = full.clone();
    let server = MockServer::start(move |index, _| match index {
        0 => response(200, &served[..PREFIX]).truncated_to(TOTAL),
        1 => response(206, &served[PREFIX..]).header(
            "Content-Range",
            format!("bytes {PREFIX}-{}/{}", TOTAL - 1, TOTAL),
        ),
        _ => response(200, &served),
    })
    .await;
    let cancel = AtomicBool::new(false);

    call_download(&server, &dest, Some(&digest), &cancel)
        .await
        .expect("有预期 SHA-1 时无 ETag 也应允许续传并校验通过");

    let requests = server.requests();
    assert_eq!(requests.len(), 2, "请求序列异常: {requests:#?}");
    assert!(requests[0].range().is_none(), "首次请求不应带 Range");
    assert_eq!(
        requests[1].range_start(),
        Some(PREFIX),
        "有 checksum 时断流应尝试 Range 续传"
    );
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), full);
    dir.assert_only_published(&dest);
}

// | 无验证器 |

#[tokio::test]
async fn truncation_without_validator_restarts_from_scratch_without_range() {
    let dir = TempDir::new("no-validator");
    let dest = dir.dest();
    let full = full_bytes();
    let served = full.clone();
    let server = MockServer::start(move |index, _| match index {
        0 => response(200, &served[..PREFIX]).truncated_to(TOTAL),
        _ => response(200, &served),
    })
    .await;
    let cancel = AtomicBool::new(false);

    call_download(&server, &dest, None, &cancel)
        .await
        .expect("无验证器时断流后应从头重下成功");

    let requests = server.requests();
    assert_eq!(requests.len(), 2, "请求序列异常: {requests:#?}");
    assert!(requests[0].range().is_none(), "首次请求不应带 Range");
    assert!(
        requests[1].range().is_none(),
        "无 ETag 且无 checksum 时不得带 Range 续传，实际: {:?}",
        requests[1].range()
    );
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), full);
    dir.assert_only_published(&dest);
}

#[tokio::test]
async fn weak_etag_does_not_allow_resume() {
    let dir = TempDir::new("weak-etag");
    let dest = dir.dest();
    let full = full_bytes();
    let served = full.clone();
    let weak = "W/\"jdk-v1\"";
    let server = MockServer::start(move |index, _| match index {
        0 => response(200, &served[..PREFIX])
            .header("ETag", weak)
            .truncated_to(TOTAL),
        _ => response(200, &served).header("ETag", weak),
    })
    .await;
    let cancel = AtomicBool::new(false);

    call_download(&server, &dest, None, &cancel)
        .await
        .expect("弱 ETag 不能证明字节范围一致，应从零重下成功");

    let requests = server.requests();
    assert_eq!(requests.len(), 2, "请求序列异常: {requests:#?}");
    assert!(requests[0].range().is_none(), "首次请求不应带 Range");
    assert!(
        requests[1].range().is_none(),
        "弱 ETag 不能用于 Range 续传，实际: {:?}",
        requests[1].range()
    );
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), full);
    dir.assert_only_published(&dest);
}

#[tokio::test]
async fn stale_part_without_validator_is_not_resumed() {
    let dir = TempDir::new("stale-part");
    let dest = dir.dest();
    let part = part_path(&dest);
    tokio::fs::write(&part, &b"stale-part-bytes"[..]).await.unwrap();
    let full = full_bytes();
    let served = full.clone();
    let server = MockServer::start(move |_, _| response(200, &served)).await;
    let cancel = AtomicBool::new(false);

    call_download(&server, &dest, None, &cancel)
        .await
        .expect("遗留 part 无验证器时应丢弃并全量重下成功");

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0].range().is_none(),
        "仅存在 part、没有验证器时首次请求不应带 Range，实际: {:?}",
        requests[0].range()
    );
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), full);
    dir.assert_only_published(&dest);
}

// | 206 防御与回退 |

#[tokio::test]
async fn range_ignored_200_fallback_replaces_partial_instead_of_appending() {
    let dir = TempDir::new("range-ignored");
    let dest = dir.dest();
    let full = full_bytes();
    let served = full.clone();
    let server = MockServer::start(move |index, _| match index {
        0 => response(200, &served[..PREFIX])
            .header("ETag", ETAG)
            .truncated_to(TOTAL),
        // 忽略 Range：返回完整 200，而不是 206。
        _ => response(200, &served).header("ETag", ETAG),
    })
    .await;
    let cancel = AtomicBool::new(false);

    call_download(&server, &dest, None, &cancel)
        .await
        .expect("Range 被忽略返回 200 时应回退为全量写入成功");

    let requests = server.requests();
    assert_eq!(requests.len(), 2, "请求序列异常: {requests:#?}");
    assert!(requests[0].range().is_none(), "首次请求不应带 Range");
    assert_eq!(
        requests[1].range_start(),
        Some(PREFIX),
        "第二次请求应尝试从已落盘前缀续传"
    );
    assert_eq!(
        tokio::fs::read(&dest).await.unwrap(),
        full,
        "200 回退必须丢弃旧前缀并整体替换，不能把旧前缀与完整响应拼接"
    );
    assert!(
        dir.files().iter().all(|p| p != &part_path(&dest)),
        "完成后不得遗留 part 临时文件"
    );
    dir.assert_only_published(&dest);
}

#[tokio::test]
async fn bad_content_range_on_206_discards_partial_and_refetches_without_range() {
    let dir = TempDir::new("bad-content-range");
    let dest = dir.dest();
    let full = full_bytes();
    let served = full.clone();
    // 206 声称的范围从 0 开始（与请求的 PREFIX 偏移不符），响应体也是错误字节；
    // 若客户端误信并拼接，最终文件会损坏。
    let bogus: Vec<u8> = full.iter().map(|byte| byte ^ 0x5a).collect();
    let server = MockServer::start(move |index, _| match index {
        0 => response(200, &served[..PREFIX])
            .header("ETag", ETAG)
            .truncated_to(TOTAL),
        1 => response(206, &bogus)
            .header("ETag", ETAG)
            .header("Content-Range", format!("bytes 0-{}/{}", TOTAL - 1, TOTAL)),
        _ => response(200, &served).header("ETag", ETAG),
    })
    .await;
    let cancel = AtomicBool::new(false);

    call_download(&server, &dest, None, &cancel)
        .await
        .expect("错误 Content-Range 后应清理旧字节并全量重下成功");

    let requests = server.requests();
    assert_eq!(
        requests.len(),
        3,
        "错误 206 后应清理并重新发起一次全量请求，实际: {requests:#?}"
    );
    assert!(requests[0].range().is_none(), "首次请求不应带 Range");
    assert_eq!(
        requests[1].range_start(),
        Some(PREFIX),
        "第二次请求应带断点 Range"
    );
    assert!(
        requests[2].range().is_none(),
        "拒绝错误 206 后必须清理旧字节并全量重下（不得带 Range 拼接），实际: {:?}",
        requests[2].range()
    );
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), full);
    dir.assert_only_published(&dest);
}

#[tokio::test]
async fn changed_etag_on_206_discards_partial_and_refetches_full() {
    let dir = TempDir::new("changed-etag");
    let dest = dir.dest();
    let full = full_bytes();
    let served = full.clone();
    // 即使 Content-Range 看起来合法，ETag 变了就说明资源已变化；余下字节给错误内容，
    // 若客户端仍拼接，最终文件会损坏。
    let bogus_tail: Vec<u8> = full[PREFIX..].iter().map(|byte| byte ^ 0x33).collect();
    let server = MockServer::start(move |index, _| match index {
        0 => response(200, &served[..PREFIX])
            .header("ETag", ETAG)
            .truncated_to(TOTAL),
        1 => response(206, &bogus_tail)
            .header("ETag", "\"jdk-v2\"")
            .header(
                "Content-Range",
                format!("bytes {PREFIX}-{}/{}", TOTAL - 1, TOTAL),
            ),
        _ => response(200, &served).header("ETag", "\"jdk-v2\""),
    })
    .await;
    let cancel = AtomicBool::new(false);

    call_download(&server, &dest, None, &cancel)
        .await
        .expect("ETag 变化后应丢弃旧字节并全量重下成功");

    let requests = server.requests();
    assert_eq!(
        requests.len(),
        3,
        "ETag 变化后应清理并重新发起一次全量请求，实际: {requests:#?}"
    );
    assert!(requests[0].range().is_none(), "首次请求不应带 Range");
    assert_eq!(requests[1].range_start(), Some(PREFIX));
    assert_eq!(
        requests[1].if_range(),
        Some(ETAG),
        "续传请求应携带首次响应的 ETag"
    );
    assert!(
        requests[2].range().is_none(),
        "ETag 变化后必须全量重下，不得带 Range，实际: {:?}",
        requests[2].range()
    );
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), full);
    dir.assert_only_published(&dest);
}

#[tokio::test]
async fn missing_etag_on_206_is_rejected_and_refetched_full() {
    let dir = TempDir::new("missing-etag");
    let dest = dir.dest();
    let full = full_bytes();
    let served = full.clone();
    let bogus_tail: Vec<u8> = full[PREFIX..].iter().map(|byte| byte ^ 0x77).collect();
    let server = MockServer::start(move |index, _| match index {
        0 => response(200, &served[..PREFIX])
            .header("ETag", ETAG)
            .truncated_to(TOTAL),
        1 => response(206, &bogus_tail).header(
            "Content-Range",
            format!("bytes {PREFIX}-{}/{}", TOTAL - 1, TOTAL),
        ),
        _ => response(200, &served).header("ETag", ETAG),
    })
    .await;
    let cancel = AtomicBool::new(false);

    call_download(&server, &dest, None, &cancel)
        .await
        .expect("206 缺少 ETag 时不能验证旧字节，应全量重下成功");

    let requests = server.requests();
    assert_eq!(
        requests.len(),
        3,
        "206 缺少 ETag 时应清理并全量重下，实际: {requests:#?}"
    );
    assert!(requests[0].range().is_none(), "首次请求不应带 Range");
    assert_eq!(requests[1].range_start(), Some(PREFIX));
    assert!(
        requests[2].range().is_none(),
        "无法验证 206 时必须全量重下，不得带 Range，实际: {:?}",
        requests[2].range()
    );
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), full);
    dir.assert_only_published(&dest);
}

// | 失败与取消 |

#[tokio::test]
async fn wrong_checksum_does_not_publish_destination_and_cleans_part() {
    let dir = TempDir::new("bad-checksum");
    let dest = dir.dest();
    let full = full_bytes();
    let served = full.clone();
    let server = MockServer::start(move |index, _| {
        if index == 0 {
            response(200, &served).header("ETag", ETAG)
        } else {
            // 摘要不匹配后若实现选择重试，也让其尽快以错误收敛。
            response(500, &b"[]"[..])
        }
    })
    .await;
    let cancel = AtomicBool::new(false);
    let wrong_digest = sha1_hex(b"different-content");
    assert_ne!(wrong_digest, sha1_hex(&full));

    let result = call_download(&server, &dest, Some(&wrong_digest), &cancel).await;

    assert!(result.is_err(), "SHA-1 不匹配必须返回错误");
    dir.assert_nothing_published(&dest);
}

#[tokio::test]
async fn cancel_flag_aborts_and_cleans_part() {
    let dir = TempDir::new("cancel");
    let dest = dir.dest();
    let part = part_path(&dest);
    tokio::fs::write(&part, &b"partial-bytes-before-cancel"[..])
        .await
        .unwrap();
    let full = full_bytes();
    let served = full.clone();
    let server = MockServer::start(move |_, _| response(200, &served)).await;
    let cancel = AtomicBool::new(true);

    let result = call_download(&server, &dest, None, &cancel).await;

    assert!(result.is_err(), "已取消的下载必须返回错误");
    dir.assert_nothing_published(&dest);
}

#[tokio::test]
async fn cancel_during_hung_response_body_aborts_promptly_and_cleans_part() {
    let dir = TempDir::new("cancel-hung-body");
    let dest = dir.dest();
    let full = full_bytes();
    let served = full.clone();
    let sent = Arc::new(Notify::new());
    let sent_for_server = sent.clone();
    let server = MockServer::start(move |_, _| {
        // 先发送 headers 与部分 body，声明完整的 Content-Length 后保持连接挂起，
        // 让客户端停在读取响应体的等待中。
        response(200, &served[..PREFIX])
            .truncated_to(TOTAL)
            .hold_open()
            .notify_when_sent(sent_for_server.clone())
    })
    .await;
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_for_task = cancel.clone();
    let url = server.url();
    let dest_for_task = dest.clone();
    let download = tokio::spawn(async move {
        timed(super::download_file(
            &url,
            &dest_for_task,
            None,
            &cancel_for_task,
            |_, _, _| {},
        ))
        .await
    });

    tokio::time::timeout(Duration::from_millis(500), sent.notified())
        .await
        .expect("服务端未能在 500ms 内发出响应头与 body 前缀");
    // 等客户端消费前缀并真正阻塞在剩余响应体上，再在响应体挂起期间取消。
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !download.is_finished(),
        "响应体仍挂起时下载任务不应提前结束（变成预取消）"
    );
    assert!(!dest.exists(), "响应体尚未收完时不得发布目标文件");

    cancel.store(true, Ordering::Relaxed);
    let result = tokio::time::timeout(Duration::from_millis(1000), download)
        .await
        .expect("响应体挂起期间取消应在 1 秒内返回（测试总时限 < 3 秒）")
        .expect("下载任务不应 panic");

    assert!(result.is_err(), "响应体挂起期间取消必须返回错误");
    dir.assert_nothing_published(&dest);
}

#[tokio::test(start_paused = true)]
async fn active_stream_longer_than_thirty_seconds_succeeds() {
    const CHUNK: usize = 2048;
    const CHUNKS: usize = 5;
    // 5 块共 4 个间隔：总模拟时长 32s > 30s，而每次读取间隔 8s < 30s。
    // 用来保证客户端按「相邻读取间隔」而不是「整个响应总时长」计时。
    const GAP: Duration = Duration::from_secs(8);
    const STREAM_TOTAL: usize = CHUNK * CHUNKS;

    let dir = TempDir::new("long-stream");
    let dest = dir.dest();
    let full: Vec<u8> = (0..STREAM_TOTAL)
        .map(|index| ((index * 17 + 3) % 251) as u8)
        .collect();
    let digest = sha1_hex(&full);
    let served = full.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded = Arc::new(Mutex::new(Vec::<Request>::new()));
    let recorded_for_server = recorded.clone();
    let handle = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let request = read_request(&mut stream).await.unwrap();
        recorded_for_server.lock().unwrap().push(request);
        let head = format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
            STREAM_TOTAL
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        for (index, chunk) in served.chunks(CHUNK).enumerate() {
            stream.write_all(chunk).await.unwrap();
            stream.flush().await.unwrap();
            if index + 1 < CHUNKS {
                tokio::time::sleep(GAP).await;
            }
        }
        stream.shutdown().await.unwrap();
    });
    let cancel = AtomicBool::new(false);
    let url = format!("http://{addr}/slow");

    let result = tokio::time::timeout(
        Duration::from_secs(60),
        super::download_file(&url, &dest, Some(&digest), &cancel, |_, _, _| {}),
    )
    .await
    .expect("模拟时间下流式下载应在 60 秒内完成");
    result.expect("总时长超过 30 秒但每块间隔小于 30 秒的连续传输应成功");
    handle.await.unwrap();

    let requests = recorded.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].range().is_none());
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), full);
    dir.assert_only_published(&dest);
}
