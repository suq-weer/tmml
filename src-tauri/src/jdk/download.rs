//! Retry interrupted JDK downloads without imposing a deadline on an active body.

use anyhow::{bail, Context, Result};
use reqwest::{header, Client, Response, StatusCode, Url};
use sha1::{Digest, Sha1};
use std::{
    future::Future,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        LazyLock,
    },
    time::{Duration, Instant},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::downloader::core::part_path;

const MAX_ATTEMPTS: u32 = 8;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);
static CLIENT: LazyLock<Client> = LazyLock::new(|| {
    Client::builder()
        .user_agent(concat!(
            env!("CARGO_PKG_NAME"),
            "/",
            env!("CARGO_PKG_VERSION")
        ))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        // Range offsets address the exact archive bytes, never a decoded HTTP body.
        .no_gzip()
        .build()
        .expect("构建 JDK 下载客户端失败")
});

pub(super) fn check_cancelled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        bail!("下载已取消");
    }
    Ok(())
}

async fn cancellable<T>(cancel: &AtomicBool, future: impl Future<Output = T>) -> Result<T> {
    check_cancelled(cancel)?;
    tokio::select! {
        output = future => Ok(output),
        error = async {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Err(error) = check_cancelled(cancel) { break error; }
            }
        } => Err(error),
    }
}

#[derive(Default)]
struct Partial {
    written: u64,
    total: Option<u64>,
    etag: Option<header::HeaderValue>,
    source: Option<Url>,
}

fn strong_etag(response: &Response) -> Option<header::HeaderValue> {
    let value = response.headers().get(header::ETAG)?;
    let opaque = value.as_bytes().strip_prefix(b"\"")?.strip_suffix(b"\"")?;
    opaque
        .iter()
        .all(|b| *b == 0x21 || (0x23..=0x7e).contains(b) || *b >= 0x80)
        .then(|| value.clone())
}

fn content_range(response: &Response) -> Option<(u64, u64, u64)> {
    let value = response
        .headers()
        .get(header::CONTENT_RANGE)?
        .to_str()
        .ok()?;
    let (bounds, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = bounds.split_once('-')?;
    let (start, end, total) = (start.parse().ok()?, end.parse().ok()?, total.parse().ok()?);
    (start <= end && end < total).then_some((start, end, total))
}

enum Attempt {
    Complete,
    Retry(String),
}

async fn transfer(
    mut response: Response,
    tmp: &Path,
    partial: &mut Partial,
    cancel: &AtomicBool,
    progress: &mut impl FnMut(u64, u64, u64),
) -> Result<Attempt> {
    let status = response.status();
    let response_etag = strong_etag(&response);
    let length = response.content_length();
    if matches!(status, StatusCode::OK | StatusCode::PARTIAL_CONTENT)
        && response
            .headers()
            .get_all(header::CONTENT_ENCODING)
            .iter()
            .any(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        bail!("服务器未按请求返回原始 JDK 归档（Content-Encoding 非 identity）");
    }
    let expected_end = match status {
        StatusCode::OK => {
            *partial = Partial {
                written: 0,
                total: length,
                etag: response_etag,
                source: Some(response.url().clone()),
            };
            length
        }
        StatusCode::PARTIAL_CONTENT if partial.written > 0 => {
            let valid = content_range(&response).filter(|&(start, end, total)| {
                start == partial.written
                    && partial.total.is_none_or(|n| n == total)
                    && length.is_none_or(|n| n == end - start + 1)
                    && partial.etag.as_ref().is_none_or(|etag| {
                        Some(etag) == response_etag.as_ref()
                            && partial.source.as_ref() == Some(response.url())
                    })
            });
            let Some((_, end, total)) = valid else {
                *partial = Partial::default();
                return Ok(Attempt::Retry(
                    "服务器返回的续传范围或版本无效，将从头下载".into(),
                ));
            };
            partial.total = Some(total);
            Some(end + 1)
        }
        StatusCode::RANGE_NOT_SATISFIABLE if partial.written > 0 => {
            *partial = Partial::default();
            return Ok(Attempt::Retry("服务器不再接受续传范围，将从头下载".into()));
        }
        StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS => {
            return Ok(Attempt::Retry(format!("HTTP {status}")))
        }
        _ if status.is_server_error() => return Ok(Attempt::Retry(format!("HTTP {status}"))),
        _ => bail!("服务器未返回有效的 JDK 下载响应：HTTP {status}"),
    };
    let total = partial.total.unwrap_or(0);
    let mut file = if partial.written == 0 {
        tokio::fs::File::create(tmp).await?
    } else {
        tokio::fs::OpenOptions::new().append(true).open(tmp).await?
    };
    progress(partial.written, total, 0);
    let mut last_emit = Instant::now();
    let mut bytes_since_emit = 0;
    let failure = loop {
        match cancellable(cancel, response.chunk()).await? {
            Ok(Some(chunk)) => {
                let end = partial
                    .written
                    .checked_add(chunk.len() as u64)
                    .context("JDK 归档大小超出限制")?;
                if expected_end.is_some_and(|limit| end > limit) {
                    *partial = Partial::default();
                    break Some("服务器返回的数据超出声明范围，将从头下载".into());
                }
                file.write_all(&chunk).await?;
                partial.written = end;
                bytes_since_emit += chunk.len() as u64;
                let elapsed = last_emit.elapsed();
                if elapsed >= PROGRESS_INTERVAL {
                    progress(
                        end,
                        total,
                        (bytes_since_emit as f64 / elapsed.as_secs_f64()).round() as u64,
                    );
                    bytes_since_emit = 0;
                    last_emit = Instant::now();
                }
            }
            Ok(None) => break None,
            Err(error) => break Some(format!("读取 JDK 响应体中断：{:#}", error.without_url())),
        }
    };
    file.flush().await?;
    if let Some(reason) = failure {
        if partial.total == Some(partial.written) {
            // Broken framing even though the bytes arrived; do not resume at EOF.
            *partial = Partial::default();
        }
        return Ok(Attempt::Retry(reason));
    }
    if expected_end.is_some_and(|end| partial.written != end)
        || partial.total.is_some_and(|total| partial.written != total)
        || partial.written == 0
    {
        return Ok(Attempt::Retry("JDK 响应体尚未接收完整".into()));
    }
    Ok(Attempt::Complete)
}

async fn verify_digest(path: &Path, expected: &str, cancel: &AtomicBool) -> Result<()> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha1::new();
    let mut buf = vec![0; 64 * 1024];
    loop {
        check_cancelled(cancel)?;
        let read = file.read(&mut buf).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    if !format!("{:x}", hasher.finalize()).eq_ignore_ascii_case(expected) {
        bail!("JDK 下载文件的 SHA-1 校验失败");
    }
    Ok(())
}

pub(super) async fn download_file(
    url: &str,
    dest: &Path,
    expected_sha1: Option<&str>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, u64, u64),
) -> Result<()> {
    let tmp = part_path(dest);
    let result = download_to_part(url, dest, &tmp, expected_sha1, cancel, &mut progress).await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    result
}

async fn download_to_part(
    url: &str,
    dest: &Path,
    tmp: &Path,
    expected_sha1: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut impl FnMut(u64, u64, u64),
) -> Result<()> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut partial = Partial::default();
    for attempt in 1..=MAX_ATTEMPTS {
        // Do not splice unversioned responses if no supplier checksum can verify them.
        if partial.etag.is_none() && expected_sha1.is_none() {
            partial = Partial::default();
        }
        let mut request = CLIENT.get(url).header(header::ACCEPT_ENCODING, "identity");
        if partial.written > 0 {
            request = request.header(header::RANGE, format!("bytes={}-", partial.written));
            if let Some(etag) = &partial.etag {
                request = request.header(header::IF_RANGE, etag);
            }
        }
        let outcome = match cancellable(cancel, request.send()).await? {
            Ok(response) => transfer(response, tmp, &mut partial, cancel, progress).await?,
            Err(error) if error.is_builder() || error.is_redirect() => {
                return Err(error.without_url()).context("JDK 下载请求无效")
            }
            Err(error) => Attempt::Retry(format!(
                "连接 JDK 下载服务器失败：{:#}",
                error.without_url()
            )),
        };
        match outcome {
            Attempt::Complete => {
                if let Some(expected) = expected_sha1 {
                    verify_digest(tmp, expected, cancel).await?;
                }
                check_cancelled(cancel)?;
                tokio::fs::rename(tmp, dest)
                    .await
                    .context("保存 JDK 归档失败")?;
                progress(partial.written, partial.total.unwrap_or(partial.written), 0);
                return Ok(());
            }
            Attempt::Retry(reason) if attempt == MAX_ATTEMPTS => {
                bail!("JDK 下载失败（已尝试 {attempt} 次）：{reason}")
            }
            Attempt::Retry(reason) => {
                tracing::warn!(attempt, offset = partial.written, %reason, "JDK 下载将自动重试");
                cancellable(
                    cancel,
                    tokio::time::sleep(Duration::from_millis((250 << (attempt - 1)).min(4000))),
                )
                .await?;
            }
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests;
