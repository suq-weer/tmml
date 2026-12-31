//! Modrinth API v2 客户端：搜索、版本查询与依赖递归解析。
//!
//! 公开 API 无需鉴权，但官方要求携带可识别调用方的 `User-Agent`（见
//! <https://docs.modrinth.com/api/operations/searchprojects/>）。所有请求复用
//! [`crate::downloader::sources`] 的 HTTP 客户端与 JSON 解析，避免超时/重试策略漂移。

use std::collections::{HashMap, HashSet, VecDeque};

use anyhow::{Context, Result};
use serde::Deserialize;

use super::{
    ContentDependency, ContentFile, ContentHit, ContentKind, ContentPage, ContentSource,
    ContentVersion, InstallFile, ResourceProjectProfile,
};
use crate::downloader::sources;

const API: &str = "https://api.modrinth.com/v2";

/// Modrinth 要求请求携带可识别调用方的 User-Agent（缺失会被限流/拒绝）
const USER_AGENT: &str = concat!(
    env!("CARGO_PKG_NAME"),
    "/",
    env!("CARGO_PKG_VERSION"),
    " (Minecraft launcher content browser)"
);

fn headers() -> [(&'static str, &'static str); 1] {
    [("User-Agent", USER_AGENT)]
}

/// 百分号编码：仅保留 RFC 3986 的 unreserved 字符
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn normalize_icon(url: Option<String>) -> Option<String> {
    url.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

// | 原始响应结构（仅取用所需字段） |

#[derive(Deserialize, Debug)]
struct SearchResponse {
    #[serde(default)]
    hits: Vec<SearchHit>,
    #[serde(default)]
    offset: u32,
    #[serde(default)]
    limit: u32,
    #[serde(default)]
    total_hits: u64,
}

#[derive(Deserialize, Debug)]
struct SearchHit {
    project_id: String,
    #[serde(default)]
    project_type: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    versions: Vec<String>,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    follows: u64,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    date_modified: String,
    #[serde(default)]
    slug: Option<String>,
}

/// `GET /project/{id}` 的响应（仅取图标字段）
#[derive(Deserialize, Debug)]
struct RawProject {
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    id: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    project_type: String,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    gallery: Vec<RawGallery>,
    #[serde(default)]
    team: Option<String>,
}

#[derive(Deserialize, Debug, Default)]
struct RawGallery {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    raw_url: Option<String>,
    #[serde(default)]
    featured: bool,
    #[serde(default)]
    ordering: u64,
}

#[derive(Deserialize, Debug, Default)]
struct RawTeamMember {
    #[serde(default)]
    user: Option<RawTeamUser>,
}

#[derive(Deserialize, Debug, Default)]
struct RawTeamUser {
    #[serde(default)]
    username: String,
}

#[derive(Deserialize, Debug, Clone)]
struct RawVersion {
    id: String,
    project_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version_number: String,
    #[serde(default)]
    version_type: String,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    loaders: Vec<String>,
    #[serde(default)]
    date_published: String,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    files: Vec<RawFile>,
    #[serde(default)]
    dependencies: Vec<RawDependency>,
}

#[derive(Deserialize, Debug, Clone)]
struct RawFile {
    url: String,
    filename: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    primary: bool,
    #[serde(default)]
    hashes: HashMap<String, String>,
}

#[derive(Deserialize, Debug, Clone)]
struct RawDependency {
    #[serde(default)]
    version_id: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    dependency_type: String,
}

impl RawVersion {
    fn into_content(
        self,
        source: ContentSource,
        project_title: Option<String>,
        icon_url: Option<String>,
    ) -> ContentVersion {
        ContentVersion {
            download_unavailable_reason: None,
            id: self.id,
            project_id: self.project_id,
            name: self.name,
            version_number: self.version_number,
            version_type: self.version_type,
            game_versions: self.game_versions,
            loaders: self.loaders,
            date_published: self.date_published,
            downloads: self.downloads,
            files: self
                .files
                .into_iter()
                .map(|f| ContentFile {
                    url: f.url,
                    filename: f.filename,
                    size: f.size,
                    sha1: f.hashes.get("sha1").cloned(),
                    sha512: f.hashes.get("sha512").cloned(),
                    primary: f.primary,
                })
                .collect(),
            dependencies: self
                .dependencies
                .into_iter()
                .map(|d| ContentDependency {
                    version_id: d.version_id,
                    project_id: d.project_id,
                    file_name: d.file_name,
                    dependency_type: d.dependency_type,
                })
                .collect(),
            project_title,
            icon_url: normalize_icon(icon_url),
            source,
        }
    }
}

// | 查询 |

/// 搜索项目。
///
/// 筛选映射：类型 → `project_type`；游戏版本 → `versions`；加载器 → `categories`
/// （仅对模组/整合包生效）；排序 → `index`；分页 → `offset` / `limit`。
pub async fn search(
    kind: ContentKind,
    query: &str,
    game_version: Option<String>,
    loader: Option<String>,
    sort: Option<String>,
    offset: Option<u32>,
    limit: Option<u32>,
) -> Result<ContentPage> {
    let mut groups: Vec<String> = vec![format!("[\"project_type:{}\"]", kind.project_type())];
    if let Some(version) = non_empty(game_version) {
        groups.push(format!("[\"versions:{version}\"]"));
    }
    if kind.uses_loader() {
        if let Some(loader) = non_empty(loader) {
            groups.push(format!("[\"categories:{loader}\"]"));
        }
    }
    let facets = format!("[{}]", groups.join(","));

    let limit = limit.unwrap_or(20).clamp(1, 100);
    let offset = offset.unwrap_or(0);
    let mut params = vec![
        format!("facets={}", encode(&facets)),
        format!("index={}", encode(sort.as_deref().unwrap_or("relevance"))),
        format!("offset={offset}"),
        format!("limit={limit}"),
    ];
    let keyword = query.trim();
    if !keyword.is_empty() {
        params.push(format!("query={}", encode(keyword)));
    }

    let url = format!("{}/search?{}", API, params.join("&"));
    let resp: SearchResponse = sources::fetch_json(&url, &headers())
        .await
        .with_context(|| "搜索 Modrinth 项目失败")?;

    let hits: Vec<ContentHit> = resp
        .hits
        .into_iter()
        .map(|h| ContentHit {
            slug: h
                .slug
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| h.project_id.clone()),
            id: h.project_id,
            title: h.title,
            description: h.description,
            author: h.author,
            icon_url: normalize_icon(h.icon_url),
            downloads: h.downloads,
            follows: h.follows,
            categories: h.categories,
            game_versions: h.versions,
            date_modified: h.date_modified,
            project_type: h.project_type,
            source: ContentSource::Modrinth,
        })
        .collect();

    let loaded = offset as u64 + hits.len() as u64;
    Ok(ContentPage {
        hits,
        offset: resp.offset,
        limit: resp.limit,
        total_hits: resp.total_hits,
        has_more: loaded < resp.total_hits,
    })
}

/// 列出项目版本（官方按发布时间新→旧返回）
pub async fn list_versions(
    kind: ContentKind,
    project_id: &str,
    game_version: Option<String>,
    loader: Option<String>,
) -> Result<Vec<ContentVersion>> {
    let mut params: Vec<String> = Vec::new();
    if let Some(version) = non_empty(game_version) {
        params.push(format!(
            "game_versions={}",
            encode(&format!("[\"{version}\"]"))
        ));
    }
    if kind.uses_loader() {
        if let Some(loader) = non_empty(loader) {
            params.push(format!("loaders={}", encode(&format!("[\"{loader}\"]"))));
        }
    }

    let base = format!("{}/project/{}/version", API, encode(project_id));
    let url = if params.is_empty() {
        base
    } else {
        format!("{}?{}", base, params.join("&"))
    };

    let raw: Vec<RawVersion> = sources::fetch_json(&url, &headers())
        .await
        .with_context(|| format!("获取项目 {} 的版本列表失败", project_id))?;
    Ok(raw
        .into_iter()
        .map(|v| v.into_content(ContentSource::Modrinth, None, None))
        .collect())
}

/// 某项目的图标地址（`GET /project/{id}` 的 `icon_url`）；项目未设置图标时返回 None
pub async fn project_icon_url(project_id: &str) -> Result<Option<String>> {
    let url = format!("{}/project/{}", API, encode(project_id));
    let raw: RawProject = sources::fetch_json(&url, &headers())
        .await
        .with_context(|| format!("获取项目 {} 信息失败", project_id))?;
    Ok(normalize_icon(raw.icon_url))
}

const LOADER_TAGS: &[&str] = &[
    "fabric",
    "forge",
    "neoforge",
    "quilt",
    "paper",
    "purpur",
    "spigot",
    "bukkit",
    "folia",
    "velocity",
    "waterfall",
    "bungeecord",
    "sponge",
    "liteloader",
    "modloader",
    "rift",
    "datapack",
];

fn project_url(project_type: &str, slug_or_id: &str) -> String {
    let section = match project_type {
        "mod" => "mod",
        "resourcepack" => "resourcepack",
        "shader" => "shader",
        "modpack" => "modpack",
        "plugin" => "plugin",
        "datapack" => "datapack",
        other => other,
    };
    format!("https://modrinth.com/{section}/{slug_or_id}")
}

/// 项目展示资料：作者（团队成员，失败时为调用方回退）、分类标签、预览图与官网地址。
pub async fn project_profile(project_id: &str) -> Result<ResourceProjectProfile> {
    let url = format!("{}/project/{}", API, encode(project_id));
    let raw: RawProject = sources::fetch_json(&url, &headers())
        .await
        .with_context(|| format!("获取项目 {} 信息失败", project_id))?;
    let id = if raw.id.is_empty() {
        project_id.to_string()
    } else {
        raw.id.clone()
    };
    let slug = if raw.slug.trim().is_empty() {
        id.clone()
    } else {
        raw.slug.trim().to_string()
    };
    let mut authors: Vec<String> = Vec::new();
    if let Some(team) = raw.team.as_deref().filter(|t| !t.trim().is_empty()) {
        let team_url = format!("{}/team/{}/members", API, encode(team));
        match sources::fetch_json::<Vec<RawTeamMember>>(&team_url, &headers()).await {
            Ok(members) => {
                for member in members {
                    if let Some(name) = member
                        .user
                        .map(|u| u.username.trim().to_string())
                        .filter(|n| !n.is_empty())
                    {
                        if !authors.iter().any(|existing| existing.eq_ignore_ascii_case(&name)) {
                            authors.push(name);
                        }
                    }
                }
            }
            Err(error) => tracing::warn!("获取 Modrinth 团队 {} 成员失败: {:#}", team, error),
        }
    }
    let mut gallery = raw.gallery;
    gallery.sort_by_key(|g| (!g.featured, g.ordering));
    let preview_url = gallery
        .iter()
        .find_map(|g| non_empty(g.raw_url.clone()).or_else(|| non_empty(g.url.clone())));
    let tags: Vec<String> = raw
        .categories
        .iter()
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty() && !LOADER_TAGS.iter().any(|l| l.eq_ignore_ascii_case(c)))
        .collect();
    Ok(ResourceProjectProfile {
        id,
        slug: slug.clone(),
        title: if raw.title.trim().is_empty() {
            slug.clone()
        } else {
            raw.title.trim().to_string()
        },
        icon_url: normalize_icon(raw.icon_url),
        preview_url,
        authors,
        tags,
        url: project_url(raw.project_type.trim(), &slug),
    })
}

/// 读取单个版本详情
pub async fn get_version(version_id: &str) -> Result<ContentVersion> {
    let url = format!("{}/version/{}", API, encode(version_id));
    let raw: RawVersion = sources::fetch_json(&url, &headers())
        .await
        .with_context(|| format!("获取版本 {} 详情失败", version_id))?;
    Ok(raw.into_content(ContentSource::Modrinth, None, None))
}

/// 某项目在该游戏版本 / 加载器下的最佳版本（优先 release）
async fn latest_matching(
    kind: ContentKind,
    project_id: &str,
    game_version: Option<&str>,
    loader: Option<&str>,
) -> Result<Option<ContentVersion>> {
    let versions = list_versions(
        kind,
        project_id,
        game_version.map(str::to_string),
        loader.map(str::to_string),
    )
    .await?;
    Ok(versions
        .iter()
        .find(|v| v.version_type == "release")
        .or_else(|| versions.first())
        .cloned())
}

/// 依赖队列条目
struct PendingDep {
    version_id: Option<String>,
    project_id: Option<String>,
    /// 该依赖是否为必需（用于前端默认勾选）
    required: bool,
}

fn push_deps(version: &ContentVersion, include_optional: bool, queue: &mut VecDeque<PendingDep>) {
    for dep in &version.dependencies {
        let kind = dep.dependency_type.as_str();
        // incompatible 表示不可共存、embedded 表示已内嵌进主文件，均无需单独下载
        let required = kind == "required";
        let optional = kind == "optional";
        if !required && !(include_optional && optional) {
            continue;
        }
        if dep.version_id.is_none() && dep.project_id.is_none() {
            continue;
        }
        queue.push_back(PendingDep {
            version_id: dep.version_id.clone(),
            project_id: dep.project_id.clone(),
            required,
        });
    }
}

/// 递归解析依赖链（广度优先 + 项目去环），返回除所选版本外的待安装文件清单。
pub async fn resolve_dependencies(
    kind: ContentKind,
    root_version_id: &str,
    game_version: Option<String>,
    loader: Option<String>,
    include_optional: bool,
) -> Result<Vec<InstallFile>> {
    let root = get_version(root_version_id).await?;
    let game = non_empty(game_version);
    let loader = non_empty(loader);

    let mut result: Vec<InstallFile> = Vec::new();
    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(root.project_id.clone());

    let mut queue: VecDeque<PendingDep> = VecDeque::new();
    push_deps(&root, include_optional, &mut queue);

    while let Some(dep) = queue.pop_front() {
        let version = match (dep.version_id.as_deref(), dep.project_id.as_deref()) {
            // 依赖自带 version_id：直接取该版本
            (Some(vid), _) => match get_version(vid).await {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!("解析依赖版本 {} 失败: {:#}", vid, e);
                    continue;
                }
            },
            // 仅有项目 id：用主项目的版本/加载器上下文挑选最佳匹配版本
            (None, Some(pid)) => {
                match latest_matching(kind, pid, game.as_deref(), loader.as_deref()).await {
                    Ok(Some(v)) => v,
                    Ok(None) => {
                        tracing::warn!("项目 {} 没有匹配的依赖版本，已跳过", pid);
                        continue;
                    }
                    Err(e) => {
                        tracing::warn!("查询依赖项目 {} 失败: {:#}", pid, e);
                        continue;
                    }
                }
            }
            (None, None) => continue,
        };

        if !visited.insert(version.project_id.clone()) {
            continue;
        }
        if let Some(file) = InstallFile::from_version(&version, kind, dep.required) {
            result.push(file);
        }
        push_deps(&version, include_optional, &mut queue);
    }

    Ok(result)
}
