//! Per-ecosystem routing and origin-scoped credentials. No secrets are serialized.
use super::core::{self, PhaseProgress};
use crate::config::{DownloadSources, MainConfig, Source, SourceConfig};
use anyhow::{anyhow, bail, Context, Result};
use serde::de::DeserializeOwned;
use std::{path::Path, sync::atomic::AtomicBool};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ecosystem {
    Minecraft,
    Fabric,
    Neoforge,
    Modrinth,
    Curseforge,
}

pub async fn snapshot() -> DownloadSources {
    MainConfig::get().await.download_sources
}

fn classify(url: &reqwest::Url) -> Option<Ecosystem> {
    // Nonstandard ports are not official origins, even if the hostname matches.
    if url.port().is_some() || url.scheme() != "https" {
        return None;
    }
    match url.host_str()? {
        "piston-meta.mojang.com"
        | "piston-data.mojang.com"
        | "launchermeta.mojang.com"
        | "launcher.mojang.com"
        | "resources.download.minecraft.net"
        | "libraries.minecraft.net" => Some(Ecosystem::Minecraft),
        "meta.fabricmc.net" | "maven.fabricmc.net" => Some(Ecosystem::Fabric),
        "maven.neoforged.net" => Some(Ecosystem::Neoforge),
        "api.modrinth.com" | "cdn.modrinth.com" => Some(Ecosystem::Modrinth),
        "api.curseforge.com" | "edge.forgecdn.net" | "mediafilez.forgecdn.net" => {
            Some(Ecosystem::Curseforge)
        }
        _ => None,
    }
}

fn entry(config: &DownloadSources, ecosystem: Ecosystem) -> &SourceConfig {
    match ecosystem {
        Ecosystem::Minecraft => &config.minecraft,
        Ecosystem::Fabric => &config.fabric,
        Ecosystem::Neoforge => &config.neoforge,
        Ecosystem::Modrinth => &config.modrinth,
        Ecosystem::Curseforge => &config.curseforge,
    }
}

pub fn route_url(raw: &str, ecosystem: Ecosystem, source: &SourceConfig) -> Result<String> {
    let url = reqwest::Url::parse(raw)?;
    if classify(&url) != Some(ecosystem) || source.source == Source::Official {
        return Ok(raw.to_string());
    }
    let host = url.host_str().unwrap_or_default();
    if host == "mediafilez.forgecdn.net" {
        return Ok(raw.to_string());
    }
    let base = match source.source {
        Source::Official => return Ok(raw.to_string()),
        Source::Bmclapi
            if matches!(
                ecosystem,
                Ecosystem::Minecraft | Ecosystem::Fabric | Ecosystem::Neoforge
            ) =>
        {
            "https://bmclapi2.bangbang93.com"
        }
        Source::Mcim if matches!(ecosystem, Ecosystem::Modrinth | Ecosystem::Curseforge) => {
            "https://mod.mcimirror.top"
        }
        Source::Custom => source
            .custom_base_url
            .as_deref()
            .ok_or_else(|| anyhow!("自定义来源需要 URL"))?,
        _ => bail!("该下载来源不支持此生态"),
    };
    let base = crate::config::normalize_source_url(base)?;
    let path = match host {
        "meta.fabricmc.net" => format!("/fabric-meta{}", url.path()),
        "maven.fabricmc.net" | "libraries.minecraft.net" => format!("/maven{}", url.path()),
        "maven.neoforged.net" => {
            let Some(path) = url.path().strip_prefix("/releases/") else {
                return Ok(raw.to_string());
            };
            format!("/maven/{path}")
        }
        "resources.download.minecraft.net" => format!("/assets{}", url.path()),
        "api.modrinth.com" => format!("/modrinth{}", url.path()),
        "api.curseforge.com" => format!("/curseforge{}", url.path()),
        _ => url.path().to_string(),
    };
    let mut routed = reqwest::Url::parse(&format!("{base}{path}"))?;
    routed.set_query(url.query());
    Ok(routed.to_string())
}

pub async fn candidates(url: &str) -> Result<Vec<String>> {
    let parsed = reqwest::Url::parse(url)?;
    anyhow::ensure!(
        matches!(parsed.scheme(), "http" | "https")
            && parsed.username().is_empty()
            && parsed.password().is_none(),
        "下载 URL 必须是无凭据的 http(s)"
    );
    let Some(ecosystem) = classify(&parsed) else {
        return Ok(vec![url.to_string()]);
    };
    let config = snapshot().await;
    let source = entry(&config, ecosystem);
    candidate_urls(url, source, ecosystem, curseforge_key().is_some())
}
fn candidate_urls(
    url: &str,
    source: &SourceConfig,
    ecosystem: Ecosystem,
    has_key: bool,
) -> Result<Vec<String>> {
    let parsed = reqwest::Url::parse(url)?;
    let routed = route_url(url, ecosystem, source)?;
    let mut result = vec![routed.clone()];
    if routed != url && source.fallback_to_official && (!is_cf_api(&parsed) || has_key) {
        result.push(url.to_string());
    }
    Ok(result)
}

fn is_cf_api(url: &reqwest::Url) -> bool {
    url.scheme() == "https" && url.host_str() == Some("api.curseforge.com") && url.port().is_none()
}
fn curseforge_key() -> Option<String> {
    std::env::var("TMML_CURSEFORGE_API_KEY")
        .ok()
        .filter(|s| !s.trim().is_empty())
}
fn request_headers(
    url: &str,
    headers: &[(&str, &str)],
    key: Option<String>,
) -> Result<Vec<(String, String)>> {
    // Never trust caller-supplied API keys to survive routing to another origin.
    let mut result: Vec<_> = headers
        .iter()
        .filter(|(name, _)| {
            !name.eq_ignore_ascii_case("x-api-key")
                && !name.eq_ignore_ascii_case("authorization")
                && !name.eq_ignore_ascii_case("proxy-authorization")
                && !name.eq_ignore_ascii_case("user-agent")
        })
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    if is_cf_api(&reqwest::Url::parse(url)?) {
        result.push(("x-api-key".into(), key.ok_or_else(|| anyhow!("CurseForge 官方 API 不可用：请设置环境变量 TMML_CURSEFORGE_API_KEY，或选择 MCIM 镜像"))?));
    }
    Ok(result)
}

fn configured_reason(source: &SourceConfig, is_cf: bool, has_key: bool) -> Option<String> {
    if source.source == Source::Custom
        && source
            .custom_base_url
            .as_deref()
            .is_none_or(|raw| crate::config::normalize_source_url(raw).is_err())
    {
        Some("自定义来源需要有效的 http(s) URL".into())
    } else if is_cf && source.source == Source::Official && !has_key {
        Some("CurseForge 官方 API 需要环境变量 TMML_CURSEFORGE_API_KEY；也可选择 MCIM 镜像（无需密钥）".into())
    } else {
        None
    }
}
pub async fn curseforge_unavailable_reason() -> Option<String> {
    configured_reason(
        &snapshot().await.curseforge,
        true,
        curseforge_key().is_some(),
    )
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceCapability {
    pub ecosystem: &'static str,
    pub source: Source,
    pub available: bool,
    pub reason: Option<String>,
}
pub async fn capabilities() -> Vec<SourceCapability> {
    let config = snapshot().await;
    [
        ("minecraft", &config.minecraft),
        ("fabric", &config.fabric),
        ("neoforge", &config.neoforge),
        ("modrinth", &config.modrinth),
        ("curseforge", &config.curseforge),
    ]
    .into_iter()
    .map(|(ecosystem, source)| {
        let reason = configured_reason(
            source,
            ecosystem == "curseforge",
            curseforge_key().is_some(),
        );
        SourceCapability {
            ecosystem,
            source: source.source,
            available: reason.is_none(),
            reason,
        }
    })
    .collect()
}

async fn fetch<T>(
    url: &str,
    headers: &[(&str, &str)],
    decode: impl Fn(&[u8]) -> Result<T>,
) -> Result<T> {
    let candidates = candidates(url).await?;
    fetch_candidates(candidates, headers, decode).await
}
async fn fetch_candidates<T>(
    candidates: Vec<String>,
    headers: &[(&str, &str)],
    decode: impl Fn(&[u8]) -> Result<T>,
) -> Result<T> {
    let mut last = anyhow!("没有可用下载来源");
    for candidate in candidates {
        let owned = request_headers(&candidate, headers, curseforge_key())?;
        let refs: Vec<_> = owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        match core::fetch_bytes_with_headers(&candidate, &refs)
            .await
            .and_then(|bytes| decode(&bytes))
        {
            Ok(value) => return Ok(value),
            Err(err) => last = err,
        }
    }
    Err(last)
}
/// Fetch an already-selected catalog candidate without routing it again.
pub async fn fetch_bytes_direct(url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>> {
    let owned = request_headers(url, headers, curseforge_key())?;
    let refs: Vec<_> = owned
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    core::fetch_bytes_with_headers(url, &refs).await
}
pub async fn fetch_bytes(url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>> {
    fetch(url, headers, |bytes| Ok(bytes.to_vec())).await
}
pub async fn fetch_json<T: DeserializeOwned>(url: &str, headers: &[(&str, &str)]) -> Result<T> {
    fetch(url, headers, |bytes| {
        serde_json::from_slice(bytes).context("来源 JSON 解析失败")
    })
    .await
}

pub async fn download_to_file(
    url: &str,
    dest: &Path,
    expected_sha1: Option<&str>,
    progress: Option<&PhaseProgress>,
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    let candidates = candidates(url).await?;
    download_candidates(candidates, dest, expected_sha1, progress, cancel).await
}
async fn download_candidates(
    candidates: Vec<String>,
    dest: &Path,
    expected_sha1: Option<&str>,
    progress: Option<&PhaseProgress>,
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    let mut last = anyhow!("没有可用下载来源");
    for (index, candidate) in candidates.into_iter().enumerate() {
        if core::is_cancelled(cancel) {
            let _ = tokio::fs::remove_file(core::part_path(dest)).await;
            bail!("下载已取消");
        }
        if index > 0 || expected_sha1.is_none() {
            let _ = tokio::fs::remove_file(core::part_path(dest)).await;
        }
        let owned = request_headers(&candidate, &[], curseforge_key())?;
        let refs: Vec<_> = owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        match core::download_to_file_with_headers(
            &candidate,
            dest,
            expected_sha1,
            &refs,
            progress,
            cancel,
        )
        .await
        {
            Ok(()) => return Ok(()),
            Err(err) => {
                if core::is_cancelled(cancel) {
                    let _ = tokio::fs::remove_file(core::part_path(dest)).await;
                    return Err(err);
                }
                last = err;
            }
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source(source: Source) -> SourceConfig {
        SourceConfig {
            source,
            custom_base_url: None,
            fallback_to_official: true,
        }
    }
    #[test]
    fn explicit_hosts_and_paths_only() {
        let bm = source(Source::Bmclapi);
        assert_eq!(
            route_url("https://meta.fabricmc.net/v2/a", Ecosystem::Fabric, &bm).unwrap(),
            "https://bmclapi2.bangbang93.com/fabric-meta/v2/a"
        );
        assert_eq!(
            route_url(
                "https://maven.neoforged.net/releases/net/a",
                Ecosystem::Neoforge,
                &bm
            )
            .unwrap(),
            "https://bmclapi2.bangbang93.com/maven/net/a"
        );
        for url in [
            "https://meta.fabricmc.net.evil.test/v2",
            "https://meta.fabricmc.net:8443/v2",
            "http://meta.fabricmc.net/v2",
        ] {
            assert_eq!(route_url(url, Ecosystem::Fabric, &bm).unwrap(), url);
        }
        assert_eq!(
            route_url(
                "https://mediafilez.forgecdn.net/a",
                Ecosystem::Curseforge,
                &source(Source::Mcim)
            )
            .unwrap(),
            "https://mediafilez.forgecdn.net/a"
        );
    }
    #[test]
    fn fallback_switch_and_missing_key() {
        let url = "https://api.curseforge.com/v1/mods";
        let mut selected = source(Source::Mcim);
        assert_eq!(
            candidate_urls(url, &selected, Ecosystem::Curseforge, false)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            candidate_urls(url, &selected, Ecosystem::Curseforge, true)
                .unwrap()
                .len(),
            2
        );
        selected.fallback_to_official = false;
        assert_eq!(
            candidate_urls(url, &selected, Ecosystem::Curseforge, true)
                .unwrap()
                .len(),
            1
        );
        assert!(configured_reason(&source(Source::Official), true, false).is_some());
        assert!(configured_reason(&source(Source::Mcim), true, false).is_none());
        assert!(configured_reason(&source(Source::Custom), true, false).is_some());
    }
    async fn mock(body: &'static str) -> (String, tokio::task::JoinHandle<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/test", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut data = vec![0; 8192];
            let n = stream.read(&mut data).await.unwrap();
            let request = String::from_utf8_lossy(&data[..n]).to_string();
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            request
        });
        (url, handle)
    }
    #[tokio::test]
    async fn invalid_json_falls_back_without_outer_retries() {
        let (bad, bad_server) = mock("not JSON").await;
        let (good, good_server) = mock("{\"ok\":true}").await;
        let value: serde_json::Value = fetch_candidates(vec![bad, good], &[], |bytes| {
            Ok(serde_json::from_slice(bytes)?)
        })
        .await
        .unwrap();
        assert_eq!(value["ok"], true);
        bad_server.await.unwrap();
        good_server.await.unwrap();
    }
    #[tokio::test]
    async fn unverified_stale_part_is_not_resumed_and_cancel_stops() {
        let dir = std::env::temp_dir().join(format!("tmml-sources-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let dest = dir.join("data");
        tokio::fs::write(core::part_path(&dest), b"stale")
            .await
            .unwrap();
        let (url, server) = mock("fresh").await;
        download_candidates(vec![url], &dest, None, None, None)
            .await
            .unwrap();
        assert_eq!(tokio::fs::read(&dest).await.unwrap(), b"fresh");
        assert!(!server
            .await
            .unwrap()
            .to_ascii_lowercase()
            .contains("range:"));
        tokio::fs::write(core::part_path(&dest), b"partial")
            .await
            .unwrap();
        let cancel = AtomicBool::new(true);
        assert!(download_candidates(
            vec!["http://127.0.0.1:1".into()],
            &dest,
            None,
            None,
            Some(&cancel)
        )
        .await
        .is_err());
        assert!(!core::part_path(&dest).exists());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }
    #[test]
    fn credentials_never_cross_origins() {
        let headers = [("x-api-key", "caller-secret"), ("Authorization", "secret")];
        assert!(request_headers(
            "https://mod.mcimirror.top/curseforge/v1",
            &headers,
            Some("env-secret".into())
        )
        .unwrap()
        .is_empty());
        assert!(request_headers(
            "https://api.curseforge.com.evil.test/v1",
            &headers,
            Some("env-secret".into())
        )
        .unwrap()
        .is_empty());
        assert!(request_headers("https://api.curseforge.com/v1", &headers, None).is_err());
        let official = request_headers(
            "https://api.curseforge.com/v1",
            &headers,
            Some("env-secret".into()),
        )
        .unwrap();
        assert_eq!(official, vec![("x-api-key".into(), "env-secret".into())]);
    }
}
