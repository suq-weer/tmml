//! CurseForge Minecraft content API. URLs stay canonical; source routing and keys
//! belong to downloader::sources. Never guess a CDN URL when distribution is disabled.
use std::collections::{HashMap, VecDeque};

use anyhow::{bail, Context, Result};
use serde::Deserialize;

use super::{
    ContentDependency, ContentFile, ContentHit, ContentKind, ContentPage, ContentSource,
    ContentVersion, InstallFile, ResourceProjectProfile,
};
use crate::downloader::sources;

const API: &str = "https://api.curseforge.com/v1";

#[derive(Deserialize)]
struct Response<T> {
    data: T,
    #[serde(default)]
    pagination: Option<Pagination>,
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    #[serde(default)]
    index: u32,
    #[serde(default)]
    page_size: u32,
    #[serde(default)]
    result_count: u32,
    #[serde(default)]
    total_count: u64,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Project {
    id: u64,
    class_id: Option<u32>,
    name: String,
    slug: String,
    summary: String,
    authors: Vec<Named>,
    logo: Option<Logo>,
    download_count: f64,
    categories: Vec<Named>,
    date_modified: String,
    #[serde(default)]
    screenshots: Vec<Screenshot>,
    // Latest files are only a subset, not a claim of all compatible game versions.
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Named {
    name: String,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Logo {
    url: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Screenshot {
    url: Option<String>,
    thumbnail_url: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct File {
    id: u64,
    mod_id: u64,
    display_name: String,
    file_name: String,
    release_type: u32,
    file_status: u32,
    is_available: bool,
    file_date: String,
    file_length: u64,
    download_count: f64,
    download_url: Option<String>,
    hashes: Vec<Hash>,
    game_versions: Vec<String>,
    dependencies: Vec<Dependency>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Hash {
    value: String,
    algo: u32,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Dependency {
    mod_id: u64,
    relation_type: u32,
}

fn clean(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}
fn numeric_id(id: &str) -> Result<u64> {
    let value: u64 = id.parse().context("CurseForge ID 必须是正整数")?;
    if value == 0 {
        bail!("CurseForge ID 必须是正整数");
    }
    Ok(value)
}
fn parse_version_id(id: &str) -> Result<(u64, u64)> {
    let (project, file) = id
        .split_once(':')
        .context("CurseForge 版本 ID 必须为 projectId:fileId，请重新选择版本")?;
    Ok((numeric_id(project)?, numeric_id(file)?))
}
fn class_id(kind: ContentKind) -> u32 {
    match kind {
        ContentKind::Mod => 6,
        ContentKind::Modpack => 4471,
        ContentKind::Resourcepack => 12,
        ContentKind::Shader => 6552,
        ContentKind::Map => 17,
    }
}
fn loader_id(loader: &str) -> Result<u32> {
    match loader.to_ascii_lowercase().as_str() {
        "forge" => Ok(1),
        "fabric" => Ok(4),
        "quilt" => Ok(5),
        "neoforge" => Ok(6),
        _ => bail!("CurseForge 不支持加载器筛选：{loader}"),
    }
}
fn relation(value: u32) -> &'static str {
    match value {
        2 => "optional",
        3 => "required",
        5 => "incompatible",
        1 | 6 => "embedded",
        _ => "unknown",
    }
}
fn params_url(path: &str, params: &[(&str, String)]) -> Result<String> {
    let mut url = reqwest::Url::parse(&format!("{API}{path}"))?;
    url.query_pairs_mut()
        .extend_pairs(params.iter().map(|(k, v)| (*k, v.as_str())));
    Ok(url.into())
}
fn filter_params(
    kind: ContentKind,
    game: Option<String>,
    loader: Option<String>,
) -> Result<Vec<(&'static str, String)>> {
    let mut params = Vec::new();
    if let Some(game) = clean(game) {
        params.push(("gameVersion", game));
    }
    if kind.uses_loader() {
        if let Some(loader) = clean(loader) {
            params.push(("modLoaderType", loader_id(&loader)?.to_string()));
        }
    }
    Ok(params)
}
impl File {
    fn into_content(self) -> ContentVersion {
        let url = clean(self.download_url);
        let reason = if !self.is_available {
            Some(format!(
                "CurseForge 文件 {} 标记为不可用，无法自动下载。",
                self.id
            ))
        } else if !matches!(self.file_status, 4 | 10) {
            // Official FileStatus: Approved=4, Released=10. Review/deleted/archived/
            // processing and unknown states must not become installable via a stale URL.
            Some(format!(
                "CurseForge 文件 {} 尚未发布或不可分发（fileStatus={}），无法自动下载。",
                self.id, self.file_status
            ))
        } else if url.is_none() {
            Some(format!("CurseForge 未提供文件 {} 的 downloadUrl（作者可能禁止第三方分发）；无法自动下载，请到 CurseForge 项目页面手动下载。", self.id))
        } else {
            None
        };
        let url = if reason.is_some() { None } else { url };
        let loaders = self
            .game_versions
            .iter()
            .filter_map(|v| match v.to_ascii_lowercase().as_str() {
                "forge" => Some("forge".to_owned()),
                "fabric" => Some("fabric".to_owned()),
                "quilt" => Some("quilt".to_owned()),
                "neoforge" => Some("neoforge".to_owned()),
                _ => None,
            })
            .collect();
        let files = url
            .map(|url| {
                vec![ContentFile {
                    url,
                    filename: self.file_name.clone(),
                    size: self.file_length,
                    sha1: self
                        .hashes
                        .iter()
                        .find(|h| h.algo == 1)
                        .map(|h| h.value.clone()),
                    sha512: None,
                    primary: true,
                }]
            })
            .unwrap_or_default();
        ContentVersion {
            id: format!("{}:{}", self.mod_id, self.id),
            project_id: self.mod_id.to_string(),
            name: self.display_name,
            version_number: self.file_name,
            version_type: match self.release_type {
                2 => "beta",
                3 => "alpha",
                _ => "release",
            }
            .into(),
            game_versions: self
                .game_versions
                .into_iter()
                .filter(|v| v.starts_with(|c: char| c.is_ascii_digit()))
                .collect(),
            loaders,
            date_published: self.file_date,
            downloads: self.download_count.max(0.0) as u64,
            files,
            dependencies: self
                .dependencies
                .into_iter()
                .map(|d| ContentDependency {
                    version_id: None,
                    project_id: Some(d.mod_id.to_string()),
                    file_name: None,
                    dependency_type: relation(d.relation_type).into(),
                })
                .collect(),
            project_title: None,
            icon_url: None,
            source: ContentSource::CurseForge,
            download_unavailable_reason: reason,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn search(
    kind: ContentKind,
    query: &str,
    game: Option<String>,
    loader: Option<String>,
    sort: Option<String>,
    offset: Option<u32>,
    limit: Option<u32>,
) -> Result<ContentPage> {
    let offset = offset.unwrap_or(0);
    if offset >= 10_000 {
        bail!("CurseForge 搜索已达到 API 10000 条分页上限，请缩小筛选范围");
    }
    let limit = limit.unwrap_or(20).clamp(1, 50).min(10_000 - offset);
    let mut params = filter_params(kind, game, loader)?;
    let sort = match sort.as_deref().unwrap_or("relevance") {
        "downloads" => 6,
        "follows" => 2,
        "newest" => 11,
        "updated" => 3,
        _ => 1,
    };
    params.extend([
        ("gameId", "432".into()),
        ("classId", class_id(kind).to_string()),
        ("searchFilter", query.trim().into()),
        ("sortField", sort.to_string()),
        ("sortOrder", "desc".into()),
        ("index", offset.to_string()),
        ("pageSize", limit.to_string()),
    ]);
    let response: Response<Vec<Project>> =
        sources::fetch_json(&params_url("/mods/search", &params)?, &[])
            .await
            .context("搜索 CurseForge 内容失败")?;
    let hits: Vec<_> = response
        .data
        .into_iter()
        .map(|p| ContentHit {
            id: p.id.to_string(),
            slug: if p.slug.is_empty() {
                p.id.to_string()
            } else {
                p.slug
            },
            title: p.name,
            description: p.summary,
            author: p
                .authors
                .into_iter()
                .map(|a| a.name)
                .collect::<Vec<_>>()
                .join(", "),
            icon_url: p.logo.and_then(|l| clean(l.url)),
            downloads: p.download_count.max(0.0) as u64,
            follows: 0,
            categories: p.categories.into_iter().map(|c| c.name).collect(),
            game_versions: Vec::new(),
            date_modified: p.date_modified,
            project_type: kind.as_str().into(),
            source: ContentSource::CurseForge,
        })
        .collect();
    let pagination = response.pagination.unwrap_or(Pagination {
        index: offset,
        page_size: limit,
        result_count: hits.len() as u32,
        total_count: offset as u64 + hits.len() as u64,
    });
    Ok(ContentPage {
        has_more: pagination.index as u64 + (hits.len() as u64) < pagination.total_count
            && pagination.index as u64 + (hits.len() as u64) < 10_000
            && !hits.is_empty(),
        hits,
        offset: pagination.index,
        limit: pagination.page_size,
        total_hits: pagination.total_count,
    })
}

pub async fn project_icon_url(project_id: &str) -> Result<Option<String>> {
    let id = numeric_id(project_id)?;
    let response: Response<Project> = sources::fetch_json(&format!("{API}/mods/{id}"), &[]).await?;
    Ok(response.data.logo.and_then(|l| clean(l.url)))
}

fn project_site_url(kind: ContentKind, slug: &str, id: u64) -> String {
    let section = match kind {
        ContentKind::Mod => "mc-mods",
        ContentKind::Modpack => "modpacks",
        ContentKind::Resourcepack => "texture-packs",
        ContentKind::Shader => "shaders",
        ContentKind::Map => "worlds",
    };
    let slug = if slug.trim().is_empty() {
        id.to_string()
    } else {
        slug.trim().to_string()
    };
    format!("https://www.curseforge.com/minecraft/{section}/{slug}")
}

fn class_kind(class_id: Option<u32>) -> ContentKind {
    match class_id {
        Some(12) => ContentKind::Resourcepack,
        Some(6552) => ContentKind::Shader,
        Some(4471) => ContentKind::Modpack,
        Some(17) => ContentKind::Map,
        _ => ContentKind::Mod,
    }
}

fn project_page_url(project: &Project) -> String {
    project_site_url(class_kind(project.class_id), &project.slug, project.id)
}

/// 项目展示资料：作者、分类标签、图标、首张截图与站内规范项目主页。
pub async fn project_profile(project_id: &str) -> Result<ResourceProjectProfile> {
    let id = numeric_id(project_id)?;
    let response: Response<Project> = sources::fetch_json(&format!("{API}/mods/{id}"), &[])
        .await
        .with_context(|| format!("获取 CurseForge 项目 {id} 信息失败"))?;
    let project = response.data;
    if project.id != id {
        bail!("CurseForge 返回的项目 ID 不匹配");
    }
    let url = project_page_url(&project);
    let authors: Vec<String> = project
        .authors
        .into_iter()
        .map(|a| a.name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    let tags: Vec<String> = project
        .categories
        .into_iter()
        .map(|c| c.name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    let preview_url = project.screenshots.into_iter().find_map(|shot| {
        clean(shot.url).or_else(|| clean(shot.thumbnail_url))
    });
    let slug = project.slug.trim().to_string();
    Ok(ResourceProjectProfile {
        id: project.id.to_string(),
        slug,
        title: if project.name.trim().is_empty() {
            project.id.to_string()
        } else {
            project.name.trim().to_string()
        },
        icon_url: project.logo.and_then(|l| clean(l.url)),
        preview_url,
        authors,
        tags,
        url,
    })
}
fn install_folder(class_id: Option<u32>) -> Result<&'static str> {
    match class_id {
        Some(6) => Ok("mods"),
        Some(12) => Ok("resourcepacks"),
        other => bail!(
            "CurseForge 整合包文件项目类型 {:?} 不支持安全自动安装（仅支持模组/资源包）",
            other
        ),
    }
}

/// CF manifests do not carry target paths. Resolve the authoritative class ID
/// rather than treating every referenced project as a mod.
pub async fn project_install_folder(project_id: &str) -> Result<&'static str> {
    let id = numeric_id(project_id)?;
    let response: Response<Project> = sources::fetch_json(&format!("{API}/mods/{id}"), &[])
        .await
        .with_context(|| format!("获取 CurseForge 项目 {id} 安装目录失败"))?;
    if response.data.id != id {
        bail!("CurseForge 返回的项目 ID 不匹配");
    }
    install_folder(response.data.class_id)
}

/// Reusable by CF manifest imports; opaque version IDs carry both endpoint IDs.
pub async fn get_file(project_id: &str, file_id: &str) -> Result<ContentVersion> {
    let project = numeric_id(project_id)?;
    let file = numeric_id(file_id)?;
    let response: Response<File> =
        sources::fetch_json(&format!("{API}/mods/{project}/files/{file}"), &[])
            .await
            .with_context(|| format!("获取 CurseForge 文件 {project}:{file} 失败"))?;
    let mut raw = response.data;
    if raw.id != file || (raw.mod_id != 0 && raw.mod_id != project) {
        bail!("CurseForge 返回的文件 ID/项目 ID 不匹配");
    }
    raw.mod_id = project;
    Ok(raw.into_content())
}
pub async fn get_version(version_id: &str) -> Result<ContentVersion> {
    let (project, file) = parse_version_id(version_id)?;
    get_file(&project.to_string(), &file.to_string()).await
}
pub async fn list_versions(
    kind: ContentKind,
    project_id: &str,
    game: Option<String>,
    loader: Option<String>,
) -> Result<Vec<ContentVersion>> {
    let project = numeric_id(project_id)?;
    let filters = filter_params(kind, game, loader)?;
    let mut index = 0u32;
    let mut versions = Vec::new();
    let mut seen = std::collections::HashSet::new();
    loop {
        let mut params = filters.clone();
        params.extend([("index", index.to_string()), ("pageSize", "50".into())]);
        let response: Response<Vec<File>> = sources::fetch_json(
            &params_url(&format!("/mods/{project}/files"), &params)?,
            &[],
        )
        .await
        .with_context(|| format!("获取 CurseForge 项目 {project} 版本列表失败"))?;
        let count = response.data.len() as u32;
        if count == 0 {
            break;
        }
        let old_len = versions.len();
        for mut file in response.data {
            if file.id == 0 || (file.mod_id != 0 && file.mod_id != project) {
                bail!("CurseForge 版本列表包含无效文件 ID/项目 ID");
            }
            file.mod_id = project;
            if seen.insert(file.id) {
                versions.push(file.into_content());
            }
        }
        if versions.len() == old_len {
            bail!("CurseForge 版本分页未前进，无法获取完整列表");
        }
        let next = response
            .pagination
            .as_ref()
            .map(|p| p.index.saturating_add(p.result_count))
            .unwrap_or(index.saturating_add(count));
        if let Some(p) = response.pagination {
            if next as u64 >= p.total_count {
                break;
            }
        } else if count < 50 {
            break;
        }
        if next <= index {
            bail!("CurseForge 版本分页未前进");
        }
        if next >= 10_000 {
            bail!("CurseForge 版本列表超过 API 10000 条分页上限，请缩小游戏版本/加载器筛选范围");
        }
        index = next;
    }
    versions.sort_by(|a, b| b.date_published.cmp(&a.date_published));
    Ok(versions)
}

fn enqueue(
    version: &ContentVersion,
    parent_required: bool,
    optional: bool,
    queue: &mut VecDeque<(String, bool)>,
) -> Result<()> {
    for dep in &version.dependencies {
        let required = dep.dependency_type == "required";
        if !required && !(optional && dep.dependency_type == "optional") {
            continue;
        }
        let project = dep
            .project_id
            .as_ref()
            .context("CurseForge 依赖缺少项目 ID")?;
        queue.push_back((project.clone(), parent_required && required));
    }
    Ok(())
}
pub async fn resolve_dependencies(
    kind: ContentKind,
    version_id: &str,
    game: Option<String>,
    loader: Option<String>,
    include_optional: bool,
) -> Result<Vec<InstallFile>> {
    let root = get_version(version_id).await?;
    let mut queue = VecDeque::new();
    enqueue(&root, true, include_optional, &mut queue)?;
    let mut cache: HashMap<String, ContentVersion> = HashMap::new();
    let mut expanded: HashMap<String, bool> = HashMap::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    let mut result: Vec<InstallFile> = Vec::new();
    while let Some((project, required)) = queue.pop_front() {
        if project == root.project_id {
            continue;
        }
        if expanded
            .get(&project)
            .is_some_and(|was_required| *was_required || !required)
        {
            continue;
        }
        let version = if let Some(v) = cache.get(&project) {
            v.clone()
        } else {
            let found = async {
                let versions = list_versions(kind, &project, game.clone(), loader.clone()).await?;
                versions
                    .iter()
                    .find(|v| v.version_type == "release")
                    .or_else(|| versions.first())
                    .cloned()
                    .with_context(|| format!("依赖项目 {project} 没有匹配游戏版本/加载器的版本"))
            }
            .await;
            match found {
                Ok(v) => {
                    cache.insert(project.clone(), v.clone());
                    v
                }
                Err(error) if required => {
                    return Err(error).with_context(|| format!("必需依赖 {project} 解析失败"))
                }
                Err(error) => {
                    tracing::warn!("可选依赖 {project} 解析失败: {error:#}");
                    continue;
                }
            }
        };
        let file = InstallFile::from_version(&version, kind, required);
        match file {
            Some(file) => {
                if let Some(index) = positions.get(&project) {
                    result[*index].required |= required;
                } else {
                    positions.insert(project.clone(), result.len());
                    result.push(file);
                }
            }
            None if required => bail!(
                "必需依赖 {project} 无法自动下载：{}",
                version
                    .download_unavailable_reason
                    .as_deref()
                    .unwrap_or("没有可下载文件")
            ),
            None => {
                tracing::warn!("可选依赖 {project} 没有可下载文件");
                continue;
            }
        }
        expanded.insert(project, required);
        enqueue(&version, required, include_optional, &mut queue)?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opaque_ids_reject_ambiguous_or_invalid_values() {
        assert_eq!(parse_version_id("123:456").unwrap(), (123, 456));
        for id in ["456", "0:1", "1:0", "1:2:3", "../1:2", "a:2"] {
            assert!(parse_version_id(id).is_err());
        }
    }
    #[test]
    fn missing_download_url_is_explicit_and_never_synthesized() {
        let raw: File = serde_json::from_str(r#"{"id":2,"modId":1,"isAvailable":true,"fileStatus":4,"fileName":"a.jar","hashes":[{"algo":2,"value":"md5"},{"algo":1,"value":"sha1"}],"unknown":true}"#).unwrap();
        let version = raw.into_content();
        assert!(version.files.is_empty());
        assert!(version
            .download_unavailable_reason
            .unwrap()
            .contains("downloadUrl"));
        let raw: File = serde_json::from_str(r#"{"id":2,"modId":1,"isAvailable":true,"fileStatus":4,"downloadUrl":"https://example.test/file","hashes":[{"algo":2,"value":"md5"},{"algo":1,"value":"sha1"}]}"#).unwrap();
        assert_eq!(raw.into_content().files[0].sha1.as_deref(), Some("sha1"));
    }
    #[test]
    fn unavailable_or_unpublished_files_ignore_stale_urls() {
        for (available, status) in [(false, 4), (true, 1), (true, 5), (true, 0)] {
            let file = File {
                id: 2,
                mod_id: 1,
                is_available: available,
                file_status: status,
                download_url: Some("https://example.test/stale".into()),
                ..Default::default()
            };
            let version = file.into_content();
            assert!(version.files.is_empty());
            assert!(version.download_unavailable_reason.is_some());
        }
    }
    #[test]
    fn manifest_folders_require_an_explicit_supported_class() {
        assert_eq!(install_folder(Some(6)).unwrap(), "mods");
        assert_eq!(install_folder(Some(12)).unwrap(), "resourcepacks");
        for class in [None, Some(0), Some(17), Some(4471), Some(6552)] {
            assert!(install_folder(class).is_err());
        }
        let project: Project = serde_json::from_str(r#"{"id":1,"classId":12}"#).unwrap();
        assert_eq!(install_folder(project.class_id).unwrap(), "resourcepacks");
    }
    #[test]
    fn mappings_and_filter_restrictions() {
        assert_eq!(
            [
                class_id(ContentKind::Mod),
                class_id(ContentKind::Modpack),
                class_id(ContentKind::Resourcepack),
                class_id(ContentKind::Shader),
                class_id(ContentKind::Map)
            ],
            [6, 4471, 12, 6552, 17]
        );
        assert_eq!(
            [
                loader_id("Forge").unwrap(),
                loader_id("Fabric").unwrap(),
                loader_id("Quilt").unwrap(),
                loader_id("NeoForge").unwrap()
            ],
            [1, 4, 5, 6]
        );
        assert!(filter_params(ContentKind::Mod, None, Some("unknown".into())).is_err());
        assert!(
            filter_params(ContentKind::Map, None, Some("unknown".into()))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            [
                relation(2),
                relation(3),
                relation(5),
                relation(6),
                relation(4)
            ],
            [
                "optional",
                "required",
                "incompatible",
                "embedded",
                "unknown"
            ]
        );
    }
    #[test]
    fn pagination_and_query_encoding() {
        let response: Response<Vec<Project>> = serde_json::from_str(r#"{"data":[],"pagination":{"index":50,"pageSize":50,"resultCount":10,"totalCount":60}}"#).unwrap();
        let p = response.pagination.unwrap();
        assert_eq!(p.index + p.result_count, p.total_count as u32);
        let url = params_url("/mods/search", &[("searchFilter", "a&gameId=1".into())]).unwrap();
        let parsed = reqwest::Url::parse(&url).unwrap();
        assert_eq!(parsed.query_pairs().count(), 1);
    }
    #[test]
    fn optional_paths_do_not_make_transitive_dependencies_mandatory() {
        let version = File {
            dependencies: vec![
                Dependency {
                    mod_id: 2,
                    relation_type: 3,
                },
                Dependency {
                    mod_id: 3,
                    relation_type: 2,
                },
            ],
            ..Default::default()
        }
        .into_content();
        let mut queue = VecDeque::new();
        enqueue(&version, true, false, &mut queue).unwrap();
        assert_eq!(queue.pop_front(), Some(("2".into(), true)));
        assert!(queue.is_empty());
        enqueue(&version, false, true, &mut queue).unwrap();
        assert!(queue.iter().all(|(_, required)| !required));
    }

    #[test]
    fn project_profile_url_is_canonical_and_ignores_foreign_links() {
        let cases = [
            (6, "mc-mods"),
            (4471, "modpacks"),
            (12, "texture-packs"),
            (6552, "shaders"),
            (17, "worlds"),
        ];
        for (class_id, section) in cases {
            let project: Project = serde_json::from_str(&format!(
                r#"{{"id":42,"classId":{class_id},"slug":"demo","links":{{"websiteUrl":"https://github.com/example/repo"}}}}"#
            ))
            .unwrap();
            assert_eq!(
                project_page_url(&project),
                format!("https://www.curseforge.com/minecraft/{section}/demo")
            );
        }
        let project: Project = serde_json::from_str(
            r#"{"id":7,"slug":"","links":{"websiteUrl":"https://discord.example/invite"}}"#,
        )
        .unwrap();
        assert_eq!(
            project_page_url(&project),
            "https://www.curseforge.com/minecraft/mc-mods/7"
        );
    }
}
