//! 内容下载（模组 / 整合包 / 资源包 / 光影 / 地图）统一门面。
//!
//! 支持 Modrinth 与 CurseForge，按下载源配置动态查询来源可用性。
//!
//! 所有网络请求都在 Rust 侧完成：前端只经 `invoke` 调用，从而复用统一的超时、
//! 重试、进度与取消机制，并避免 WebView 跨域问题。

pub mod curseforge;
pub mod install;
pub mod match_instance;
pub mod modpack;
pub mod modrinth;

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

/// 内容查询源
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ContentSource {
    Modrinth,
    /// 官方 API 需 `x-api-key`；镜像的鉴权由下载源路由统一处理。
    CurseForge,
}

impl ContentSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ContentSource::Modrinth => "modrinth",
            ContentSource::CurseForge => "curseforge",
        }
    }

    /// 按当前源配置和鉴权状态查询可用性。
    pub async fn unavailable_reason(self) -> Option<String> {
        match self {
            ContentSource::Modrinth => None,
            ContentSource::CurseForge => {
                crate::downloader::sources::curseforge_unavailable_reason().await
            }
        }
    }
}

/// 内容类型。与 `/download` 左侧导航的五个分类一一对应。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ContentKind {
    Mod,
    Modpack,
    Resourcepack,
    Shader,
    /// 地图 / 存档。Modrinth 无此项目类型（`project_type:map` 恒为 0 条），
    /// 需等 CurseForge 接入后才有内容。
    Map,
}

impl ContentKind {
    /// 稳定标识串（与 serde 小写形式一致，供日志 / 事件载荷使用）
    pub fn as_str(self) -> &'static str {
        match self {
            ContentKind::Mod => "mod",
            ContentKind::Modpack => "modpack",
            ContentKind::Resourcepack => "resourcepack",
            ContentKind::Shader => "shader",
            ContentKind::Map => "map",
        }
    }

    /// Modrinth 的 `project_type` 取值
    pub fn project_type(self) -> &'static str {
        match self {
            ContentKind::Mod => "mod",
            ContentKind::Modpack => "modpack",
            ContentKind::Resourcepack => "resourcepack",
            ContentKind::Shader => "shader",
            ContentKind::Map => "map",
        }
    }

    /// 该类型是否以「模组加载器」维度区分版本（光影/资源包/地图与加载器无关）
    pub fn uses_loader(self) -> bool {
        matches!(self, ContentKind::Mod | ContentKind::Modpack)
    }

    /// 该类内容在实例目录中的落盘子目录；整合包不适用（返回 `None`）
    pub fn install_dir(self) -> Option<&'static str> {
        match self {
            ContentKind::Mod => Some("mods"),
            ContentKind::Resourcepack => Some("resourcepacks"),
            ContentKind::Shader => Some("shaderpacks"),
            ContentKind::Map => Some("saves"),
            ContentKind::Modpack => None,
        }
    }

    /// UI 展示名
    pub fn label(self) -> &'static str {
        match self {
            ContentKind::Mod => "模组",
            ContentKind::Modpack => "整合包",
            ContentKind::Resourcepack => "资源包",
            ContentKind::Shader => "光影",
            ContentKind::Map => "地图",
        }
    }
}

/// 整合包安装请求（随实例创建向导一并提交，后端在原版+加载器安装后应用）
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ModpackRequest {
    pub source: ContentSource,
    /// 所选的整合包版本 id
    pub version_id: String,
}

/// 搜索命中条目（跨源统一形态）
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ContentHit {
    pub id: String,
    /// 短链 slug；缺失时回退为 id
    pub slug: String,
    pub title: String,
    pub description: String,
    pub author: String,
    pub icon_url: Option<String>,
    pub downloads: u64,
    pub follows: u64,
    pub categories: Vec<String>,
    /// 支持的游戏版本
    pub game_versions: Vec<String>,
    pub date_modified: String,
    pub project_type: String,
    pub source: ContentSource,
}

/// 一页搜索结果
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ContentPage {
    pub hits: Vec<ContentHit>,
    pub offset: u32,
    pub limit: u32,
    pub total_hits: u64,
    /// 是否还有下一页（供无感滚动判断是否继续加载）
    pub has_more: bool,
}

/// 远程项目展示资料（实例已安装内容匹配用）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceProjectProfile {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub icon_url: Option<String>,
    pub preview_url: Option<String>,
    pub authors: Vec<String>,
    pub tags: Vec<String>,
    pub url: String,
}

/// 某个版本可下载的文件
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ContentFile {
    pub url: String,
    pub filename: String,
    pub size: u64,
    pub sha1: Option<String>,
    #[serde(default)]
    pub sha512: Option<String>,
    /// 是否为该版本的主文件
    pub primary: bool,
}

/// 版本声明的依赖
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ContentDependency {
    pub version_id: Option<String>,
    pub project_id: Option<String>,
    pub file_name: Option<String>,
    /// required / optional / incompatible / embedded
    pub dependency_type: String,
}

/// 项目的一个具体版本
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ContentVersion {
    pub id: String,
    pub project_id: String,
    /// 版本标题（Modrinth 的 `name`）
    pub name: String,
    /// 版本号（Modrinth 的 `version_number`）
    pub version_number: String,
    /// release / beta / alpha
    pub version_type: String,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub date_published: String,
    pub downloads: u64,
    pub files: Vec<ContentFile>,
    /// 无法自动下载时的明确说明（例如 CurseForge 禁止第三方分发）。
    pub download_unavailable_reason: Option<String>,
    pub dependencies: Vec<ContentDependency>,
    /// 所属项目标题（批量/单条查询时可能缺失）
    pub project_title: Option<String>,
    pub icon_url: Option<String>,
    pub source: ContentSource,
}

impl ContentVersion {
    /// 主文件：优先 `primary`，否则取第一个
    pub fn primary_file(&self) -> Option<&ContentFile> {
        self.files
            .iter()
            .find(|f| f.primary)
            .or_else(|| self.files.first())
    }
}

/// 依赖解析产出的「待安装文件」扁平化清单
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct InstallFile {
    pub project_id: Option<String>,
    pub version_id: String,
    /// 展示名（通常为版本名）
    pub title: String,
    pub filename: String,
    pub url: String,
    pub size: u64,
    pub sha1: Option<String>,
    pub kind: ContentKind,
    /// 是否默认勾选：用户所选版本与必需依赖为 true，可选依赖为 false
    pub required: bool,
}

impl InstallFile {
    pub fn from_version(
        version: &ContentVersion,
        kind: ContentKind,
        required: bool,
    ) -> Option<Self> {
        let file = version.primary_file()?;
        Some(Self {
            project_id: Some(version.project_id.clone()),
            version_id: version.id.clone(),
            title: if version.name.is_empty() {
                version.version_number.clone()
            } else {
                version.name.clone()
            },
            filename: file.filename.clone(),
            url: file.url.clone(),
            size: file.size,
            sha1: file.sha1.clone(),
            kind,
            required,
        })
    }
}

// | 内容源分发 |

/// 校验来源是否可用（未接入的来源直接给出可读错误）
async fn ensure_available(source: ContentSource) -> Result<()> {
    if let Some(reason) = source.unavailable_reason().await {
        bail!("{reason}");
    }
    Ok(())
}

/// 搜索内容（分页）
#[allow(clippy::too_many_arguments)]
pub async fn search(
    source: ContentSource,
    kind: ContentKind,
    query: Option<String>,
    game_version: Option<String>,
    loader: Option<String>,
    sort: Option<String>,
    offset: Option<u32>,
    limit: Option<u32>,
) -> Result<ContentPage> {
    ensure_available(source).await?;
    match source {
        ContentSource::Modrinth => {
            modrinth::search(
                kind,
                &query.unwrap_or_default(),
                game_version,
                loader,
                sort,
                offset,
                limit,
            )
            .await
        }
        ContentSource::CurseForge => {
            curseforge::search(
                kind,
                &query.unwrap_or_default(),
                game_version,
                loader,
                sort,
                offset,
                limit,
            )
            .await
        }
    }
}

/// 列出某项目的全部可下载版本（可按游戏版本 / 加载器过滤）
pub async fn list_versions(
    source: ContentSource,
    kind: ContentKind,
    project_id: String,
    game_version: Option<String>,
    loader: Option<String>,
) -> Result<Vec<ContentVersion>> {
    ensure_available(source).await?;
    match source {
        ContentSource::Modrinth => {
            modrinth::list_versions(kind, &project_id, game_version, loader).await
        }
        ContentSource::CurseForge => {
            curseforge::list_versions(kind, &project_id, game_version, loader).await
        }
    }
}

/// 读取单个版本的详情
pub async fn get_version(source: ContentSource, version_id: String) -> Result<ContentVersion> {
    ensure_available(source).await?;
    match source {
        ContentSource::Modrinth => modrinth::get_version(&version_id).await,
        ContentSource::CurseForge => curseforge::get_version(&version_id).await,
    }
}

// | 依赖递归解析 |

/// 解析指定版本的依赖链，产出可直接安装的扁平文件清单（不含所选文件本身）。
///
/// - 仅处理 `required`（`include_optional` 为真时一并处理 `optional`）；
/// - `incompatible` / `embedded` 一律跳过（后者已内嵌于主文件）；
/// - 以项目 id 为 visited 集合去环，避免前置互相依赖时死循环；
/// - 批量按 version id 查询，减少请求数。
pub async fn resolve_dependencies(
    source: ContentSource,
    kind: ContentKind,
    version_id: String,
    game_version: Option<String>,
    loader: Option<String>,
    include_optional: bool,
) -> Result<Vec<InstallFile>> {
    ensure_available(source).await?;
    match source {
        ContentSource::Modrinth => {
            modrinth::resolve_dependencies(
                kind,
                &version_id,
                game_version,
                loader,
                include_optional,
            )
            .await
        }
        ContentSource::CurseForge => {
            curseforge::resolve_dependencies(
                kind,
                &version_id,
                game_version,
                loader,
                include_optional,
            )
            .await
        }
    }
}
