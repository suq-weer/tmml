//! 各供应商的下载地址解析。
//!
//! 三类策略：
//! - JSON API 型（Temurin / Zulu / Liberica）：请求官方接口，从返回结构里取下载地址；
//! - GitHub Releases 型（Semeru / Dragonwell / Kona）：取 release 后按关键字匹配挑选资产，
//!   不硬编码文件名，以容忍各仓库的命名差异；
//! - URL 模板型（Microsoft）：按官方文档给出的地址模板直接拼接。
//!
//! 所有网络请求共用 `downloader::core::HTTP_CLIENT`；GitHub API 额外附带 User-Agent。

use std::fmt::Debug;

use anyhow::{anyhow, bail, Context, Result};
use serde::de::DeserializeOwned;

use crate::downloader::core::HTTP_CLIENT;

use super::platform::{JdkArch, JdkOs};
use super::{JdkArchiveKind, JdkPackage, JdkVendor};

/// 供应商/附属文件标记：命中即剔除（校验和、元数据、签名、SBOM）
const AUX_MARKERS: &[&str] = &[
    ".sha256.txt",
    ".sha1.txt",
    ".sha512.txt",
    ".json",
    ".sig",
    ".pom",
    ".asc",
    "-sbom",
];

// | 网络 |

async fn get_json<T: DeserializeOwned + Debug>(url: &str) -> Result<T> {
    let response = HTTP_CLIENT
        .get(url)
        .send()
        .await
        .with_context(|| format!("请求失败: {}", url))?;
    if !response.status().is_success() {
        bail!("HTTP {} {}", response.status(), url);
    }
    let text = response.text().await?;
    serde_json::from_str::<T>(&text).with_context(|| format!("解析响应失败: {}", url))
}

/// GitHub API 必须携带 User-Agent，否则返回 403
async fn github_get_json<T: DeserializeOwned + Debug>(url: &str) -> Result<T> {
    let response = HTTP_CLIENT
        .get(url)
        .header(reqwest::header::USER_AGENT, "tmml-launcher")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .with_context(|| format!("请求失败: {}", url))?;
    if !response.status().is_success() {
        bail!("HTTP {} {}", response.status(), url);
    }
    let text = response.text().await?;
    serde_json::from_str::<T>(&text).with_context(|| format!("解析响应失败: {}", url))
}

// | 通用工具 |

/// 从下载地址中提取文件名（去掉 query/hash）
fn file_name_of(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("jdk-archive")
        .to_string()
}

/// 版本号排序键：把 `21.0.12.1+1` 解析为 `[21, 0, 12, 1]`
fn version_key(raw: &str) -> Vec<u64> {
    raw.split('+')
        .next()
        .unwrap_or(raw)
        .split(['.', '-', '_'])
        .filter_map(|s| s.trim().parse::<u64>().ok())
        .collect()
}

/// 组装最终结果（归档类型由平台决定）
fn build(
    url: String,
    version_label: String,
    os: JdkOs,
    sha1: Option<String>,
) -> JdkPackage {
    JdkPackage {
        file_name: file_name_of(&url),
        url,
        version_label,
        archive: os.archive_kind(),
        sha1,
    }
}

// | 入口 |

/// 解析指定供应商 / 主版本 / 平台的可下载包
pub async fn resolve_package(
    vendor: JdkVendor,
    major: u32,
    os: JdkOs,
    arch: JdkArch,
) -> Result<JdkPackage> {
    match vendor {
        JdkVendor::Temurin => resolve_temurin(major, os, arch).await,
        JdkVendor::Zulu => resolve_zulu(major, os, arch).await,
        JdkVendor::Liberica => resolve_liberica(major, os, arch).await,
        JdkVendor::Microsoft => resolve_microsoft(major, os, arch),
        JdkVendor::Semeru => {
            resolve_github(&format!("ibmruntimes/semeru{major}-binaries"), os, arch).await
        }
        JdkVendor::Dragonwell => {
            resolve_github(&format!("dragonwell-project/dragonwell{major}"), os, arch).await
        }
        JdkVendor::Kona => resolve_github(&format!("Tencent/TencentKona-{major}"), os, arch).await,
    }
    .with_context(|| {
        format!(
            "{} 未找到 Java {} 的 {} {} 可用下载",
            vendor.label(),
            major,
            os.token(),
            arch.token()
        )
    })
}

// | Eclipse Temurin（Adoptium API） |

#[derive(serde::Deserialize, Debug)]
struct AdoptiumAsset {
    binary: AdoptiumBinary,
    #[serde(default)]
    version: Option<AdoptiumVersion>,
}

#[derive(serde::Deserialize, Debug)]
struct AdoptiumBinary {
    package: AdoptiumPackage,
}

#[derive(serde::Deserialize, Debug)]
struct AdoptiumPackage {
    link: String,
}

#[derive(serde::Deserialize, Debug)]
struct AdoptiumVersion {
    #[serde(default)]
    semver: Option<String>,
}

async fn resolve_temurin(major: u32, os: JdkOs, arch: JdkArch) -> Result<JdkPackage> {
    let url = format!(
        "https://api.adoptium.net/v3/assets/latest/{}/hotspot?os={}&architecture={}&image_type=jdk",
        major,
        os.token(),
        arch.token()
    );
    let assets: Vec<AdoptiumAsset> = get_json(&url).await?;
    let asset = assets
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("Adoptium 未返回匹配的构建"))?;
    let label = asset
        .version
        .and_then(|v| v.semver)
        .unwrap_or_else(|| format!("Java {major}"));
    Ok(build(asset.binary.package.link, label, os, None))
}

// | Azul Zulu（Metadata API） |

#[derive(serde::Deserialize, Clone, Debug)]
struct ZuluPackage {
    download_url: String,
    #[serde(default)]
    latest: Option<bool>,
    #[serde(default)]
    java_version: Option<Vec<u64>>,
}

async fn resolve_zulu(major: u32, os: JdkOs, arch: JdkArch) -> Result<JdkPackage> {
    let url = format!(
        "https://api.azul.com/metadata/v1/zulu/packages/?java_version={}&os={}&arch={}&java_package_type=jdk&release_status=ga&availability_types=CA&page=1&page_size=100",
        major,
        os.token(),
        arch.azul_token()
    );
    let list: Vec<ZuluPackage> = get_json(&url).await?;
    let picked = pick_zulu(&list, os).ok_or_else(|| anyhow!("Zulu 未返回匹配的归档"))?;
    let label = picked
        .java_version
        .as_ref()
        .map(|parts| {
            parts
                .iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(".")
        })
        .unwrap_or_else(|| format!("Java {major}"));
    Ok(build(picked.download_url.clone(), label, os, None))
}

/// 档案类型需与平台一致，且 Linux 侧优先 glibc（排除 musl），并优先 latest
fn pick_zulu(list: &[ZuluPackage], os: JdkOs) -> Option<ZuluPackage> {
    let suffix = os.archive_suffix();
    let mut best: Option<&ZuluPackage> = None;
    for pkg in list {
        let name = file_name_of(&pkg.download_url).to_ascii_lowercase();
        if !name.ends_with(suffix) {
            continue;
        }
        if os == JdkOs::Linux && name.contains("musl") {
            continue;
        }
        match best {
            None => best = Some(pkg),
            Some(current) => {
                let better = pkg.latest == Some(true) && current.latest != Some(true);
                if better {
                    best = Some(pkg);
                }
            }
        }
    }
    best.cloned()
}

// | BellSoft Liberica（Product Discovery API） |

#[derive(serde::Deserialize, Debug)]
struct LibericaRelease {
    #[serde(rename = "downloadUrl")]
    download_url: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    sha1: Option<String>,
    #[serde(rename = "latestInFeatureVersion", default)]
    latest_in_feature_version: Option<bool>,
}

async fn resolve_liberica(major: u32, os: JdkOs, arch: JdkArch) -> Result<JdkPackage> {
    let package_type = match os.archive_kind() {
        JdkArchiveKind::Zip => "zip",
        JdkArchiveKind::TarGz => "tar.gz",
    };
    let url = format!(
        "https://api.bell-sw.com/v1/liberica/releases?version-feature={}&bitness=64&os={}&arch={}&package-type={}&bundle-type=jdk",
        major,
        os.token(),
        arch.liberica_token(),
        package_type
    );
    let list: Vec<LibericaRelease> = get_json(&url).await?;
    // 返回顺序不保证，且同一 feature 下可能同时有 psu / cspu 两条标记为最新，取版本号最大者
    let latest: Vec<&LibericaRelease> = list
        .iter()
        .filter(|r| r.latest_in_feature_version == Some(true))
        .collect();
    let pool: Vec<&LibericaRelease> = if latest.is_empty() {
        list.iter().collect()
    } else {
        latest
    };
    let picked = pool
        .into_iter()
        .max_by(|a, b| {
            version_key(a.version.as_deref().unwrap_or(""))
                .cmp(&version_key(b.version.as_deref().unwrap_or("")))
        })
        .ok_or_else(|| anyhow!("Liberica 未返回匹配的版本"))?;
    let label = picked
        .version
        .clone()
        .unwrap_or_else(|| format!("Java {major}"));
    Ok(build(
        picked.download_url.clone(),
        label,
        os,
        picked.sha1.clone(),
    ))
}

// | Microsoft Build of OpenJDK（URL 模板） |

fn resolve_microsoft(major: u32, os: JdkOs, arch: JdkArch) -> Result<JdkPackage> {
    if major < 11 {
        bail!("Microsoft Build of OpenJDK 不提供 Java {major}，最低为 Java 11");
    }
    let extension = match os.archive_kind() {
        JdkArchiveKind::Zip => "zip",
        JdkArchiveKind::TarGz => "tar.gz",
    };
    let url = format!(
        "https://aka.ms/download-jdk/microsoft-jdk-{major}-{}-{}.{extension}",
        os.token(),
        arch.token()
    );
    Ok(build(url, format!("Microsoft JDK {major}"), os, None))
}

// | GitHub Releases 型（Semeru / Dragonwell / Kona） |

#[derive(serde::Deserialize, Debug)]
struct GitHubRelease {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(serde::Deserialize, Clone, Debug)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

async fn fetch_latest_release(repo: &str) -> Result<GitHubRelease> {
    let latest_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    match github_get_json::<GitHubRelease>(&latest_url).await {
        Ok(release) => Ok(release),
        Err(e) => {
            // 仓库可能没有 "latest"（例如最新一条是预发布），退回列出最近若干条
            tracing::warn!("获取 {} 的 latest release 失败（{}），改为列出 releases", repo, e);
            let list_url = format!("https://api.github.com/repos/{repo}/releases?per_page=10");
            let list: Vec<GitHubRelease> = github_get_json(&list_url).await?;
            list.into_iter()
                .find(|r| !r.draft && !r.prerelease && !r.assets.is_empty())
                .ok_or_else(|| anyhow!("{repo} 没有可用的正式发布"))
        }
    }
}

async fn resolve_github(repo: &str, os: JdkOs, arch: JdkArch) -> Result<JdkPackage> {
    let release = fetch_latest_release(repo).await?;
    let asset = pick_github_asset(&release, os, arch).ok_or_else(|| {
        let names: Vec<String> = release
            .assets
            .iter()
            .map(|a| a.name.clone())
            .take(8)
            .collect();
        anyhow!(
            "{} 的发布 {} 中没有匹配当前平台的归档（可用资产示例：{}）",
            repo,
            release.tag_name,
            names.join(", ")
        )
    })?;
    Ok(build(
        asset.browser_download_url.clone(),
        release.tag_name.clone(),
        os,
        None,
    ))
}

/// 资产挑选：先按归档扩展名与附属文件过滤，再打分（架构/平台/IP 类型），
/// 得分最高者胜出；若只有一个候选则直接采用（部分仓库的文件名不含平台 token）。
fn pick_github_asset(
    release: &GitHubRelease,
    os: JdkOs,
    arch: JdkArch,
) -> Option<GitHubAsset> {
    let suffix = os.archive_suffix();
    let mut scored: Vec<(&GitHubAsset, i32)> = Vec::new();
    for asset in &release.assets {
        let name = asset.name.to_ascii_lowercase();
        if !name.ends_with(suffix) {
            continue;
        }
        if AUX_MARKERS.iter().any(|marker| name.contains(marker)) || name.contains("source") {
            continue;
        }
        let mut score = 0i32;
        if arch.file_keywords().iter().any(|key| name.contains(key)) {
            score += 4;
        }
        if name.contains(os.token()) {
            score += 4;
        }
        if name.contains("jre") {
            score -= 2;
        } else if name.contains("jdk") {
            score += 2;
        }
        if name.contains("alpine") || name.contains("musl") {
            score -= 6;
        }
        if name.contains("debug") || name.contains("symbol") {
            score -= 6;
        }
        scored.push((asset, score));
    }

    if scored.is_empty() {
        return None;
    }
    if scored.len() == 1 {
        return Some(scored[0].0.clone());
    }
    let best = scored
        .iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.name.len().cmp(&a.0.name.len())))?;
    if best.1 <= 0 {
        return None;
    }
    Some(best.0.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(names: &[&str]) -> GitHubRelease {
        GitHubRelease {
            tag_name: "jdk-test".to_string(),
            prerelease: false,
            draft: false,
            assets: names
                .iter()
                .map(|n| GitHubAsset {
                    name: n.to_string(),
                    browser_download_url: format!("https://example.com/{n}"),
                })
                .collect(),
        }
    }

    #[test]
    fn file_name_extraction() {
        assert_eq!(
            file_name_of("https://x/y/BellSoft-jdk21.tar.gz?token=1"),
            "BellSoft-jdk21.tar.gz"
        );
        assert_eq!(file_name_of("https://x/"), "jdk-archive");
    }

    #[test]
    fn version_key_orders_numerically() {
        assert!(version_key("21.0.12.1+1") > version_key("21.0.2+5"));
        assert_eq!(version_key("8u392"), Vec::<u64>::new());
    }

    #[test]
    fn picks_semeru_windows_jdk_over_debug_image() {
        let r = release(&[
            "ibm-semeru-open-debugimage_x64_windows_21.0.12.10.zip",
            "ibm-semeru-open-jdk_x64_windows_21.0.12.10.zip",
            "ibm-semeru-open-jdk_x64_windows_21.0.12.10.zip.sha256.txt",
        ]);
        let picked = pick_github_asset(&r, JdkOs::Windows, JdkArch::X64).unwrap();
        assert_eq!(picked.name, "ibm-semeru-open-jdk_x64_windows_21.0.12.10.zip");
    }

    #[test]
    fn picks_glibc_over_alpine_on_linux() {
        let r = release(&[
            "Alibaba_Dragonwell_Extended_21_x64_alpine-linux.tar.gz",
            "Alibaba_Dragonwell_Extended_21_x64_linux.tar.gz",
            "Alibaba_Dragonwell_Extended_21_x64_linux.tar.gz.json",
        ]);
        let picked = pick_github_asset(&r, JdkOs::Linux, JdkArch::X64).unwrap();
        assert!(picked.name.ends_with("_x64_linux.tar.gz"));
    }

    #[test]
    fn single_candidate_without_platform_token_is_accepted() {
        let r = release(&["TencentKona-21.0.15.b1.tar.gz"]);
        let picked = pick_github_asset(&r, JdkOs::Linux, JdkArch::X64).unwrap();
        assert_eq!(picked.name, "TencentKona-21.0.15.b1.tar.gz");
    }

    #[test]
    fn ambiguous_candidates_without_platform_hints_are_rejected() {
        let r = release(&["kona-a.tar.gz", "kona-b.tar.gz"]);
        assert!(pick_github_asset(&r, JdkOs::Linux, JdkArch::X64).is_none());
    }

    #[test]
    fn zulu_prefers_latest_and_glibc() {
        let list = vec![
            ZuluPackage {
                download_url: "https://cdn.azul.com/zulu/bin/zulu21-x-linux.x86_64.rpm".into(),
                latest: Some(true),
                java_version: Some(vec![21, 0, 12, 1]),
            },
            ZuluPackage {
                download_url: "https://cdn.azul.com/zulu/bin/zulu21-x-linux_musl_x64.tar.gz".into(),
                latest: Some(true),
                java_version: Some(vec![21, 0, 12, 1]),
            },
            ZuluPackage {
                download_url: "https://cdn.azul.com/zulu/bin/zulu21-x-linux_x64.tar.gz".into(),
                latest: Some(true),
                java_version: Some(vec![21, 0, 12, 1]),
            },
        ];
        let picked = pick_zulu(&list, JdkOs::Linux).unwrap();
        assert!(picked.download_url.ends_with("linux_x64.tar.gz"));
    }

    #[test]
    fn microsoft_rejects_java_8() {
        assert!(resolve_microsoft(8, JdkOs::Windows, JdkArch::X64).is_err());
    }

    #[test]
    fn microsoft_builds_platform_specific_url() {
        let win = resolve_microsoft(21, JdkOs::Windows, JdkArch::X64).unwrap();
        assert_eq!(
            win.url,
            "https://aka.ms/download-jdk/microsoft-jdk-21-windows-x64.zip"
        );
        assert_eq!(win.file_name, "microsoft-jdk-21-windows-x64.zip");
        assert_eq!(win.archive, JdkArchiveKind::Zip);

        let linux = resolve_microsoft(21, JdkOs::Linux, JdkArch::Aarch64).unwrap();
        assert_eq!(
            linux.url,
            "https://aka.ms/download-jdk/microsoft-jdk-21-linux-aarch64.tar.gz"
        );
        assert_eq!(linux.archive, JdkArchiveKind::TarGz);
    }
}
