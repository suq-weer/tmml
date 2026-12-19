//! 供应商图标主站发现与本地缓存。
//!
//! 边界：
//! - 网络：只访问 API 地址的**同源 HTTPS 主站**；只跟随同源 HTTPS 重定向（最多 2 次）；
//!   主站页面/图标请求各自限时，整体另有总超时；只接受有大小上限的栅格图片
//!   （PNG / JPEG / GIF / WebP / ICO，按魔数判定），拒绝 SVG / HTML / 非图片内容。
//! - 磁盘缓存：`<icons_dir>/<provider id>.json`，单个文件与 data URL 均有大小上限；
//!   读取时校验 `version` / `providerId` / `apiUrl` / data URL 与魔数是否匹配，任何
//!   不匹配都当作没有缓存；缓存只通过父模块在存储锁内、确认供应商仍存在后写入。

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use reqwest::{redirect::Policy, Client, Url};
use serde::{Deserialize, Serialize};

use super::Provider;

pub(super) const ICON_CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const ICON_CACHE_VERSION: u32 = 1;
pub(super) const MAX_ICON_BYTES: usize = 128 * 1024;
pub(super) const MAX_ICON_DATA_URL_LEN: usize = 200 * 1024;
const MAX_ICON_CACHE_FILE_BYTES: u64 = 256 * 1024;
const MAX_ICON_HTML_BYTES: usize = 256 * 1024;
pub(super) const MAX_ICON_HREF_LEN: usize = 2048;
const MAX_ICON_CANDIDATES: usize = 8;
const MAX_REDIRECTS: usize = 2;
const ICON_HTML_TIMEOUT: Duration = Duration::from_secs(4);
const ICON_REQUEST_TIMEOUT: Duration = Duration::from_secs(4);
const ICON_TOTAL_TIMEOUT: Duration = Duration::from_secs(6);

pub(super) const ICON_ALLOWED_MIMES: [&str; 5] = [
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/x-icon",
];

// | 图片安全校验 |

/// 通过魔数识别允许的栅格图片类型；其余（包括 SVG / HTML）一律返回 `None`。
pub(super) fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.len() >= 4 && bytes[0..4] == [0x00, 0x00, 0x01, 0x00] {
        Some("image/x-icon")
    } else {
        None
    }
}

/// 把已校验的图片字节转换为 data URL。
pub(super) fn icon_data_url(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() > MAX_ICON_BYTES {
        return None;
    }
    let mime = sniff_image_mime(bytes)?;
    Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

/// 校验图标 data URL：必须是允许的栅格 MIME、标准 Base64、解码后不超过上限且魔数吻合。
pub(super) fn validate_icon_data_url(data: &str) -> bool {
    if data.is_empty() || data.len() > MAX_ICON_DATA_URL_LEN || !data.is_ascii() {
        return false;
    }
    for mime in ICON_ALLOWED_MIMES {
        let prefix = format!("data:{mime};base64,");
        let Some(rest) = data.strip_prefix(&prefix) else {
            continue;
        };
        if rest.is_empty() || rest.len() > MAX_ICON_BYTES * 4 / 3 + 8 {
            return false;
        }
        let Ok(bytes) = STANDARD.decode(rest) else {
            return false;
        };
        if bytes.is_empty() || bytes.len() > MAX_ICON_BYTES {
            return false;
        }
        return sniff_image_mime(&bytes) == Some(mime);
    }
    false
}

// | 主站图标发现（纯解析部分） |

/// 从 API 地址推导同源 HTTPS 主站根地址（如 `https://littleskin.cn/`）。
fn main_site_origin(api_url: &Url) -> Option<Url> {
    if api_url.scheme() != "https" || api_url.host_str().is_none_or(str::is_empty) {
        return None;
    }
    let origin = api_url.origin().ascii_serialization();
    if origin == "null" {
        return None;
    }
    let text = format!("{origin}/");
    let url = Url::parse(&text).ok()?;
    (url.scheme() == "https" && url.host_str().is_some()).then_some(url)
}

/// 找出所有 `<link ...>` 标签的属性部分（不包含标签名与结尾 `>`）。
fn find_link_tags(html: &str) -> Vec<&str> {
    let bytes = html.as_bytes();
    let mut tags = Vec::new();
    let mut i = 0;
    while i + 5 <= bytes.len() {
        if bytes[i] == b'<'
            && bytes[i + 1..i + 5].eq_ignore_ascii_case(b"link")
        {
            let after = i + 5;
            let boundary = after >= bytes.len()
                || matches!(bytes[after], b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>');
            if boundary {
                let start = after;
                let mut k = start;
                let mut quote: Option<u8> = None;
                while k < bytes.len() {
                    let b = bytes[k];
                    match quote {
                        Some(q) if b == q => quote = None,
                        Some(_) => {}
                        None if b == b'"' || b == b'\'' => quote = Some(b),
                        None if b == b'>' => break,
                        None => {}
                    }
                    k += 1;
                }
                if k < bytes.len() {
                    tags.push(&html[start..k]);
                    i = k + 1;
                    continue;
                }
                break;
            }
        }
        i += 1;
    }
    tags
}

/// 解析标签内的属性键值对；容错单引号、双引号、无引号与大小写差异。
fn parse_attrs(tag: &str) -> Vec<(String, String)> {
    let bytes = tag.as_bytes();
    let mut attrs = Vec::new();
    let mut i = 0;
    loop {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
            && bytes[i] != b'>'
        {
            i += 1;
        }
        if name_start == i {
            i += 1;
            continue;
        }
        let name = String::from_utf8_lossy(&bytes[name_start..i]).to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let value_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = String::from_utf8_lossy(&bytes[value_start..i]).into_owned();
                if i < bytes.len() {
                    i += 1;
                }
            } else {
                let value_start = i;
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && bytes[i] != b'>'
                {
                    i += 1;
                }
                value = String::from_utf8_lossy(&bytes[value_start..i]).into_owned();
            }
        }
        attrs.push((name, value));
    }
    attrs
}

/// 从主站 HTML 中提取候选图标 URL：`rel` 含 `icon` 的优先，其次是
/// `apple-touch-icon`；仅保留与页面同源、HTTPS、无凭据的地址，按文档顺序去重。
pub(super) fn discover_icon_links(html: &str, page_url: &Url) -> Vec<Url> {
    if page_url.scheme() != "https" || page_url.host_str().is_none_or(str::is_empty) {
        return Vec::new();
    }
    let page_origin = page_url.origin().ascii_serialization();
    let mut found: Vec<(u8, usize, Url)> = Vec::new();
    for (order, tag) in find_link_tags(html).into_iter().enumerate() {
        let mut rel = None;
        let mut href = None;
        for (name, value) in parse_attrs(tag) {
            match name.as_str() {
                "rel" => rel = Some(value),
                "href" => href = Some(value),
                _ => {}
            }
        }
        let (Some(rel), Some(href)) = (rel, href) else {
            continue;
        };
        let tokens: Vec<String> = rel
            .split_ascii_whitespace()
            .map(|token| token.to_ascii_lowercase())
            .collect();
        let score = if tokens.iter().any(|token| token == "icon") {
            0u8
        } else if tokens
            .iter()
            .any(|token| token == "apple-touch-icon" || token == "apple-touch-icon-precomposed")
        {
            1u8
        } else {
            continue;
        };
        let href = href.trim();
        if href.is_empty()
            || href.len() > MAX_ICON_HREF_LEN
            || href.chars().any(char::is_control)
        {
            continue;
        }
        let Ok(mut url) = page_url.join(href) else {
            continue;
        };
        if url.scheme() != "https"
            || url.host_str().is_none_or(str::is_empty)
            || url.origin().ascii_serialization() != page_origin
            || !url.username().is_empty()
            || url.password().is_some()
        {
            continue;
        }
        url.set_fragment(None);
        if found.iter().any(|(_, _, existing)| existing == &url) {
            continue;
        }
        found.push((score, order, url));
    }
    found.sort_by_key(|(score, order, _)| (*score, *order));
    found
        .into_iter()
        .take(MAX_ICON_CANDIDATES)
        .map(|(_, _, url)| url)
        .collect()
}

// | 主站图标发现（网络部分） |

/// 尽力从供应商主站发现图标并转为 data URL；任何失败或超时返回 `None`。
pub(super) async fn discover_icon(api_url: &str) -> Option<String> {
    let api_url = Url::parse(api_url).ok()?;
    let origin = main_site_origin(&api_url)?;
    tokio::time::timeout(ICON_TOTAL_TIMEOUT, discover_icon_inner(&origin))
        .await
        .ok()
        .flatten()
}

fn same_origin_redirect_policy(expected_origin: String) -> Policy {
    Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("too many redirects");
        }
        let url = attempt.url();
        if url.scheme() == "https"
            && url.host_str().is_some()
            && url.origin().ascii_serialization() == expected_origin
            && url.username().is_empty()
            && url.password().is_none()
        {
            attempt.follow()
        } else {
            attempt.error("redirect not allowed")
        }
    })
}

async fn discover_icon_inner(origin: &Url) -> Option<String> {
    let expected_origin = origin.origin().ascii_serialization();
    let client = super::build_client(
        ICON_HTML_TIMEOUT,
        same_origin_redirect_policy(expected_origin.clone()),
    )
    .ok()?;
    let mut candidates = Vec::new();
    if let Some((html, page_url)) = fetch_main_page(&client, origin).await {
        candidates = discover_icon_links(&html, &page_url);
    }
    if let Ok(fallback) = origin.join("favicon.ico") {
        if fallback.scheme() == "https"
            && fallback.origin().ascii_serialization() == expected_origin
            && !candidates.contains(&fallback)
        {
            candidates.push(fallback);
        }
    }
    for candidate in candidates {
        if let Some(icon) = fetch_icon(&client, &candidate).await {
            return Some(icon);
        }
    }
    None
}

async fn fetch_main_page(client: &Client, url: &Url) -> Option<(String, Url)> {
    let resp = client
        .get(url.as_str())
        .header(
            reqwest::header::ACCEPT,
            "text/html,application/xhtml+xml;q=0.9,*/*;q=0.1",
        )
        .timeout(ICON_HTML_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if let Some(content_type) = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    {
        let content_type = content_type.to_ascii_lowercase();
        if !(content_type.contains("html") || content_type.contains("xml")) {
            return None;
        }
    }
    let final_url = resp.url().clone();
    let bytes = super::read_limited(resp, MAX_ICON_HTML_BYTES, "皮肤站主站页面")
        .await
        .ok()?;
    Some((String::from_utf8_lossy(&bytes).into_owned(), final_url))
}

async fn fetch_icon(client: &Client, url: &Url) -> Option<String> {
    let resp = client
        .get(url.as_str())
        .header(reqwest::header::ACCEPT, "image/*;q=0.9,*/*;q=0.1")
        .timeout(ICON_REQUEST_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if let Some(content_type) = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    {
        let content_type = content_type.to_ascii_lowercase();
        let mime = content_type.split(';').next().unwrap_or("").trim();
        if mime.contains("svg") || mime.starts_with("text/") {
            return None;
        }
        if !mime.is_empty()
            && mime != "application/octet-stream"
            && !mime.starts_with("image/")
        {
            return None;
        }
    }
    if resp
        .content_length()
        .is_some_and(|length| length > MAX_ICON_BYTES as u64)
    {
        return None;
    }
    let bytes = super::read_limited(resp, MAX_ICON_BYTES, "皮肤站图标")
        .await
        .ok()?;
    icon_data_url(&bytes)
}

// | 磁盘缓存边界 |

#[derive(Debug, Clone)]
pub(super) struct CachedIcon {
    pub data_url: String,
    pub fresh: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IconCacheEntry {
    version: u32,
    provider_id: String,
    api_url: String,
    icon: String,
    fetched_at: u64,
}

pub(super) fn icon_cache_path(icons_dir: &Path, id: &str) -> Option<PathBuf> {
    if !super::valid_provider_id(id) {
        return None;
    }
    Some(icons_dir.join(format!("{id}.json")))
}

/// 读取并校验某个供应商的图标缓存；只校验磁盘内容，不判断供应商是否仍存在
/// （调用方只对当前列表中的供应商调用）。
pub(super) fn read_cached_icon(
    icons_dir: &Path,
    provider: &Provider,
    now: u64,
) -> Option<CachedIcon> {
    let path = icon_cache_path(icons_dir, &provider.id)?;
    let metadata = fs::metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_ICON_CACHE_FILE_BYTES {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    if bytes.len() as u64 > MAX_ICON_CACHE_FILE_BYTES {
        return None;
    }
    let entry: IconCacheEntry = serde_json::from_slice(&bytes).ok()?;
    if entry.version != ICON_CACHE_VERSION
        || entry.provider_id != provider.id
        || entry.api_url != provider.api_url
        || !validate_icon_data_url(&entry.icon)
    {
        return None;
    }
    let fresh = now.saturating_sub(entry.fetched_at) <= ICON_CACHE_TTL.as_secs();
    Some(CachedIcon {
        data_url: entry.icon,
        fresh,
    })
}

/// 在调用方持有存储锁且已确认供应商存在后写入图标缓存。
pub(super) fn write_cached_icon(
    icons_dir: &Path,
    id: &str,
    api_url: &str,
    icon: &str,
    fetched_at: u64,
) -> Result<()> {
    if !validate_icon_data_url(icon) {
        bail!("皮肤站图标数据无效");
    }
    let path = icon_cache_path(icons_dir, id).ok_or_else(|| anyhow!("无效的供应商标识"))?;
    let entry = IconCacheEntry {
        version: ICON_CACHE_VERSION,
        provider_id: id.to_owned(),
        api_url: api_url.to_owned(),
        icon: icon.to_owned(),
        fetched_at,
    };
    let bytes = serde_json::to_vec(&entry)?;
    if bytes.len() as u64 > MAX_ICON_CACHE_FILE_BYTES {
        bail!("皮肤站图标缓存过大");
    }
    fs::create_dir_all(icons_dir)?;
    super::atomic_write(&path, &bytes)
}

pub(super) fn remove_cached_icon(icons_dir: &Path, id: &str) {
    let Some(path) = icon_cache_path(icons_dir, id) else {
        return;
    };
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::debug!(provider_id = id, "删除皮肤站图标缓存失败: {error}"),
    }
}
