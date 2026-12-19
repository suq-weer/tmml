//! authlib-injector 构件的固定版本管理、下载校验与缓存。
//!
//! 皮肤站外置登录必须通过 `-javaagent` 把 authlib-injector 挂进 JVM。这里只接受
//! **固定版本 + 固定 SHA-256** 的官方构件：
//! - 版本/构建号/大小/SHA-256 同时来自 authlib-injector 官方下载 API
//!   (`https://authlib-injector.yushi.moe/artifact/56.json`) 与 GitHub Release
//!   (`v1.2.8` 资产摘要 `sha256:9c7f...7b10`)，两者一致；
//! - 下载只走 HTTPS，重定向也必须是 HTTPS，且响应大小不得超过固定大小；
//! - 下载内容先完整校验（大小、SHA-256、JAR 清单中的 Premain-Class/版本），
//!   再原子写入缓存；校验失败的缓存文件会被删除并重新下载；
//! - 校验失败时绝不把未通过校验的文件交给 Java。

use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::Duration,
};

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

/// 固定的 authlib-injector 版本（build 56）。
pub const AUTHLIB_VERSION: &str = "1.2.8";
/// 固定构建号，与版本一一对应。
pub const AUTHLIB_BUILD_NUMBER: u32 = 56;
/// 固定构件文件名。
pub const AUTHLIB_JAR_NAME: &str = "authlib-injector-1.2.8.jar";
/// 固定构件大小（字节）。
pub const AUTHLIB_SIZE: u64 = 349_681;
/// 固定构件的 SHA-256（官方 API 与 GitHub Release 摘要一致）。
pub const AUTHLIB_SHA256: &str =
    "9c7f4343e6c82034958ffb48c14a2cb0c85928be7283103ce17da00c6d5a7b10";

/// 官方源与 BMCLAPI 镜像（中国大陆推荐）。两者内容都受固定 SHA-256 约束。
pub const AUTHLIB_DOWNLOAD_URLS: &[&str] = &[
    "https://authlib-injector.yushi.moe/artifact/56/authlib-injector-1.2.8.jar",
    "https://bmclapi2.bangbang93.com/mirrors/authlib-injector/artifact/56/authlib-injector-1.2.8.jar",
];

/// 皮肤站元数据 prefetched 的最大长度（服务端响应上限 256 KiB，Base64 后约 350 KiB）。
const MAX_PREFETCHED_B64: usize = 384 * 1024;

/// 保证同一进程内并发启动时只下载一次。
static ENSURE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

/// authlib-injector 缓存目录：`<config>/authlib-injector/`。
pub fn cache_dir() -> Result<PathBuf> {
    Ok(crate::appfile::dirs::config()?.join("authlib-injector"))
}

/// 缓存中的构件路径。
pub fn cached_jar_path() -> Result<PathBuf> {
    Ok(cache_dir()?.join(AUTHLIB_JAR_NAME))
}

/// 返回已经过完整性校验、可交给 JVM 的 authlib-injector 构件路径。
///
/// 优先复用本地缓存；缓存缺失/损坏时按官方源 → BMCLAPI 镜像的顺序下载。
/// 所有下载内容都必须在落盘前通过固定 SHA-256 等校验，失败则不会使用。
pub async fn ensure_available() -> Result<PathBuf> {
    let _guard = ENSURE_LOCK.lock().await;
    let dir = cache_dir()?;
    ensure_in_dir(&dir).await
}

async fn ensure_in_dir(dir: &Path) -> Result<PathBuf> {
    let dest = dir.join(AUTHLIB_JAR_NAME);

    if dest.exists() {
        if cache_is_valid(&dest) {
            tracing::info!(version = AUTHLIB_VERSION, "复用已校验的 authlib-injector 缓存");
            return Ok(dest);
        }
        tracing::warn!(version = AUTHLIB_VERSION, "authlib-injector 缓存校验失败，将重新下载");
        // 损坏/被替换的缓存绝不使用；删除失败也无妨，后续写入会覆盖它。
        let _ = fs::remove_file(&dest);
    }

    fs::create_dir_all(dir).context("创建 authlib-injector 缓存目录失败")?;
    let client = build_download_client()?;

    let mut errors: Vec<String> = Vec::new();
    for url in AUTHLIB_DOWNLOAD_URLS {
        match download_artifact(&client, url).await {
            Ok(bytes) => {
                write_atomic(dir, &dest, &bytes)?;
                tracing::info!(version = AUTHLIB_VERSION, "已完成 authlib-injector 下载与校验");
                return Ok(dest);
            }
            Err(error) => {
                // URL 固定为不含凭据的官方/镜像地址，错误信息可安全记录。
                tracing::warn!(version = AUTHLIB_VERSION, "authlib-injector 下载失败: {:#}", error);
                errors.push(format!("{url}: {error:#}"));
            }
        }
    }

    bail!(
        "无法获取并校验 authlib-injector {}（已尝试官方源与 BMCLAPI 镜像）：\n  - {}",
        AUTHLIB_VERSION,
        errors.join("\n  - ")
    )
}

fn cache_is_valid(path: &Path) -> bool {
    // 拒绝符号链接/目录，只接受普通文件。
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file() || meta.file_type().is_symlink() {
        return false;
    }
    if meta.len() != AUTHLIB_SIZE {
        return false;
    }
    match fs::read(path) {
        Ok(bytes) => verify_artifact(&bytes).is_ok(),
        Err(_) => false,
    }
}

fn build_download_client() -> Result<reqwest::Client> {
    let redirect = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 3 {
            attempt.error("too many redirects")
        } else if attempt.url().scheme() != "https" {
            attempt.error("refusing to follow non-HTTPS redirect")
        } else {
            attempt.follow()
        }
    });
    reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(10))
        .redirect(redirect)
        .user_agent(format!("tmml/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .context("构建 authlib-injector 下载客户端失败")
}

async fn download_artifact(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    if !url.starts_with("https://") {
        bail!("拒绝非 HTTPS 的构件地址");
    }
    let response = client
        .get(url)
        .send()
        .await
        .context("请求 authlib-injector 下载地址失败")?;
    let status = response.status();
    if !status.is_success() {
        bail!("下载地址返回 HTTP {status}");
    }
    if let Some(length) = response.content_length() {
        // 不强制相等：若传输层压缩，Content-Length 可能不是解压后的字节数；
        // 这里只防止超大响应，最终仍由 verify_artifact 校验精确大小与 SHA-256。
        if length > AUTHLIB_SIZE {
            bail!("构件 Content-Length 为 {length}，超过预期大小 {AUTHLIB_SIZE} 字节");
        }
    }

    let mut body: Vec<u8> = Vec::with_capacity(AUTHLIB_SIZE as usize);
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("读取 authlib-injector 下载数据失败")?;
        if body.len() as u64 + chunk.len() as u64 > AUTHLIB_SIZE {
            bail!("下载内容超过预期大小 {AUTHLIB_SIZE} 字节");
        }
        body.extend_from_slice(&chunk);
    }
    verify_artifact(&body)?;
    Ok(body)
}

/// 校验构件字节：大小、固定 SHA-256、JAR 清单均必须匹配。
pub fn verify_artifact(bytes: &[u8]) -> Result<()> {
    if bytes.len() as u64 != AUTHLIB_SIZE {
        bail!(
            "authlib-injector 构件大小不符（实际 {} 字节，预期 {} 字节）",
            bytes.len(),
            AUTHLIB_SIZE
        );
    }
    let actual = hex::encode(Sha256::digest(bytes));
    if actual != AUTHLIB_SHA256 {
        bail!(
            "authlib-injector 构件 SHA-256 校验失败（实际 {}…）",
            &actual[..16]
        );
    }
    validate_jar_structure(bytes)
}

/// 在固定摘要之外再确认这确实是一个可供 `-javaagent` 使用的 authlib-injector JAR。
fn validate_jar_structure(bytes: &[u8]) -> Result<()> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).context("authlib-injector 构件不是有效的 JAR/ZIP")?;
    let mut manifest = String::new();
    archive
        .by_name("META-INF/MANIFEST.MF")
        .context("authlib-injector 构件缺少 META-INF/MANIFEST.MF")?
        .read_to_string(&mut manifest)
        .context("读取 authlib-injector 清单失败")?;
    let manifest = manifest.replace("\r\n", "\n");
    if !manifest.contains("Premain-Class: moe.yushi.authlibinjector.Premain") {
        bail!("authlib-injector 构件清单缺少预期的 Premain-Class");
    }
    if !manifest.contains(&format!("Implementation-Version: {AUTHLIB_VERSION}")) {
        bail!("authlib-injector 构件清单版本与固定版本不一致");
    }
    if !manifest.contains(&format!("Build-Number: {AUTHLIB_BUILD_NUMBER}")) {
        bail!("authlib-injector 构件清单构建号与固定构建号不一致");
    }
    // 确认 Premain 类真实存在于包内，而不是只有清单声明。
    archive
        .by_name("moe/yushi/authlibinjector/Premain.class")
        .context("authlib-injector 构件缺少 Premain 类")?;
    Ok(())
}

fn write_atomic(dir: &Path, dest: &Path, bytes: &[u8]) -> Result<()> {
    fs::create_dir_all(dir).context("创建 authlib-injector 缓存目录失败")?;
    let mut temp = tempfile::NamedTempFile::new_in(dir).context("创建临时缓存文件失败")?;
    temp.write_all(bytes).context("写入 authlib-injector 缓存失败")?;
    temp.as_file().sync_all().context("同步 authlib-injector 缓存失败")?;
    temp.persist(dest)
        .map_err(|error| error.error)
        .context("保存 authlib-injector 缓存失败")?;
    Ok(())
}

/// 校验皮肤站 API 地址并返回可用于 javaagent 的规范化形式。
///
/// 只接受 HTTPS；拒绝内嵌凭据（userinfo）、查询参数、片段、空白/控制字符。
/// 这样即使日志里出现 javaagent 参数，也不会泄露端点中的秘密。
pub fn validate_ygg_api_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("皮肤站档案缺少验证服务器地址，请重新登录或联系皮肤站");
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("皮肤站验证服务器地址包含非法字符");
    }
    let url = reqwest::Url::parse(trimmed).context("皮肤站验证服务器地址无效")?;
    if url.scheme() != "https" {
        bail!("皮肤站验证服务器地址必须使用 HTTPS");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("皮肤站验证服务器地址不允许包含凭据");
    }
    if url.query().is_some() || url.fragment().is_some() {
        bail!("皮肤站验证服务器地址不允许包含查询参数或片段");
    }
    if url.host_str().is_none() {
        bail!("皮肤站验证服务器地址缺少主机名");
    }
    Ok(url.to_string())
}

/// 生成 `-javaagent:<jar>=<api root>` 参数；调用前会再次校验 API 地址。
pub fn javaagent_arg(jar: &Path, api_url: &str) -> Result<String> {
    let api_url = validate_ygg_api_url(api_url)?;
    let jar_text = jar.to_string_lossy();
    if jar_text.is_empty() || jar_text.contains('=') || jar_text.chars().any(char::is_control) {
        // `-javaagent:jarpath[=options]` 以第一个 '=' 分隔，路径含 '=' 会导致参数错位。
        bail!("authlib-injector 缓存路径包含不支持的字符，请调整配置目录");
    }
    Ok(format!("-javaagent:{jar_text}={api_url}"))
}

/// 校验 `auth_yggdrasil::prefetch_metadata` 的输出：必须是可解码的 Base64，
/// 解码后是 JSON 对象。返回给 `-Dauthlibinjector.yggdrasil.prefetched=` 使用。
pub fn validate_prefetched_metadata(prefetched: &str) -> Result<()> {
    if prefetched.is_empty() || prefetched.len() > MAX_PREFETCHED_B64 {
        bail!("皮肤站元数据长度异常，已拒绝启动");
    }
    if prefetched.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("皮肤站元数据包含非法字符，已拒绝启动");
    }
    let decoded = STANDARD
        .decode(prefetched)
        .context("皮肤站元数据不是有效的 Base64，已拒绝启动")?;
    let value: serde_json::Value =
        serde_json::from_slice(&decoded).context("皮肤站元数据不是有效的 JSON，已拒绝启动")?;
    if !value.is_object() {
        bail!("皮肤站元数据不是 JSON 对象，已拒绝启动");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_jar(manifest: &str, include_premain: bool) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            writer.start_file("META-INF/MANIFEST.MF", options).unwrap();
            writer.write_all(manifest.as_bytes()).unwrap();
            if include_premain {
                writer
                    .start_file("moe/yushi/authlibinjector/Premain.class", options)
                    .unwrap();
                writer.write_all(b"fake-class").unwrap();
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    const VALID_MANIFEST: &str = "Manifest-Version: 1.0\r\nImplementation-Version: 1.2.8\r\nBuild-Number: 56\r\nPremain-Class: moe.yushi.authlibinjector.Premain\r\n";

    #[test]
    fn rejects_wrong_size_and_digest() {
        let err = verify_artifact(b"not a jar").unwrap_err().to_string();
        assert!(err.contains("大小不符"), "{err}");

        // 大小凑够但摘要不对：必须在结构检查前因 SHA-256 失败
        let bytes = vec![0u8; AUTHLIB_SIZE as usize];
        let err = verify_artifact(&bytes).unwrap_err().to_string();
        assert!(err.contains("SHA-256"), "{err}");
    }

    #[test]
    fn validates_jar_manifest_structure() {
        let ok = synthetic_jar(VALID_MANIFEST, true);
        validate_jar_structure(&ok).expect("合法清单应通过");

        let bad_version = synthetic_jar(
            &VALID_MANIFEST.replace("Implementation-Version: 1.2.8", "Implementation-Version: 1.2.7"),
            true,
        );
        let err = validate_jar_structure(&bad_version).unwrap_err().to_string();
        assert!(err.contains("版本"), "{err}");

        let bad_build = synthetic_jar(&VALID_MANIFEST.replace("Build-Number: 56", "Build-Number: 55"), true);
        let err = validate_jar_structure(&bad_build).unwrap_err().to_string();
        assert!(err.contains("构建号"), "{err}");

        let no_premain_class = synthetic_jar(VALID_MANIFEST, false);
        let err = validate_jar_structure(&no_premain_class).unwrap_err().to_string();
        assert!(err.contains("Premain"), "{err}");

        let not_zip = b"plain bytes";
        assert!(validate_jar_structure(not_zip).is_err());
    }

    #[test]
    fn pinned_download_urls_are_https_and_versioned() {
        assert!(AUTHLIB_DOWNLOAD_URLS.len() >= 2);
        for url in AUTHLIB_DOWNLOAD_URLS {
            assert!(url.starts_with("https://"), "{url}");
            assert!(url.contains("/artifact/56/"), "{url}");
            assert!(url.ends_with(AUTHLIB_JAR_NAME), "{url}");
            assert!(!url.contains('@'), "{url}");
            assert!(!url.contains('?'), "{url}");
        }
    }

    #[test]
    fn cache_validation_rejects_corrupt_and_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(AUTHLIB_JAR_NAME);
        assert!(!cache_is_valid(&path));

        fs::write(&path, b"corrupt-cache").unwrap();
        assert!(!cache_is_valid(&path));

        // 内容长度刚好但并非官方摘要
        fs::write(&path, vec![0u8; AUTHLIB_SIZE as usize]).unwrap();
        assert!(!cache_is_valid(&path));

        #[cfg(unix)]
        {
            let target = dir.path().join("target.bin");
            fs::write(&target, b"anything").unwrap();
            let link = dir.path().join("link.jar");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(!cache_is_valid(&link), "符号链接不得作为缓存使用");
        }
    }

    #[test]
    fn validates_ygg_api_url_and_rejects_secrets() {
        assert_eq!(
            validate_ygg_api_url("https://littleskin.cn/api/yggdrasil/").unwrap(),
            "https://littleskin.cn/api/yggdrasil/"
        );
        assert_eq!(
            validate_ygg_api_url("  https://skin.example/api/yggdrasil  ").unwrap(),
            "https://skin.example/api/yggdrasil"
        );
        assert!(validate_ygg_api_url("http://littleskin.cn/api/yggdrasil/").is_err());
        assert!(validate_ygg_api_url("https://user:pass@littleskin.cn/api/yggdrasil/").is_err());
        assert!(validate_ygg_api_url("https://user@littleskin.cn/api/yggdrasil/").is_err());
        assert!(validate_ygg_api_url("https://littleskin.cn/api/yggdrasil/?token=abc").is_err());
        assert!(validate_ygg_api_url("https://littleskin.cn/api/yggdrasil/#frag").is_err());
        assert!(validate_ygg_api_url("https://littleskin.cn/api/yggdrasil/ bad").is_err());
        assert!(validate_ygg_api_url("").is_err());
        assert!(validate_ygg_api_url("not a url").is_err());
    }

    #[test]
    fn builds_javaagent_argument_safely() {
        let jar = Path::new("/home/user/.config/tmml/authlib-injector/authlib-injector-1.2.8.jar");
        let arg = javaagent_arg(jar, "https://littleskin.cn/api/yggdrasil/").unwrap();
        assert_eq!(
            arg,
            "-javaagent:/home/user/.config/tmml/authlib-injector/authlib-injector-1.2.8.jar=https://littleskin.cn/api/yggdrasil/"
        );
        assert!(javaagent_arg(jar, "http://littleskin.cn/api/yggdrasil/").is_err());
        assert!(javaagent_arg(Path::new("/tmp/bad=path/authlib.jar"), "https://littleskin.cn/api/yggdrasil/").is_err());
    }

    #[test]
    fn validates_prefetched_metadata() {
        let raw = br#"{"skinDomains":["127.0.0.1"],"meta":{"serverName":"Demo"},"signaturePublickey":"-----BEGIN PUBLIC KEY-----\nMIIB\n-----END PUBLIC KEY-----\n"}"#;
        let encoded = STANDARD.encode(raw);
        validate_prefetched_metadata(&encoded).expect("合法元数据应通过");

        assert!(validate_prefetched_metadata("").is_err());
        assert!(validate_prefetched_metadata("not base64 !!").is_err());
        // 非 JSON 对象的 Base64
        assert!(validate_prefetched_metadata(&STANDARD.encode(b"[]")).is_err());
        assert!(validate_prefetched_metadata(&STANDARD.encode(b"not json")).is_err());
        // 带换行的 Base64 不被接受（authlib-injector 的 prefetched 也做了 removeNewLines，但我们直接拒绝异常形态）
        let multiline = format!("{}\n{}", &encoded[..10], &encoded[10..]);
        assert!(validate_prefetched_metadata(&multiline).is_err());
        let too_long = "A".repeat(MAX_PREFETCHED_B64 + 4);
        assert!(validate_prefetched_metadata(&too_long).is_err());
    }
}
