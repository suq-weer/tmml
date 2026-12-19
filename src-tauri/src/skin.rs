use std::{
    io::Cursor,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::LazyLock,
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose, Engine as _};
use reqwest::Client;
use tokio::fs;

use crate::appfile::dirs;

/// 皮肤 PNG 体积上限（同时用于远程下载、自定义皮肤与本地缓存读取）。
const MAX_SKIN_PNG_BYTES: usize = 512 * 1024;
/// 解码后 base64 字符串长度上限（按 PNG 上限换算）。
const MAX_SKIN_BASE64_CHARS: usize = (MAX_SKIN_PNG_BYTES + 2) / 3 * 4;
/// data URL 整体长度上限。
const MAX_SKIN_DATA_URL_CHARS: usize = MAX_SKIN_BASE64_CHARS + 64;
/// PNG 解码器最多可分配的内存，防止压缩炸弹。
const MAX_PNG_DECODE_BYTES: usize = 1024 * 1024;
/// 合法皮肤解码后的最大像素字节数（64x64 RGBA）。
const MAX_SKIN_PIXEL_BYTES: usize = 64 * 64 * 4;
/// 皮肤 URL 最大长度。
const MAX_SKIN_URL_LEN: usize = 2048;
/// Mojang 会话接口返回的 textures 属性长度上限。
const MAX_TEXTURE_PROPERTY_CHARS: usize = 64 * 1024;
/// 解码后的 textures JSON 长度上限。
const MAX_TEXTURE_JSON_BYTES: usize = 48 * 1024;
/// Mojang API 响应体上限。
const MAX_API_RESPONSE_BYTES: usize = 64 * 1024;
/// 远程皮肤预览的最小请求间隔（全局限流）。
const REMOTE_MIN_INTERVAL: Duration = Duration::from_millis(250);
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const USER_AGENT: &str = "tmml-launcher/0.1";

/// 全局远程皮肤下载限流闸门：串行化并保证两次请求之间至少间隔 `REMOTE_MIN_INTERVAL`。
static REMOTE_RATE_GATE: LazyLock<tokio::sync::Mutex<Option<Instant>>> =
    LazyLock::new(|| tokio::sync::Mutex::new(None));

/// 访问 Mojang 固定接口的客户端：禁用重定向，限制超时。
static API_CLIENT: LazyLock<Client> = LazyLock::new(|| {
    Client::builder()
        .timeout(Duration::from_secs(10))
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(USER_AGENT)
        .build()
        .expect("构建 HTTP 客户端失败")
});

fn http_client() -> &'static Client {
    &API_CLIENT
}

/// 玩家皮肤预览结果（camelCase 序列化给前端）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkinPreview {
    /// 皮肤原图 PNG 的 data URL（`data:image/png;base64,...`），无皮肤时为 `None`。
    #[serde(default)]
    pub skin_url: Option<String>,
    /// 皮肤模型：小写 `"steve"` 或 `"alex"`，无法获取皮肤时为 `None`。
    #[serde(default)]
    pub skin_model: Option<String>,
}

/// 解码并校验后的皮肤像素。
struct DecodedSkin {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// Mojang API：通过玩家名获取玩家的 Mojang UUID。
async fn lookup_mojang_uuid(username: &str) -> Result<Option<String>> {
    let url = format!(
        "https://api.mojang.com/users/profiles/minecraft/{}",
        username
    );
    let resp = http_client()
        .get(&url)
        .send()
        .await
        .context("请求 Mojang 玩家 UUID API 失败")?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND
        || resp.status() == reqwest::StatusCode::NO_CONTENT
    {
        return Ok(None);
    }
    if !resp.status().is_success() {
        bail!("Mojang 玩家 UUID API 返回状态码 {}", resp.status());
    }
    let body = read_response_limited(resp, MAX_API_RESPONSE_BYTES)
        .await
        .context("读取 Mojang UUID 响应失败")?;
    let text = String::from_utf8(body).context("Mojang UUID 响应不是有效的 UTF-8")?;
    let parsed: UuidLookup = serde_json::from_str(&text).context("解析 Mojang UUID 响应失败")?;
    let uuid = normalize_mojang_uuid(&parsed.id)?;
    tracing::info!("正版账号 {} 的 UUID: {}", username, uuid);
    Ok(Some(uuid))
}

/// 通过 Mojang UUID 获取玩家皮肤纹理 URL。
async fn lookup_skin_url(mojang_uuid: &str) -> Result<Option<String>> {
    let url = format!(
        "https://sessionserver.mojang.com/session/minecraft/profile/{}",
        mojang_uuid
    );
    let resp = http_client()
        .get(&url)
        .send()
        .await
        .context("请求 Mojang 会话 API 失败")?;
    if resp.status() == reqwest::StatusCode::NO_CONTENT || resp.status().is_client_error() {
        return Ok(None);
    }
    if !resp.status().is_success() {
        bail!("Mojang 会话 API 返回状态码 {}", resp.status());
    }
    let body = read_response_limited(resp, MAX_API_RESPONSE_BYTES)
        .await
        .context("读取 Mojang 会话响应失败")?;
    let parsed: SessionProfile =
        serde_json::from_slice(&body).context("解析 Mojang 会话响应失败")?;
    for prop in parsed.properties {
        if prop.name != "textures" {
            continue;
        }
        if prop.value.len() > MAX_TEXTURE_PROPERTY_CHARS {
            bail!("Mojang 返回的皮肤纹理属性过大");
        }
        let decoded = general_purpose::STANDARD
            .decode(prop.value.as_bytes())
            .context("解码皮肤纹理 Base64 失败")?;
        if decoded.len() > MAX_TEXTURE_JSON_BYTES {
            bail!("Mojang 返回的皮肤纹理 JSON 过大");
        }
        let textures: TexturePayload =
            serde_json::from_slice(&decoded).context("解析皮肤纹理 JSON 失败")?;
        if let Some(skin) = textures.textures.skin {
            let url = normalize_url(&skin.url);
            if url.is_empty() {
                return Ok(None);
            }
            return Ok(Some(url));
        }
    }
    Ok(None)
}

/// 把 `http://` 纹理地址升级为 HTTPS（Mojang 纹理地址历史上使用 http）。
fn normalize_url(url: &str) -> String {
    let url = url.trim();
    if let Some(rest) = url.strip_prefix("http://") {
        format!("https://{}", rest)
    } else {
        url.to_string()
    }
}

fn normalize_mojang_uuid(id: &str) -> Result<String> {
    let compact: String = id.chars().filter(|c| *c != '-').collect();
    if compact.len() != 32 || !compact.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("Mojang 返回的玩家 UUID 无效");
    }
    Ok(compact.to_ascii_lowercase())
}

/// 玩家名是否符合 Mojang 查询规范（避免把任意字符串拼进 API 路径）。
fn is_valid_mojang_username(username: &str) -> bool {
    (3..=16).contains(&username.len())
        && username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn png_data_url(png_bytes: &[u8]) -> String {
    format!(
        "data:image/png;base64,{}",
        general_purpose::STANDARD.encode(png_bytes)
    )
}

// ---------------------------------------------------------------------------
// PNG 校验与解码
// ---------------------------------------------------------------------------

fn is_valid_skin_dimensions(width: u32, height: u32) -> bool {
    width == 64 && (height == 32 || height == 64)
}

/// 遍历 PNG 数据块：要求完整、首个数据块为 IHDR、包含 IEND，并拒绝 APNG。
fn validate_png_container(bytes: &[u8]) -> Result<()> {
    if bytes.len() < 8 || &bytes[..8] != PNG_SIGNATURE {
        bail!("不是有效的 PNG 图片");
    }
    let mut pos = 8usize;
    let mut first = true;
    let mut saw_iend = false;
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start
            .checked_add(len)
            .ok_or_else(|| anyhow!("PNG 数据块长度溢出"))?;
        let next = data_end
            .checked_add(4)
            .ok_or_else(|| anyhow!("PNG 数据块长度溢出"))?;
        if next > bytes.len() {
            bail!("PNG 数据不完整或数据块长度非法");
        }
        if first {
            if chunk_type != b"IHDR" || len != 13 {
                bail!("PNG 缺少有效的 IHDR 数据块");
            }
            first = false;
        }
        if chunk_type == b"acTL" {
            bail!("不支持 APNG 动画皮肤");
        }
        if chunk_type == b"IEND" {
            saw_iend = true;
            break;
        }
        pos = next;
    }
    if first {
        bail!("PNG 缺少 IHDR 数据块");
    }
    if !saw_iend {
        bail!("PNG 数据不完整（缺少 IEND）");
    }
    Ok(())
}

fn png_ihdr_dims(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((width, height))
}

/// 严格解码皮肤 PNG：限制大小、尺寸（仅 64x32 / 64x64）与解码内存，最终统一输出 RGBA。
fn decode_skin_png(bytes: &[u8]) -> Result<DecodedSkin> {
    if bytes.len() > MAX_SKIN_PNG_BYTES {
        bail!(
            "皮肤 PNG 过大（{} 字节），最大允许 {} 字节",
            bytes.len(),
            MAX_SKIN_PNG_BYTES
        );
    }
    validate_png_container(bytes)?;
    let (ihdr_width, ihdr_height) =
        png_ihdr_dims(bytes).ok_or_else(|| anyhow!("PNG 缺少有效的 IHDR 数据块"))?;
    if !is_valid_skin_dimensions(ihdr_width, ihdr_height) {
        bail!(
            "皮肤尺寸必须为 64x32 或 64x64，当前为 {}x{}",
            ihdr_width,
            ihdr_height
        );
    }

    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::ALPHA | png::Transformations::STRIP_16,
    );
    decoder.set_limits(png::Limits {
        bytes: MAX_PNG_DECODE_BYTES,
    });
    let mut reader = decoder.read_info().context("解析皮肤 PNG 失败")?;
    let (width, height) = {
        let info = reader.info();
        (info.width, info.height)
    };
    if (width, height) != (ihdr_width, ihdr_height) || !is_valid_skin_dimensions(width, height) {
        bail!("皮肤 PNG 头部尺寸不一致或不受支持");
    }
    let buffer_size = reader.output_buffer_size();
    if buffer_size > MAX_SKIN_PIXEL_BYTES + 4096 {
        bail!("皮肤 PNG 解码数据过大");
    }
    let mut buf = vec![0u8; buffer_size];
    let frame = reader.next_frame(&mut buf).context("解码皮肤 PNG 失败")?;
    if frame.width != width || frame.height != height {
        bail!("皮肤 PNG 帧尺寸异常");
    }
    if frame.bit_depth != png::BitDepth::Eight {
        bail!("仅支持 8 位深度的 PNG 皮肤");
    }
    let data_len = frame.buffer_size();
    let data = buf
        .get(..data_len)
        .ok_or_else(|| anyhow!("皮肤 PNG 解码数据不完整"))?;
    let rgba = convert_to_rgba(frame.color_type, data, width as usize, height as usize)?;
    Ok(DecodedSkin {
        width,
        height,
        rgba,
    })
}

fn convert_to_rgba(
    color_type: png::ColorType,
    data: &[u8],
    width: usize,
    height: usize,
) -> Result<Vec<u8>> {
    let pixels = width
        .checked_mul(height)
        .ok_or_else(|| anyhow!("皮肤尺寸溢出"))?;
    let mut out = Vec::with_capacity(pixels * 4);
    match color_type {
        png::ColorType::Rgba => {
            let needed = pixels * 4;
            if data.len() < needed {
                bail!("皮肤 PNG 像素数据不完整");
            }
            out.extend_from_slice(&data[..needed]);
        }
        png::ColorType::Rgb => {
            let needed = pixels * 3;
            if data.len() < needed {
                bail!("皮肤 PNG 像素数据不完整");
            }
            for p in data[..needed].chunks_exact(3) {
                out.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
        }
        png::ColorType::Grayscale => {
            if data.len() < pixels {
                bail!("皮肤 PNG 像素数据不完整");
            }
            for &g in &data[..pixels] {
                out.extend_from_slice(&[g, g, g, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            let needed = pixels * 2;
            if data.len() < needed {
                bail!("皮肤 PNG 像素数据不完整");
            }
            for p in data[..needed].chunks_exact(2) {
                out.extend_from_slice(&[p[0], p[0], p[0], p[1]]);
            }
        }
        png::ColorType::Indexed => bail!("皮肤 PNG 调色板未能展开"),
    }
    Ok(out)
}

/// 根据 64x64 皮肤的未使用区域推断模型（与 skinview-utils 的算法一致）。
/// 64x32 旧格式皮肤固定为 Steve。返回小写 `"steve"` / `"alex"`。
fn infer_skin_model(width: u32, height: u32, rgba: &[u8]) -> &'static str {
    if width != 64 || height != 64 {
        return "steve";
    }
    let width = width as usize;
    // 64x64 皮肤中 slim 手臂才会留空/未使用的 4 个区域 (x, y, w, h)
    const SLIM_UNUSED_AREAS: [(usize, usize, usize, usize); 4] = [
        (50, 16, 2, 4),
        (54, 20, 2, 12),
        (42, 48, 2, 4),
        (46, 52, 2, 12),
    ];

    let has_transparency = |(x0, y0, w, h): (usize, usize, usize, usize)| -> bool {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                if rgba[(y * width + x) * 4 + 3] != 0xff {
                    return true;
                }
            }
        }
        false
    };
    let is_color = |(x0, y0, w, h): (usize, usize, usize, usize), color: [u8; 4]| -> bool {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let i = (y * width + x) * 4;
                if rgba[i] != color[0]
                    || rgba[i + 1] != color[1]
                    || rgba[i + 2] != color[2]
                    || rgba[i + 3] != color[3]
                {
                    return false;
                }
            }
        }
        true
    };

    if SLIM_UNUSED_AREAS.iter().copied().any(&has_transparency) {
        return "alex";
    }
    let all_color = |color: [u8; 4]| {
        SLIM_UNUSED_AREAS
            .iter()
            .copied()
            .all(|area| is_color(area, color))
    };
    if all_color([0, 0, 0, 255]) || all_color([255, 255, 255, 255]) {
        return "alex";
    }
    "steve"
}

/// 从已解码的皮肤中裁出脸部（坐标 8,8 到 15,15），编码为 8x8 RGBA PNG。
fn crop_face_png(skin: &DecodedSkin) -> Result<Vec<u8>> {
    if skin.width < 16 || skin.height < 16 {
        bail!(
            "皮肤尺寸过小（{}x{}），无法裁剪脸部",
            skin.width,
            skin.height
        );
    }
    let width = skin.width as usize;
    let mut face = Vec::with_capacity(8 * 8 * 4);
    for y in 8..16 {
        for x in 8..16 {
            let src = (y * width + x) * 4;
            face.extend_from_slice(&skin.rgba[src..src + 4]);
        }
    }

    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, 8, 8);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().context("创建皮肤头像 PNG 失败")?;
        writer
            .write_image_data(&face)
            .context("编码皮肤头像 PNG 失败")?;
    }
    Ok(out)
}

/// 从皮肤 PNG 字节生成脸部头像（8x8 PNG 的 Base64 data URL）。
/// 会校验皮肤大小、PNG 合法性与 64x32 / 64x64 尺寸限制。
pub fn avatar_from_bytes(bytes: &[u8]) -> Result<String> {
    let skin = decode_skin_png(bytes)?;
    let face = crop_face_png(&skin)?;
    Ok(png_data_url(&face))
}

// ---------------------------------------------------------------------------
// 自定义皮肤（data URL / 纯 base64）
// ---------------------------------------------------------------------------

/// 解码自定义皮肤数据并校验：支持纯 base64 或 `data:image/png;base64,...`。
/// 返回校验通过的原始 PNG 字节；限制输入大小、仅接受 PNG 64x32 / 64x64，
/// 并通过安全解码校验图片完整性与解压上限。
pub fn decode_custom_skin(data: &str) -> Result<Vec<u8>> {
    let data = data.trim();
    if data.is_empty() {
        bail!("自定义皮肤数据不能为空");
    }
    if data.len() > MAX_SKIN_DATA_URL_CHARS {
        bail!(
            "自定义皮肤数据过大（{} 字符），最大允许 {} 字符",
            data.len(),
            MAX_SKIN_DATA_URL_CHARS
        );
    }
    let payload = if let Some(rest) = data.strip_prefix("data:") {
        let Some((meta, payload)) = rest.split_once(',') else {
            bail!("皮肤 data URL 格式无效");
        };
        if !meta.eq_ignore_ascii_case("image/png;base64") {
            bail!("自定义皮肤仅支持 PNG data URL（data:image/png;base64,...）");
        }
        payload.trim()
    } else {
        data
    };
    if payload.is_empty() {
        bail!("自定义皮肤数据不能为空");
    }
    if payload.len() > MAX_SKIN_BASE64_CHARS {
        bail!(
            "自定义皮肤 Base64 数据过大（{} 字符），最大允许 {} 字符",
            payload.len(),
            MAX_SKIN_BASE64_CHARS
        );
    }
    let bytes = general_purpose::STANDARD
        .decode(payload.as_bytes())
        .context("解码自定义皮肤 Base64 失败")?;
    // 校验 PNG 结构、尺寸与可完整解码性。
    decode_skin_png(&bytes)?;
    Ok(bytes)
}

// ---------------------------------------------------------------------------
// 远程皮肤下载（防 SSRF / 私有网读取 / 重定向）
// ---------------------------------------------------------------------------

async fn read_response_limited(mut resp: reqwest::Response, max: usize) -> Result<Vec<u8>> {
    if let Some(len) = resp.content_length() {
        if len > max as u64 {
            bail!("响应数据过大（{} 字节），最大允许 {} 字节", len, max);
        }
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.context("读取响应数据失败")? {
        let new_len = out
            .len()
            .checked_add(chunk.len())
            .ok_or_else(|| anyhow!("响应数据过大"))?;
        if new_len > max {
            bail!("响应数据过大，最大允许 {} 字节", max);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ipv4(v4),
        IpAddr::V6(v6) => is_public_ipv6(v6),
    }
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _d] = ip.octets();
    // 0.0.0.0/8、10.0.0.0/8、127.0.0.0/8、224.0.0.0/4 及 240.0.0.0/4（含广播地址）
    if a == 0 || a == 10 || a == 127 || a >= 224 {
        return false;
    }
    // 100.64.0.0/10（运营商级 NAT）
    if a == 100 && (b & 0b1100_0000) == 64 {
        return false;
    }
    // 169.254.0.0/16（链路本地）
    if a == 169 && b == 254 {
        return false;
    }
    // 172.16.0.0/12（私有）
    if a == 172 && (b & 0b1111_0000) == 16 {
        return false;
    }
    // 192.0.0.0/24（协议分配）、192.0.2.0/24（文档）
    if a == 192 && b == 0 && (c == 0 || c == 2) {
        return false;
    }
    // 192.88.99.0/24（6to4 中继）
    if a == 192 && b == 88 && c == 99 {
        return false;
    }
    // 192.168.0.0/16（私有）
    if a == 192 && b == 168 {
        return false;
    }
    // 198.18.0.0/15（基准测试）
    if a == 198 && (b == 18 || b == 19) {
        return false;
    }
    // 198.51.100.0/24（文档）
    if a == 198 && b == 51 && c == 100 {
        return false;
    }
    // 203.0.113.0/24（文档）
    if a == 203 && b == 0 && c == 113 {
        return false;
    }
    true
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    let seg = ip.segments();
    // 仅允许全球单播 2000::/3；排除 ::、::1、IPv4 映射/兼容地址、fc00::/7、
    // fe80::/10、ff00::/8 等所有特殊地址。
    if (seg[0] & 0xe000) != 0x2000 {
        return false;
    }
    if seg[0] == 0x2001 {
        // 2001:0000::/32 Teredo、2001:0002::/48 基准测试、
        // 2001:0010::/28 与 2001:0020::/28 ORCHID、2001:0db8::/32 文档
        if seg[1] == 0x0000
            || seg[1] == 0x0002
            || (seg[1] & 0xfff0) == 0x0010
            || (seg[1] & 0xfff0) == 0x0020
            || seg[1] == 0x0db8
        {
            return false;
        }
    }
    // 2002::/16（6to4）可能内嵌私有 IPv4，保守拒绝。
    if seg[0] == 0x2002 {
        return false;
    }
    true
}

/// 静态校验远程皮肤地址：仅 HTTPS、默认端口 443、无用户信息、主机名为公网域名
/// （拒绝 IP 字面量与本地主机名）。真正的 DNS 解析与公网 IP 校验在下载前完成。
fn validate_https_url(raw: &str) -> Result<reqwest::Url> {
    let raw = raw.trim();
    if raw.is_empty() {
        bail!("皮肤地址不能为空");
    }
    if raw.len() > MAX_SKIN_URL_LEN {
        bail!("皮肤地址过长");
    }
    let url = reqwest::Url::parse(raw).context("皮肤地址格式无效")?;
    if url.scheme() != "https" {
        bail!("仅支持 HTTPS 皮肤地址");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("皮肤地址不能包含用户信息");
    }
    if let Some(port) = url.port() {
        if port != 443 {
            bail!("皮肤地址仅允许使用 HTTPS 默认端口");
        }
    }
    let host = url
        .host_str()
        .ok_or_else(|| anyhow!("皮肤地址缺少主机名"))?;
    let unbracketed = host.trim_start_matches('[').trim_end_matches(']');
    if unbracketed.parse::<IpAddr>().is_ok() {
        bail!("皮肤地址不允许直接使用 IP 地址");
    }
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty() || lower.len() > 253 {
        bail!("皮肤地址主机名无效");
    }
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower.ends_with(".localdomain")
        || lower.ends_with(".home.arpa")
    {
        bail!("皮肤地址不允许使用本地主机名");
    }
    if lower
        .split('.')
        .any(|label| label.is_empty() || label.len() > 63)
    {
        bail!("皮肤地址主机名无效");
    }
    Ok(url)
}

async fn acquire_remote_slot() {
    let mut guard = REMOTE_RATE_GATE.lock().await;
    if let Some(last) = *guard {
        let now = Instant::now();
        let next = last + REMOTE_MIN_INTERVAL;
        if next > now {
            tokio::time::sleep(next - now).await;
        }
    }
    *guard = Some(Instant::now());
}

/// 安全下载并校验皮肤 PNG：
/// 仅 HTTPS → 限流 → DNS 解析并拒绝任何私有/环回/链路本地等非公网地址 →
/// 将已校验的公网地址固定到客户端（防 DNS 重绑定）→ 禁止重定向 →
/// 超时 + 响应体大小上限 → PNG 完整解码校验（64x32 / 64x64）。
async fn download_remote_png(raw_url: &str, rate_limited: bool) -> Result<Vec<u8>> {
    let url = validate_https_url(raw_url)?;
    if rate_limited {
        acquire_remote_slot().await;
    }
    let host = url
        .host_str()
        .ok_or_else(|| anyhow!("皮肤地址缺少主机名"))?
        .to_string();
    let port = url.port_or_known_default().unwrap_or(443);
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .with_context(|| format!("解析皮肤地址域名失败：{}", host))?
        .collect();
    if addrs.is_empty() {
        bail!("皮肤地址域名没有解析到可用地址");
    }
    if addrs.iter().any(|addr| !is_public_ip(addr.ip())) {
        bail!("皮肤地址不允许指向私有、环回或本地网络地址");
    }

    let client = Client::builder()
        .timeout(Duration::from_secs(15))
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(USER_AGENT)
        .resolve_to_addrs(&host, &addrs)
        .build()
        .context("构建皮肤下载客户端失败")?;
    let resp = client.get(url).send().await.context("下载皮肤图片失败")?;
    if resp.status().is_redirection() {
        bail!("皮肤地址不允许重定向");
    }
    if !resp.status().is_success() {
        bail!("皮肤图片下载失败：状态码 {}", resp.status().as_u16());
    }
    let bytes = read_response_limited(resp, MAX_SKIN_PNG_BYTES).await?;
    // 校验 PNG 魔数、PNG 结构、尺寸与完整解码。
    decode_skin_png(&bytes)?;
    Ok(bytes)
}

/// 预览远程皮肤 URL：下载、校验后返回 PNG 的 Base64 data URL。
/// 仅接受公网 HTTPS 地址；禁止重定向与私网访问；全局限流；大小限制 512 KiB；
/// 必须是可完整解码的 64x32 / 64x64 PNG。
pub async fn preview_remote(url: &str) -> Result<String> {
    let bytes = download_remote_png(url, true).await?;
    Ok(png_data_url(&bytes))
}

// ---------------------------------------------------------------------------
// 正版（Mojang）皮肤查询与缓存
// ---------------------------------------------------------------------------

struct OfflineSkin {
    bytes: Vec<u8>,
    model: &'static str,
}

async fn cache_skin_bytes(uuid: &str, skin_url: &str) -> Result<Vec<u8>> {
    let cache_dir = dirs::config()?.join(".cache").join("skins");
    fs::create_dir_all(&cache_dir).await?;
    let skin_path = cache_dir.join(format!("{}.png", uuid));

    if let Ok(meta) = fs::metadata(&skin_path).await {
        if meta.is_file() && meta.len() <= MAX_SKIN_PNG_BYTES as u64 {
            if let Ok(bytes) = fs::read(&skin_path).await {
                if decode_skin_png(&bytes).is_ok() {
                    return Ok(bytes);
                }
            }
        }
    }

    let bytes = download_remote_png(skin_url, false).await?;
    fs::write(&skin_path, &bytes).await?;
    tracing::debug!(path = ?skin_path, "已缓存玩家皮肤");
    Ok(bytes)
}

async fn fetch_offline_skin(username: &str) -> Result<Option<OfflineSkin>> {
    if !is_valid_mojang_username(username) {
        tracing::debug!(username, "玩家名不符合 Mojang 规范，跳过皮肤查询");
        return Ok(None);
    }
    let Some(uuid) = lookup_mojang_uuid(username).await? else {
        tracing::debug!(username, "玩家不存在于 Mojang");
        return Ok(None);
    };
    let Some(skin_url) = lookup_skin_url(&uuid).await? else {
        tracing::debug!(uuid, "玩家没有自定义皮肤");
        return Ok(None);
    };

    let bytes = cache_skin_bytes(&uuid, &skin_url).await?;
    let skin = decode_skin_png(&bytes)?;
    let model = infer_skin_model(skin.width, skin.height, &skin.rgba);
    Ok(Some(OfflineSkin { bytes, model }))
}

/// 预览离线档案的正版皮肤：查询 Mojang 皮肤并返回皮肤原图 data URL 与模型。
/// 玩家不存在、没有皮肤或网络失败时返回空的 `SkinPreview`（不打断前端输入）。
pub async fn preview_offline(username: &str) -> Result<SkinPreview> {
    let username = username.trim();
    match fetch_offline_skin(username).await {
        Ok(Some(skin)) => Ok(SkinPreview {
            skin_url: Some(png_data_url(&skin.bytes)),
            skin_model: Some(skin.model.to_string()),
        }),
        Ok(None) => Ok(SkinPreview::default()),
        Err(err) => {
            tracing::debug!(username, error = %err, "获取正版皮肤预览失败，回退默认皮肤");
            Ok(SkinPreview::default())
        }
    }
}

/// 获取玩家皮肤的脸部头像（8x8 PNG 的 Base64 data URL）。
/// 玩家不存在于 Mojang、没有自定义皮肤时返回 None。
/// 皮肤原图会按 Mojang UUID 缓存到本地缓存文件夹。
pub async fn get_profile_avatar(username: &str) -> Result<Option<String>> {
    let username = username.trim();
    let Some(skin) = fetch_offline_skin(username).await? else {
        return Ok(None);
    };
    Ok(Some(avatar_from_bytes(&skin.bytes)?))
}

#[derive(serde::Deserialize)]
struct UuidLookup {
    id: String,
}

#[derive(serde::Deserialize)]
struct SessionProfile {
    #[serde(default)]
    properties: Vec<SessionProperty>,
}

#[derive(serde::Deserialize)]
struct SessionProperty {
    name: String,
    value: String,
}

#[derive(serde::Deserialize)]
struct TexturePayload {
    #[serde(default)]
    textures: TextureSet,
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
struct TextureSet {
    #[serde(default)]
    skin: Option<TextureEntry>,
}

#[derive(serde::Deserialize)]
struct TextureEntry {
    url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_test_png(width: u32, height: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(color);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(data).unwrap();
        }
        out
    }

    fn solid_rgba(width: u32, height: u32, color: [u8; 4]) -> (Vec<u8>, Vec<u8>) {
        let pixels = (width * height) as usize;
        let mut data = Vec::with_capacity(pixels * 4);
        for _ in 0..pixels {
            data.extend_from_slice(&color);
        }
        let png = encode_test_png(width, height, png::ColorType::Rgba, &data);
        (png, data)
    }

    fn test_data_url(png: &[u8]) -> String {
        format!(
            "data:image/png;base64,{}",
            general_purpose::STANDARD.encode(png)
        )
    }

    fn decode_png_rgba(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(
            png::Transformations::EXPAND
                | png::Transformations::ALPHA
                | png::Transformations::STRIP_16,
        );
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        buf.truncate(info.buffer_size());
        (info.width, info.height, buf)
    }

    fn set_rgba_pixel(rgba: &mut [u8], width: usize, x: usize, y: usize, color: [u8; 4]) {
        let i = (y * width + x) * 4;
        rgba[i..i + 4].copy_from_slice(&color);
    }

    #[test]
    fn preview_struct_serializes_camel_case() {
        let preview = SkinPreview {
            skin_url: Some("data:image/png;base64,AA==".into()),
            skin_model: Some("alex".into()),
        };
        let json = serde_json::to_value(&preview).unwrap();
        assert_eq!(json["skinUrl"], "data:image/png;base64,AA==");
        assert_eq!(json["skinModel"], "alex");
        assert!(json.get("skin_url").is_none());
        assert!(json.get("skin_model").is_none());
        let decoded: SkinPreview = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, preview);

        let empty = serde_json::to_value(SkinPreview::default()).unwrap();
        assert!(empty["skinUrl"].is_null());
        assert!(empty["skinModel"].is_null());
    }

    #[test]
    fn decode_custom_skin_accepts_raw_base64_and_data_url() {
        let (png, _) = solid_rgba(64, 64, [10, 20, 30, 255]);
        let raw = general_purpose::STANDARD.encode(&png);
        assert_eq!(decode_custom_skin(&raw).unwrap(), png);
        assert_eq!(decode_custom_skin(&test_data_url(&png)).unwrap(), png);
        assert_eq!(
            decode_custom_skin(&format!("  {}  ", test_data_url(&png))).unwrap(),
            png
        );
        let upper_meta = format!(
            "DATA:IMAGE/PNG;BASE64,{}",
            general_purpose::STANDARD.encode(&png)
        );
        assert!(decode_custom_skin(&upper_meta).is_err());
    }

    #[test]
    fn decode_custom_skin_accepts_old_format_and_rgb_png() {
        let (old_png, _) = solid_rgba(64, 32, [1, 2, 3, 255]);
        assert_eq!(
            decode_custom_skin(&general_purpose::STANDARD.encode(&old_png)).unwrap(),
            old_png
        );

        let rgb_data = vec![7u8; 64 * 64 * 3];
        let rgb_png = encode_test_png(64, 64, png::ColorType::Rgb, &rgb_data);
        assert_eq!(
            decode_custom_skin(&general_purpose::STANDARD.encode(&rgb_png)).unwrap(),
            rgb_png
        );
        let decoded = decode_skin_png(&rgb_png).unwrap();
        assert_eq!(decoded.width, 64);
        assert_eq!(decoded.height, 64);
        assert_eq!(&decoded.rgba[..4], &[7, 7, 7, 255]);
    }

    #[test]
    fn decode_skin_png_supports_palette_and_grayscale() {
        // 调色板 PNG：索引 0 红色、索引 1 绿色
        let mut palette_png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut palette_png, 64, 64);
            encoder.set_color(png::ColorType::Indexed);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_palette(vec![255, 0, 0, 0, 255, 0]);
            let mut writer = encoder.write_header().unwrap();
            let mut indices = vec![0u8; 64 * 64];
            indices[0] = 1;
            writer.write_image_data(&indices).unwrap();
        }
        let decoded = decode_skin_png(&palette_png).unwrap();
        assert_eq!(&decoded.rgba[0..4], &[0, 255, 0, 255]);
        assert_eq!(&decoded.rgba[4..8], &[255, 0, 0, 255]);
        assert_eq!(
            decode_custom_skin(&general_purpose::STANDARD.encode(&palette_png)).unwrap(),
            palette_png
        );

        // 灰度 PNG
        let gray = vec![128u8; 64 * 64];
        let gray_png = encode_test_png(64, 64, png::ColorType::Grayscale, &gray);
        let decoded = decode_skin_png(&gray_png).unwrap();
        assert_eq!(&decoded.rgba[0..4], &[128, 128, 128, 255]);
        assert_eq!(
            decode_custom_skin(&general_purpose::STANDARD.encode(&gray_png)).unwrap(),
            gray_png
        );
    }

    #[test]
    fn decode_custom_skin_rejects_invalid_inputs() {
        // 空数据 / 非法 base64
        assert!(decode_custom_skin("").is_err());
        assert!(decode_custom_skin("   ").is_err());
        assert!(decode_custom_skin("!!!not-base64!!!").is_err());
        // 非 PNG
        assert!(decode_custom_skin(&general_purpose::STANDARD.encode(b"GIF89a not png")).is_err());
        // 非 PNG data URL MIME
        let (png, _) = solid_rgba(64, 64, [10, 20, 30, 255]);
        let jpeg_url = format!(
            "data:image/jpeg;base64,{}",
            general_purpose::STANDARD.encode(&png)
        );
        assert!(decode_custom_skin(&jpeg_url).is_err());
        // 非法 data URL
        let broken = format!(
            "data:image/png;base64{}",
            general_purpose::STANDARD.encode(&png)
        );
        assert!(decode_custom_skin(&broken).is_err());

        // 尺寸不合规
        for (w, h) in [(32, 32), (64, 16), (64, 128), (128, 64), (16, 16)] {
            let (bad_png, _) = solid_rgba(w, h, [1, 2, 3, 255]);
            assert!(
                decode_custom_skin(&general_purpose::STANDARD.encode(&bad_png)).is_err(),
                "应拒绝 {}x{}",
                w,
                h
            );
        }

        // 截断的 PNG
        let truncated = &png[..png.len() / 2];
        assert!(decode_custom_skin(&general_purpose::STANDARD.encode(truncated)).is_err());

        // APNG（插入 acTL 数据块）应被拒绝
        let mut apng = png[..33].to_vec();
        apng.extend_from_slice(&[0, 0, 0, 8]);
        apng.extend_from_slice(b"acTL");
        apng.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0]);
        apng.extend_from_slice(&[0, 0, 0, 0]);
        apng.extend_from_slice(&png[33..]);
        assert!(
            decode_custom_skin(&general_purpose::STANDARD.encode(&apng)).is_err(),
            "应拒绝 APNG 动画皮肤"
        );

        // 超过整体长度上限
        let oversized = "A".repeat(MAX_SKIN_DATA_URL_CHARS + 4);
        assert!(decode_custom_skin(&oversized).is_err());
    }

    #[test]
    fn avatar_from_bytes_extracts_face() {
        let mut data = vec![0u8; 64 * 64 * 4];
        for px in data.chunks_exact_mut(4) {
            px.copy_from_slice(&[255, 0, 0, 255]);
        }
        // 脸部左上角与右下角，以及其他位置
        set_rgba_pixel(&mut data, 64, 8, 8, [1, 2, 3, 255]);
        set_rgba_pixel(&mut data, 64, 15, 15, [4, 5, 6, 128]);
        set_rgba_pixel(&mut data, 64, 7, 8, [9, 9, 9, 255]);
        let png = encode_test_png(64, 64, png::ColorType::Rgba, &data);

        let url = avatar_from_bytes(&png).unwrap();
        let encoded = url
            .strip_prefix("data:image/png;base64,")
            .expect("头像应为 PNG data URL");
        let face_png = general_purpose::STANDARD.decode(encoded).unwrap();
        let (width, height, pixels) = decode_png_rgba(&face_png);
        assert_eq!((width, height), (8, 8));
        assert_eq!(&pixels[0..4], &[1, 2, 3, 255]);
        assert_eq!(
            &pixels[(7 * 8 + 7) * 4..(7 * 8 + 7) * 4 + 4],
            &[4, 5, 6, 128]
        );
        // 脸部区域之外、但紧邻的像素不应出现在头像第一列
        assert_eq!(
            &pixels[(0 * 8 + 1) * 4..(0 * 8 + 1) * 4 + 4],
            &[255, 0, 0, 255]
        );

        // 64x32 旧格式也能裁剪
        let (old_png, _) = solid_rgba(64, 32, [20, 30, 40, 255]);
        let old_url = avatar_from_bytes(&old_png).unwrap();
        assert!(old_url.starts_with("data:image/png;base64,"));
        let old_face = general_purpose::STANDARD
            .decode(old_url.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap();
        let (w, h, _) = decode_png_rgba(&old_face);
        assert_eq!((w, h), (8, 8));
    }

    #[test]
    fn avatar_from_bytes_rejects_invalid() {
        assert!(avatar_from_bytes(b"not a png").is_err());
        let (small_png, _) = solid_rgba(32, 32, [1, 2, 3, 255]);
        assert!(avatar_from_bytes(&small_png).is_err());
        let (png, _) = solid_rgba(64, 64, [1, 2, 3, 255]);
        assert!(avatar_from_bytes(&png[..png.len() - 10]).is_err());
    }

    #[test]
    fn skin_model_inference_matches_slim_layout() {
        // 全不透明且未使用区域不是纯黑/纯白 -> steve
        let (_, mut rgba) = solid_rgba(64, 64, [120, 80, 200, 255]);
        assert_eq!(infer_skin_model(64, 64, &rgba), "steve");

        // 任一未使用区域透明 -> alex
        set_rgba_pixel(&mut rgba, 64, 50, 16, [0, 0, 0, 0]);
        assert_eq!(infer_skin_model(64, 64, &rgba), "alex");

        // 纯白未使用区域 -> alex
        let (_, white) = solid_rgba(64, 64, [255, 255, 255, 255]);
        assert_eq!(infer_skin_model(64, 64, &white), "alex");

        // 纯黑未使用区域 -> alex
        let (_, mut black) = solid_rgba(64, 64, [1, 2, 3, 255]);
        for (x0, y0, w, h) in [
            (50, 16, 2, 4),
            (54, 20, 2, 12),
            (42, 48, 2, 4),
            (46, 52, 2, 12),
        ] {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    set_rgba_pixel(&mut black, 64, x, y, [0, 0, 0, 255]);
                }
            }
        }
        assert_eq!(infer_skin_model(64, 64, &black), "alex");

        // 64x32 旧皮肤固定 steve
        let (_, old) = solid_rgba(64, 32, [0, 0, 0, 0]);
        assert_eq!(infer_skin_model(64, 32, &old), "steve");
    }

    #[test]
    fn ip_public_classification() {
        let public = [
            "8.8.8.8",
            "1.1.1.1",
            "93.184.216.34",
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
        ];
        for ip in public {
            assert!(is_public_ip(ip.parse().unwrap()), "{ip} 应为公网地址");
        }
        let private = [
            "0.0.0.0",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.1.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "fc00::1",
            "fd12:3456:789a::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "2001::1",
            "2002:7f00:1::1",
        ];
        for ip in private {
            assert!(!is_public_ip(ip.parse().unwrap()), "{ip} 不应为公网地址");
        }
    }

    #[test]
    fn validate_https_url_rejects_unsafe_urls() {
        for ok in [
            "https://textures.minecraft.net/texture/abc",
            "https://skins.example.com/a.png?x=1",
            "https://example.com:443/a.png",
            "https://example.com./a.png?ok=1",
        ] {
            assert!(validate_https_url(ok).is_ok(), "{ok} 应被接受");
        }
        let too_long = format!("https://example.com/{}", "a".repeat(MAX_SKIN_URL_LEN));
        for bad in [
            "".to_string(),
            "not a url".to_string(),
            "http://example.com/a.png".to_string(),
            "ftp://example.com/a.png".to_string(),
            "file:///etc/passwd".to_string(),
            "javascript:alert(1)".to_string(),
            "https://localhost/a.png".to_string(),
            "https://foo.localhost/a.png".to_string(),
            "https://printer.local/a.png".to_string(),
            "https://127.0.0.1/a.png".to_string(),
            "https://10.0.0.1/a.png".to_string(),
            "https://[::1]/a.png".to_string(),
            "https://user:pass@example.com/a.png".to_string(),
            "https://example.com:8443/a.png".to_string(),
        ] {
            assert!(validate_https_url(&bad).is_err(), "应拒绝 {bad}");
        }
        assert!(validate_https_url(&too_long).is_err());
    }

    #[tokio::test]
    async fn preview_remote_rejects_unsafe_urls_before_network() {
        for bad in [
            "",
            "http://example.com/skin.png",
            "https://localhost/skin.png",
            "https://127.0.0.1/skin.png",
            "https://[::1]/skin.png",
            "https://user:pass@example.com/skin.png",
            "https://example.com:8443/skin.png",
        ] {
            assert!(
                preview_remote(bad).await.is_err(),
                "preview_remote 应拒绝 {bad}"
            );
        }
    }

    #[tokio::test]
    async fn preview_offline_invalid_username_returns_empty() {
        for bad in [
            "",
            "   ",
            "ab",
            "bad name",
            "这是中文名",
            "aaaaaaaaaaaaaaaaa",
            "../etc/passwd",
            "notch?x=1",
        ] {
            let preview = preview_offline(bad).await.unwrap();
            assert!(preview.skin_url.is_none(), "{bad} 不应返回皮肤");
            assert!(preview.skin_model.is_none(), "{bad} 不应返回模型");
        }
    }

    #[test]
    fn mojang_uuid_normalization() {
        assert_eq!(
            normalize_mojang_uuid("069A79F444E94726A5BEF0907A8A6A46").unwrap(),
            "069a79f444e94726a5bef0907a8a6a46"
        );
        assert_eq!(
            normalize_mojang_uuid("069a79f4-44e9-4726-a5be-f0907a8a6a46").unwrap(),
            "069a79f444e94726a5bef0907a8a6a46"
        );
        assert!(normalize_mojang_uuid("").is_err());
        assert!(normalize_mojang_uuid("../../etc/passwd").is_err());
        assert!(normalize_mojang_uuid("zzzz").is_err());
    }
}
