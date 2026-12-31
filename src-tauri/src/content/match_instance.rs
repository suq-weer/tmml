//! 实例已安装资源的远程匹配（保守策略）。
//!
//! 只根据文件元数据与文件名做精确身份核验，不读取任意本地路径；
//! 远程项目仅在「同游戏版本 + 同加载器」的历史版本中确认本地显式版本后，才给出严格更新的候选版本。

use std::collections::BTreeMap;

use anyhow::{bail, Result};
use serde::Serialize;

use super::{
    curseforge, modrinth, ContentFile, ContentHit, ContentKind, ContentSource, ContentVersion,
    ResourceProjectProfile,
};

/// 远程匹配结果（camelCase 序列化给前端）
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResourceMatch {
    pub source: ContentSource,
    pub project_id: String,
    pub title: String,
    pub icon_url: Option<String>,
    pub preview_url: Option<String>,
    pub authors: Vec<String>,
    pub tags: Vec<String>,
    pub url: String,
    /// 可升级到的最新同游戏版本/加载器版本号（仅本地版本被项目历史佐证时给出）
    pub update_version: Option<String>,
    /// 升级版本 id，供升级向导锁定准确版本
    pub update_version_id: Option<String>,
    /// 本地显式版本号（仅来自 metadata.version，不从远程或文件名猜测）
    pub local_version: Option<String>,
}

/// Tauri 命令：匹配实例内已安装内容对应的 Modrinth / CurseForge 项目。
///
/// `instance_id` 与 `file_path` 仅用于兼容前端调用载荷，不在本命令中读取任何本地路径；
/// 匹配完全基于 `name`、`metadata`、`game_version`、`loader`。
#[tauri::command]
pub async fn match_instance_resource(
    instance_id: Option<String>,
    category: String,
    name: String,
    metadata: BTreeMap<String, String>,
    game_version: String,
    loader: Option<String>,
    file_path: Option<String>,
) -> Result<Option<ResourceMatch>, String> {
    let _ = (instance_id, file_path);
    match_resource(category, name, metadata, game_version, loader)
        .await
        .map_err(|e| format!("{e:#}"))
}

async fn match_resource(
    category: String,
    name: String,
    metadata: BTreeMap<String, String>,
    game_version: String,
    loader: Option<String>,
) -> Result<Option<ResourceMatch>> {
    let Some(kind) = resource_kind(&category) else {
        return Ok(None);
    };
    let game = game_version.trim().to_string();
    if game.is_empty() {
        return Ok(None);
    }
    let loader = loader
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty());
    if kind.uses_loader() && loader.is_none() {
        return Ok(None);
    }
    let loader_for_kind = if kind.uses_loader() {
        loader.as_deref()
    } else {
        None
    };
    let identity = Identity::from_input(&name, &metadata);
    if identity.query().is_empty() {
        return Ok(None);
    }
    let local_version = explicit_local_version(&metadata);

    let mut last_error: Option<String> = None;
    let modrinth_result = async {
        let Some(project_id) = find_modrinth(kind, &identity, &game, loader_for_kind).await? else {
            return Ok::<Option<ResourceMatch>, anyhow::Error>(None);
        };
        build_match(
            ContentSource::Modrinth,
            kind,
            &project_id,
            &game,
            loader_for_kind,
            local_version.clone(),
        )
        .await
    }
    .await;
    match modrinth_result {
        Ok(Some(matched)) => return Ok(Some(matched)),
        Ok(None) => {}
        Err(error) => {
            tracing::warn!("Modrinth 匹配失败: {error:#}");
            last_error = Some(format!("{error:#}"));
        }
    }

    if ContentSource::CurseForge.unavailable_reason().await.is_none() {
        let curseforge_result = async {
            let Some(project_id) = find_curseforge(kind, &identity, &game, loader_for_kind).await? else {
                return Ok::<Option<ResourceMatch>, anyhow::Error>(None);
            };
            build_match(
                ContentSource::CurseForge,
                kind,
                &project_id,
                &game,
                loader_for_kind,
                local_version.clone(),
            )
            .await
        }
        .await;
        match curseforge_result {
            Ok(Some(matched)) => return Ok(Some(matched)),
            Ok(None) => {}
            Err(error) => {
                tracing::warn!("CurseForge 匹配失败: {error:#}");
                if last_error.is_none() {
                    last_error = Some(format!("{error:#}"));
                }
            }
        }
    }

    if let Some(error) = last_error {
        bail!("{error}");
    }
    Ok(None)
}

fn resource_kind(category: &str) -> Option<ContentKind> {
    match category.trim().to_ascii_lowercase().as_str() {
        "mods" | "mod" => Some(ContentKind::Mod),
        "resourcepacks" | "resourcepack" => Some(ContentKind::Resourcepack),
        "shaderpacks" | "shaderpack" | "shaders" | "shader" => Some(ContentKind::Shader),
        _ => None,
    }
}

fn clean(value: Option<&String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn explicit_local_version(metadata: &BTreeMap<String, String>) -> Option<String> {
    clean(metadata.get("version"))
}

const LOADER_FILENAME_TOKENS: &[&str] = &["fabric", "forge", "neoforge", "quilt"];

fn filename_stem(name: &str) -> &str {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name).trim();
    match base.rfind('.') {
        Some(index) if index > 0 => &base[..index],
        _ => base,
    }
}

fn split_title_tokens(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect()
}

fn is_version_token(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    if chars.is_empty() {
        return false;
    }
    if chars[0].is_ascii_digit() {
        return true;
    }
    if chars.len() >= 2 && matches!(chars[0], 'v' | 'r') && chars[1].is_ascii_digit() {
        return true;
    }
    chars.len() >= 3 && chars[0] == 'm' && chars[1] == 'c' && chars[2].is_ascii_digit()
}

/// 从文件名提取保守的标题前缀（去掉扩展名、版本后缀与末尾加载器标记）。
fn filename_title(name: &str) -> Option<String> {
    let stem = filename_stem(name);
    if stem.is_empty() {
        return None;
    }
    let tokens = split_title_tokens(stem);
    let cut = tokens
        .iter()
        .position(|token| is_version_token(token))
        .unwrap_or(tokens.len());
    let mut prefix: Vec<&str> = tokens[..cut].to_vec();
    while prefix.len() > 1
        && LOADER_FILENAME_TOKENS
            .iter()
            .any(|loader| loader.eq_ignore_ascii_case(prefix[prefix.len() - 1]))
    {
        prefix.pop();
    }
    if prefix.is_empty() {
        return None;
    }
    Some(prefix.join(" "))
}

fn normalize_identity(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

struct Identity {
    mod_id: Option<String>,
    metadata_name: Option<String>,
    file_title: Option<String>,
}

impl Identity {
    fn from_input(name: &str, metadata: &BTreeMap<String, String>) -> Self {
        Self {
            mod_id: clean(metadata.get("modId")),
            metadata_name: clean(metadata.get("name")),
            file_title: filename_title(name),
        }
    }

    fn query(&self) -> String {
        if let Some(name) = &self.metadata_name {
            return name.clone();
        }
        if let Some(title) = &self.file_title {
            return title.clone();
        }
        String::new()
    }

    /// 仅当标题 / slug / 项目 id 与元数据或文件标题**精确**一致（忽略大小写与标点）时给分。
    /// 但若提供了 `metadata.name`，命中标题后还要求 slug（或 CF 数字项目 id 与 modId）也能对上，
    /// 避免 `Sodium` 误命中 `Sodium Extra` 这类「标题包含但项目不同」的结果。
    fn score(&self, title: &str, slug: &str, project_id: &str) -> Option<i32> {
        let title_norm = normalize_identity(title);
        let slug_norm = normalize_identity(slug);
        let id_norm = normalize_identity(project_id);
        let mut score = 0i32;
        let id_match = self.mod_id.as_deref().is_some_and(|mod_id| {
            let norm = normalize_identity(mod_id);
            !norm.is_empty() && (norm == slug_norm || norm == id_norm)
        });
        if id_match {
            score += 4;
        }
        match &self.metadata_name {
            Some(name) => {
                let norm = normalize_identity(name);
                if norm.is_empty() || norm != title_norm {
                    return None;
                }
                let slug_match = norm == slug_norm;
                if self.mod_id.is_some() && !(id_match || slug_match) {
                    return None;
                }
                score += 3;
            }
            None => {
                if let Some(file_title) = &self.file_title {
                    let norm = normalize_identity(file_title);
                    if norm.len() >= 3 && (norm == title_norm || norm == slug_norm) {
                        score += 1;
                    }
                }
            }
        }
        (score > 0).then_some(score)
    }
}

fn pick_best_scored<T: Clone>(scored: Vec<(i32, T)>) -> Option<T> {
    let best = scored.iter().map(|(score, _)| *score).max()?;
    let mut tops = scored.iter().filter(|(score, _)| *score == best);
    let first = tops.next()?;
    if tops.next().is_some() {
        return None;
    }
    Some(first.1.clone())
}

fn version_matches_kind(
    kind: ContentKind,
    version: &ContentVersion,
    game: &str,
    loader: Option<&str>,
) -> bool {
    let game_ok = version
        .game_versions
        .iter()
        .any(|entry| entry.eq_ignore_ascii_case(game));
    let loader_ok = if kind.uses_loader() {
        loader.is_some_and(|wanted| {
            version
                .loaders
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(wanted))
        })
    } else {
        true
    };
    game_ok && loader_ok
}

fn hit_matches_kind(
    kind: ContentKind,
    hit: &ContentHit,
    game: &str,
    loader: Option<&str>,
) -> bool {
    let game_ok = hit
        .game_versions
        .iter()
        .any(|entry| entry.eq_ignore_ascii_case(game));
    let loader_ok = if kind.uses_loader() {
        loader.is_some_and(|wanted| {
            hit.categories
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(wanted))
        })
    } else {
        true
    };
    game_ok && loader_ok
}

async fn find_modrinth(
    kind: ContentKind,
    identity: &Identity,
    game: &str,
    loader: Option<&str>,
) -> Result<Option<String>> {
    let page = modrinth::search(
        kind,
        &identity.query(),
        Some(game.to_string()),
        loader.map(str::to_string),
        Some("relevance".to_string()),
        None,
        Some(20),
    )
    .await?;
    let mut scored = Vec::new();
    for hit in page.hits {
        if !hit_matches_kind(kind, &hit, game, loader) {
            continue;
        }
        if let Some(score) = identity.score(&hit.title, &hit.slug, &hit.id) {
            scored.push((score, hit.id));
        }
    }
    Ok(pick_best_scored(scored))
}

async fn find_curseforge(
    kind: ContentKind,
    identity: &Identity,
    game: &str,
    loader: Option<&str>,
) -> Result<Option<String>> {
    let page = curseforge::search(
        kind,
        &identity.query(),
        Some(game.to_string()),
        loader.map(str::to_string),
        Some("relevance".to_string()),
        None,
        Some(20),
    )
    .await?;
    let mut scored = Vec::new();
    for hit in page.hits {
        if let Some(score) = identity.score(&hit.title, &hit.slug, &hit.id) {
            scored.push((score, hit.id));
        }
    }
    Ok(pick_best_scored(scored))
}

async fn build_match(
    source: ContentSource,
    kind: ContentKind,
    project_id: &str,
    game: &str,
    loader: Option<&str>,
    local_version: Option<String>,
) -> Result<Option<ResourceMatch>> {
    let profile: ResourceProjectProfile = match source {
        ContentSource::Modrinth => modrinth::project_profile(project_id).await?,
        ContentSource::CurseForge => curseforge::project_profile(project_id).await?,
    };
    let versions = match source {
        ContentSource::Modrinth => {
            modrinth::list_versions(
                kind,
                &profile.id,
                Some(game.to_string()),
                loader.map(str::to_string),
            )
            .await?
        }
        ContentSource::CurseForge => {
            curseforge::list_versions(
                kind,
                &profile.id,
                Some(game.to_string()),
                loader.map(str::to_string),
            )
            .await?
        }
    };
    let versions: Vec<ContentVersion> = versions
        .into_iter()
        .filter(|version| version_matches_kind(kind, version, game, loader))
        .collect();
    if versions.is_empty() {
        return Ok(None);
    }
    let (update_version, update_version_id) =
        match select_update(&versions, local_version.as_deref(), game) {
            Some((version, version_id)) => (Some(version), Some(version_id)),
            None => (None, None),
        };
    Ok(Some(ResourceMatch {
        source,
        project_id: profile.id,
        title: profile.title,
        icon_url: profile.icon_url,
        preview_url: profile.preview_url,
        authors: profile.authors,
        tags: profile.tags,
        url: profile.url,
        update_version,
        update_version_id,
        local_version,
    }))
}

/// 拆分字母/数字连续段，便于把游戏版本与项目版本区分开。
fn downloadable(version: &ContentVersion) -> bool {
    version.download_unavailable_reason.is_none() && version.primary_file().is_some()
}

fn release_rank(version: &ContentVersion) -> u8 {
    match version.version_type.as_str() {
        "release" => 2,
        "beta" => 1,
        _ => 0,
    }
}

fn parse_resource_semver(text: &str, game: &str) -> Option<semver::Version> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(game.trim()) {
        return None;
    }
    semver::Version::parse(trimmed).ok()
}

/// 模组、资源包与光影包共用的升级判定：严格 SemVer 2.0.0。
/// - 本地显式版本必须能被严格解析（不接受 `v` 前缀、缺少字段或前导零）；
/// - 历史中存在与本地版本优先级相等的 `version_number` 才算锚定（build metadata 不参与）；
/// - 候选必须可下载、可严格解析，且 `cmp_precedence` 严格大于本地版本；
/// - 与目标游戏版本完全相同的显式版本视为误用 MC 版本号，不参与判定；
/// - 不从 `name` 或文件名猜测版本。
fn select_update(
    versions: &[ContentVersion],
    local_version: Option<&str>,
    game: &str,
) -> Option<(String, String)> {
    let local_text = local_version.map(str::trim).filter(|v| !v.is_empty())?;
    let local = parse_resource_semver(local_text, game)?;
    // 锚点优先精确匹配版本身份；仅在没有精确文本匹配时，才允许按 SemVer 优先级相等回退
    //（此时 build metadata 不参与优先级，不会把不同 build 当成更新）。
    let exact_anchor = versions.iter().any(|version| {
        version.version_number.trim() == local_text
            && parse_resource_semver(&version.version_number, game).is_some()
    });
    let anchored = exact_anchor
        || versions.iter().any(|version| {
            parse_resource_semver(&version.version_number, game)
                .is_some_and(|parsed| parsed.cmp_precedence(&local) == std::cmp::Ordering::Equal)
        });
    if !anchored {
        return None;
    }
    let mut best: Option<(&ContentVersion, semver::Version)> = None;
    for version in versions {
        if !downloadable(version) {
            continue;
        }
        let Some(parsed) = parse_resource_semver(&version.version_number, game) else {
            continue;
        };
        if parsed.cmp_precedence(&local) != std::cmp::Ordering::Greater {
            continue;
        }
        let replace = match &best {
            None => true,
            Some((current, current_parsed)) => match parsed.cmp_precedence(current_parsed) {
                std::cmp::Ordering::Greater => true,
                std::cmp::Ordering::Less => false,
                std::cmp::Ordering::Equal => match release_rank(version).cmp(&release_rank(current)) {
                    std::cmp::Ordering::Greater => true,
                    std::cmp::Ordering::Less => false,
                    std::cmp::Ordering::Equal => {
                        version.date_published > current.date_published
                            || (version.date_published == current.date_published
                                && version.id > current.id)
                    }
                },
            },
        };
        if replace {
            best = Some((version, parsed));
        }
    }
    let (candidate, _) = best?;
    let label = candidate.version_number.trim();
    if label.is_empty() {
        return None;
    }
    Some((label.to_string(), candidate.id.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn metadata(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn version(
        id: &str,
        number: &str,
        name: &str,
        date: &str,
        games: &[&str],
        loaders: &[&str],
        downloadable: bool,
    ) -> ContentVersion {
        ContentVersion {
            id: id.to_string(),
            project_id: "project".to_string(),
            name: name.to_string(),
            version_number: number.to_string(),
            version_type: "release".to_string(),
            game_versions: games.iter().map(|s| s.to_string()).collect(),
            loaders: loaders.iter().map(|s| s.to_string()).collect(),
            date_published: date.to_string(),
            downloads: 0,
            files: if downloadable {
                vec![ContentFile {
                    url: "https://example.test/file.jar".to_string(),
                    filename: format!("mod-{number}.jar"),
                    size: 1,
                    sha1: None,
                    sha512: None,
                    primary: true,
                }]
            } else {
                Vec::new()
            },
            download_unavailable_reason: if downloadable {
                None
            } else {
                Some("unavailable".to_string())
            },
            dependencies: Vec::new(),
            project_title: None,
            icon_url: None,
            source: ContentSource::Modrinth,
        }
    }

    #[test]
    fn maps_instance_categories_conservatively() {
        assert_eq!(resource_kind("mods"), Some(ContentKind::Mod));
        assert_eq!(resource_kind("resourcepacks"), Some(ContentKind::Resourcepack));
        assert_eq!(resource_kind("shaderpacks"), Some(ContentKind::Shader));
        assert_eq!(resource_kind("saves"), None);
        assert_eq!(resource_kind("screenshots"), None);
    }

    #[test]
    fn local_version_comes_only_from_explicit_metadata() {
        assert_eq!(explicit_local_version(&metadata(&[("version", " 1.2.3 ")])), Some("1.2.3".into()));
        assert_eq!(explicit_local_version(&metadata(&[("name", "Pack 1.2.3")])), None);
        assert_eq!(explicit_local_version(&metadata(&[])), None);
    }

    #[test]
    fn filename_title_strips_only_known_suffixes() {
        assert_eq!(filename_title("sodium-fabric-0.5.13+mc1.20.1.jar").as_deref(), Some("sodium"));
        assert_eq!(filename_title("fabric-api-0.92.2+1.20.1.jar").as_deref(), Some("fabric api"));
        assert_eq!(filename_title("Fresh Animations 1.9.zip").as_deref(), Some("Fresh Animations"));
        assert_eq!(filename_title("ComplementaryReimagined_r5.5.1.zip").as_deref(), Some("ComplementaryReimagined"));
    }

    #[test]
    fn identity_requires_exact_normalized_match_and_rejects_similar_titles() {
        let identity = Identity::from_input(
            "sodium-fabric-0.5.13+mc1.20.1.jar",
            &metadata(&[("name", "Sodium"), ("modId", "sodium")]),
        );
        assert!(identity.score("Sodium", "sodium", "AANobbMI").is_some());
        assert!(identity.score("Sodium", "sodium-extra", "PtjYWJkn").is_none());
        assert!(identity.score("Sodium Extra", "sodium", "PtjYWJkn").is_none());
    }

    #[test]
    fn pick_best_scored_rejects_ties() {
        assert_eq!(pick_best_scored(vec![(3, "a"), (1, "b")]), Some("a"));
        assert_eq!(pick_best_scored(vec![(3, "a"), (3, "b")]), None);
        assert_eq!(pick_best_scored(Vec::<(i32, &str)>::new()), None);
    }

    #[test]
    fn matching_requires_same_game_and_loader() {
        let v = version("v1", "1.0.0", "Mod 1.0", "2024-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true);
        assert!(version_matches_kind(ContentKind::Mod, &v, "1.20.1", Some("fabric")));
        assert!(!version_matches_kind(ContentKind::Mod, &v, "1.20.1", Some("forge")));
        assert!(!version_matches_kind(ContentKind::Mod, &v, "1.20.1", None));
        assert!(!version_matches_kind(ContentKind::Mod, &v, "1.21.1", Some("fabric")));
        assert!(version_matches_kind(ContentKind::Shader, &v, "1.20.1", None));
    }

    #[test]
    fn update_requires_local_version_in_project_history() {
        let versions = vec![
            version("v1", "1.0.0", "Mod 1.0.0", "2024-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
            version("v2", "1.1.0", "Mod 1.1.0", "2024-06-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
            version("v3", "0.9.0", "Mod 0.9.0", "2023-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
        ];
        assert_eq!(select_update(&versions, Some("1.0.0"), "1.20.1"), Some(("1.1.0".into(), "v2".into())));
        assert_eq!(select_update(&versions, Some("9.9.9"), "1.20.1"), None);
        assert_eq!(select_update(&versions, None, "1.20.1"), None);
    }

    #[test]
    fn update_rejects_ambiguous_local_version_and_unavailable_newer() {
        let versions = vec![
            version("v1", "1.0.0", "Mod 1.0.0", "2024-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
            version("v1b", "1.0.0-beta", "Mod 1.0.0 beta", "2024-01-02T00:00:00Z", &["1.20.1"], &["fabric"], true),
            version("v2", "1.1.0", "Mod 1.1.0", "2024-06-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
        ];
        // `1.0.0-beta` is not the same identity as `1.0.0`; local 1.0.0 is anchored by v1 only.
        assert_eq!(select_update(&versions, Some("1.0.0"), "1.20.1"), Some(("1.1.0".into(), "v2".into())));
        let only_unavailable = vec![
            version("v1", "1.0.0", "Mod 1.0.0", "2024-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
            version("v2", "1.1.0", "Mod 1.1.0", "2024-06-01T00:00:00Z", &["1.20.1"], &["fabric"], false),
        ];
        assert_eq!(select_update(&only_unavailable, Some("1.0.0"), "1.20.1"), None);
    }

    #[test]
    fn version_number_strictly_increases() {
        let versions = vec![
            version("v1", "1.0.0", "Mod 1.0.0", "2024-06-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
            version("v2", "2.0.0", "Mod 2.0.0", "2023-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
        ];
        // 新版本号即使发布时间更早，也应被选为升级候选。
        assert_eq!(select_update(&versions, Some("1.0.0"), "1.20.1"), Some(("2.0.0".into(), "v2".into())));
        // 发布时间更晚但版本号更低，不得提示升级。
        let lower = vec![
            version("v1", "2.0.0", "Mod 2.0.0", "2023-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
            version("v2", "1.0.0", "Mod 1.0.0", "2024-06-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
        ];
        assert_eq!(select_update(&lower, Some("2.0.0"), "1.20.1"), None);
    }

    #[test]
    fn update_requires_parseable_explicit_version_number() {
        let versions = vec![
            version("v1", "1.0.0", "Mod for 1.20.1", "2024-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
            version("v2", "", "Mod 2.0.0", "2024-06-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
        ];
        // 候选只有 name、没有显式 version_number：不提示更新。
        assert_eq!(select_update(&versions, Some("1.0.0"), "1.20.1"), None);
        // 本地版本无法解析：不提示更新。
        assert_eq!(select_update(&versions, Some("latest"), "1.20.1"), None);
    }

    #[test]
    fn version_suffix_identity_is_not_confused() {
        let beta_then_release = vec![
            version("v-beta", "1.0.0-beta", "Mod 1.0.0 beta", "2024-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
            version("v-next", "1.1.0", "Mod 1.1.0", "2024-06-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
        ];
        // The local release cannot be anchored by a beta build with the same numeric run.
        assert_eq!(select_update(&beta_then_release, Some("1.0.0"), "1.20.1"), None);
        // An exact beta identity is anchored, and a strictly higher numeric version is offered.
        assert_eq!(
            select_update(&beta_then_release, Some("1.0.0-beta"), "1.20.1"),
            Some(("1.1.0".into(), "v-next".into()))
        );

        let exact_release = vec![
            version("v1", "1.0.0", "Mod 1.0.0", "2024-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
            version("v-next", "1.1.0", "Mod 1.1.0", "2024-06-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
        ];
        assert_eq!(
            select_update(&exact_release, Some("1.0.0"), "1.20.1"),
            Some(("1.1.0".into(), "v-next".into()))
        );
    }

    #[test]
    fn all_resource_categories_share_semver_upgrade_rules() {
        let versions = [
            version("old", "1.2.3-beta.2", "Old", "2025-01-01", &["1.20.1"], &["fabric"], true),
            version("next", "1.2.3-beta.10", "Next", "2024-01-01", &["1.20.1"], &["fabric"], true),
            version("incompatible", "2.0.0", "Incompatible", "2025-01-01", &["1.21.1"], &["fabric"], true),
        ];
        for category in ["mods", "resourcepacks", "shaderpacks"] {
            let kind = resource_kind(category).unwrap();
            let compatible: Vec<_> = versions.iter().filter(|v| version_matches_kind(kind, v, "1.20.1", Some("fabric"))).cloned().collect();
            assert_eq!(select_update(&compatible, Some("1.2.3-beta.2"), "1.20.1"), Some(("1.2.3-beta.10".into(), "next".into())), "{category}");
            assert_eq!(select_update(&compatible, Some("mc1.20.1-1.2.3"), "1.20.1"), None, "{category}");
        }
    }

    #[test]
    fn resource_semver_precedence_follows_spec_2_0_0() {
        let chain = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
        ];
        for window in chain.windows(2) {
            let older = version("older", window[0], window[0], "2024-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true);
            let newer = version("newer", window[1], window[1], "2024-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true);
            let versions = vec![older, newer];
            let expected = (window[1].to_string(), "newer".to_string());
            assert_eq!(
                select_update(&versions, Some(window[0]), "1.20.1"),
                Some(expected),
                "{} should be lower precedence than {}",
                window[0],
                window[1]
            );
        }
    }

    #[test]
    fn mod_semver_ignores_build_metadata_and_rejects_invalid_versions() {
        let build_only = vec![
            version("v1", "1.2.3+2024", "Mod 1.2.3", "2024-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
            version("v2", "1.2.3+build2", "Mod 1.2.3 build2", "2024-06-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
        ];
        // Build metadata never makes a version a newer upgrade.
        assert_eq!(select_update(&build_only, Some("1.2.3+2024"), "1.20.1"), None);
        // Same precedence but different build metadata still anchors the local identity.
        assert_eq!(select_update(&build_only, Some("1.2.3+other"), "1.20.1"), None);

        let invalid = vec![
            version("v1", "1.0.0", "Mod 1.0.0", "2024-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
            version("v2", "01.0.0", "Mod 2.0.0", "2024-06-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
        ];
        // Leading zeros / non-SemVer are not heuristically guessed.
        assert_eq!(select_update(&invalid, Some("1.0.0"), "1.20.1"), None);
        // A local version that equals the MC game version is rejected as misuse.
        let mc_only = vec![version("v1", "1.20.1", "Mod for 1.20.1", "2024-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true)];
        assert_eq!(select_update(&mc_only, Some("1.20.1"), "1.20.1"), None);
    }

    #[test]
    fn concurrent_versions_with_same_precedence_choose_one_without_build_upgrade() {
        let versions = vec![
            version("v1", "1.0.0+build2", "Mod 1.0.0 build2", "2024-06-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
            version("v2", "1.0.0+2024", "Mod 1.0.0 2024", "2024-01-01T00:00:00Z", &["1.20.1"], &["fabric"], true),
        ];
        assert_eq!(select_update(&versions, Some("1.0.0+build2"), "1.20.1"), None);
    }
}
