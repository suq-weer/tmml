use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{anyhow, bail, Context, Result};
use time::OffsetDateTime;

use crate::appfile::dirs;

/// 串行化启动注册与删除，避免实例通过启动预检后立即被删除。
pub(crate) static LIFECYCLE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 实例注册表条目（轻量索引），持久化于 .minecraft/tmml_instances.json
///
/// 实例唯一标识 `id` 即其实例目录名（＝清洗后的实例名，如 `versions/<id>`），
/// 与 `version_id` 相互独立：同一 Minecraft 版本可用不同名称安装多个实例并共存。
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct MinecraftInstance {
    pub id: String,
    #[serde(rename = "versionId")]
    pub version_id: String,
    pub name: String,
    pub path: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
}

/// 实例配置
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct InstanceConfig {
    /// 启动命令前缀，对接未来启动模块（插在 java 之前）
    #[serde(default)]
    pub launch_command_prefix: Vec<String>,
    /// 启动命令后缀（追加在游戏参数之后）
    #[serde(default)]
    pub launch_command_suffix: Vec<String>,
    /// java 可执行程序路径（为空时使用 PATH 上的 java）
    #[serde(default)]
    pub java_path: Option<String>,
    #[serde(default)]
    pub jvm_args: Vec<String>,
    #[serde(default)]
    pub game_args: Vec<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

/// 实例完整信息，持久化于 versions/<dir>/tmml_instance.json
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct InstanceInfo {
    pub id: String,
    pub version_id: String,
    pub name: String,
    pub path: String,
    pub created_at: String,
    pub config: InstanceConfig,
}

/// 将实例名称清洗为安全的目录名（剔除非法路径字符）；清洗后为空返回空串
pub fn sanitize_dir_name(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| {
            !matches!(
                c,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' | '\n' | '\r' | '\t'
            )
        })
        .collect();
    let s = s.trim().to_string();
    if s.is_empty() || s == "." || s == ".." {
        String::new()
    } else {
        s
    }
}

fn registry_file() -> Result<PathBuf> {
    Ok(dirs::dot_minecraft()?.join("tmml_instances.json"))
}

fn instance_config_file(dir_name: &str) -> Result<PathBuf> {
    Ok(dirs::dot_minecraft()?
        .join("versions")
        .join(dir_name)
        .join("tmml_instance.json"))
}

/// 读取已存在实例配置文件中的 created_at（不存在/解析失败返回 None）
fn load_existing_created_at(dir_name: &str) -> Option<String> {
    let path = instance_config_file(dir_name).ok()?;
    if !path.exists() {
        return None;
    }
    let data = fs::read_to_string(path).ok()?;
    serde_json::from_str::<InstanceInfo>(&data)
        .ok()
        .map(|info| info.created_at)
}

/// 将注册表中的 path（形如 `versions/<dir>`）归一化为目录名，非法/越界返回 None
fn dir_of_path(path: &str) -> Option<String> {
    path.strip_prefix("versions/")
        .map(|s| s.to_string())
        .filter(|d| !d.is_empty() && !d.contains('/') && !d.contains('\\') && d != "..")
}

/// 解析实例所在的目录名：实例 id 即其目录名，注册表按 id 匹配并取其中记录的目录；
/// 找不到注册记录时，若标识本身是合法目录名则原样使用（适用于实例文件在、注册表缺失的修复场景）。
fn resolve_dir(instance_id: &str) -> String {
    load_registry()
        .ok()
        .and_then(|registry| registry.into_iter().find(|i| i.id == instance_id))
        .and_then(|i| dir_of_path(&i.path))
        .unwrap_or_else(|| instance_id.to_string())
}

fn load_registry() -> Result<Vec<MinecraftInstance>> {
    let path = registry_file()?;
    if !path.exists() {
        return Ok(Vec::new());
    }
    let data = fs::read_to_string(&path)?;
    serde_json::from_str(&data).context("解析 tmml_instances.json 失败")
}

fn save_registry(instances: &[MinecraftInstance]) -> Result<()> {
    let path = registry_file()?;
    let data = serde_json::to_string_pretty(instances)?;
    fs::write(&path, data)?;
    Ok(())
}

/// 下载安装完成后创建实例（同名目录即视为对同一实例的更新/重装）：写实例配置文件 + 更新注册表
/// 实例配置与全局默认配置合并（实例非空则用实例，否则用全局默认托底）
/// `dir_name` 为实例文件所在目录名（＝实例名或版本号），同时作为实例唯一标识，
/// 因此同一版本可安装多个名称互异的实例而不会相互覆盖。
pub fn create(
    version_id: &str,
    name: Option<String>,
    config: Option<InstanceConfig>,
    defaults: &InstanceConfig,
    dir_name: &str,
) -> Result<InstanceInfo> {
    let mut registry = load_registry()?;

    let instance_name = name.unwrap_or_else(|| version_id.to_string());
    let config = merge_with_defaults(config.unwrap_or_default(), defaults);

    // 重装同名实例时保留原始创建时间，避免被刷新为当前时间
    let created_at =
        load_existing_created_at(dir_name).unwrap_or_else(|| OffsetDateTime::now_utc().to_string());
    let info = InstanceInfo {
        id: dir_name.to_string(),
        version_id: version_id.to_string(),
        name: instance_name.clone(),
        path: format!("versions/{}", dir_name),
        created_at: created_at.clone(),
        config,
    };

    // 写入实例配置文件（与 <version>.jar 同级）
    let config_path = instance_config_file(dir_name)?;
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&config_path, serde_json::to_string_pretty(&info)?)?;

    // 更新注册表：以目录名（实例 id）为准，同一目录视为同一实例（更新而非新建）
    let entry = MinecraftInstance {
        id: dir_name.to_string(),
        version_id: version_id.to_string(),
        name: instance_name,
        path: format!("versions/{}", dir_name),
        created_at,
    };
    match registry.iter_mut().find(|i| i.id == entry.id) {
        Some(existing) => *existing = entry,
        None => registry.push(entry),
    }
    save_registry(&registry)?;

    tracing::info!(version_id, dir_name, "已创建/更新 Minecraft 实例");
    Ok(info)
}

/// 读取实例完整信息（含配置），不存在返回 None。`instance_id` 即实例目录名。
pub fn get(instance_id: &str) -> Result<Option<InstanceInfo>> {
    let dir = resolve_dir(instance_id);
    let path = instance_config_file(&dir)?;
    if !path.exists() {
        return Ok(None);
    }
    let data = fs::read_to_string(&path)?;
    serde_json::from_str(&data)
        .context("解析 tmml_instance.json 失败")
        .map(Some)
}

/// 更新实例名称与配置，并同步到配置文件与注册表（配置同样用全局默认托底）
pub fn update(
    instance_id: &str,
    name: Option<String>,
    config: Option<InstanceConfig>,
    defaults: &InstanceConfig,
) -> Result<InstanceInfo> {
    let mut info = get(instance_id)?.ok_or_else(|| anyhow!("实例 {} 不存在", instance_id))?;
    if let Some(name) = name {
        if !name.trim().is_empty() {
            info.name = name.trim().to_string();
        }
    }
    if let Some(config) = config {
        info.config = merge_with_defaults(config, defaults);
    }

    let dir = resolve_dir(instance_id);
    let config_path = instance_config_file(&dir)?;
    fs::write(&config_path, serde_json::to_string_pretty(&info)?)?;

    let mut registry = load_registry()?;
    if let Some(entry) = registry.iter_mut().find(|i| i.id == instance_id) {
        entry.name = info.name.clone();
    }
    save_registry(&registry)?;
    Ok(info)
}

/// 删除已注册实例：只允许 versions 的直接子目录，拒绝符号链接和路径穿越。
/// 先移入隔离目录并写注册表；注册表写入失败时还原目录。
pub fn delete(instance_id: &str) -> Result<()> {
    delete_at(instance_id, &dirs::dot_minecraft()?)
}

fn delete_at(instance_id: &str, root: &Path) -> Result<()> {
    let registry_path = root.join("tmml_instances.json");
    let mut registry: Vec<MinecraftInstance> =
        serde_json::from_str(&fs::read_to_string(&registry_path)?)?;
    let entry = registry
        .iter()
        .find(|i| i.id == instance_id)
        .ok_or_else(|| anyhow!("实例 {} 不存在", instance_id))?;
    let dir = dir_of_path(&entry.path)
        .filter(|d| is_safe_dir_name(d))
        .ok_or_else(|| anyhow!("实例目录不合法"))?;
    let versions = root.join("versions");
    let target = versions.join(&dir);
    let metadata = match fs::symlink_metadata(&target) {
        Ok(metadata) => Some(metadata),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let mut staged = None;
    if let Some(metadata) = metadata {
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            bail!("实例目录不是普通目录，拒绝删除");
        }
        if target.canonicalize()?.parent() != Some(versions.canonicalize()?.as_path()) {
            bail!("实例目录越界，拒绝删除");
        }
        let quarantine = versions.join(format!(
            ".tmml-delete-{}",
            OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        fs::rename(&target, &quarantine).context("移动实例目录失败，请检查是否被占用")?;
        staged = Some(quarantine);
    }
    registry.retain(|i| i.id != instance_id);
    if let Err(error) = fs::write(&registry_path, serde_json::to_string_pretty(&registry)?) {
        if let Some(ref quarantine) = staged {
            fs::rename(quarantine, &target).context("保存注册表失败且实例目录还原失败")?;
        }
        return Err(error.into());
    }
    if let Some(quarantine) = staged {
        fs::remove_dir_all(&quarantine)
            .with_context(|| format!("实例已移除，但残留目录清理失败：{}", quarantine.display()))?;
    }
    Ok(())
}

/// 列出全部实例（注册表条目）
pub fn list() -> Result<Vec<MinecraftInstance>> {
    load_registry()
}

/// 实例图标文件名（置于 `versions/<dir>/` 下）。
///
/// 扩展名恒为 `.png`（读取方按固定路径查找），但实际内容也可能是 JPEG / WebP 等
/// 格式（例如整合包图标只提供原图），因此读取时按魔数嗅探真实 MIME。
pub const INSTANCE_ICON_FILE: &str = "tmml_instance_icon.png";

/// 实例图标体积上限：避免把超大图片写进实例目录（Modrinth 图标通常在数百 KB 内）
const MAX_INSTANCE_ICON_BYTES: usize = 4 * 1024 * 1024;

/// 目录名是否可安全用作实例目录（挡掉路径穿越与空名）
fn is_safe_dir_name(dir_name: &str) -> bool {
    !dir_name.is_empty()
        && !dir_name.contains('/')
        && !dir_name.contains('\\')
        && !dir_name.contains("..")
}

/// 按魔数判断图片 MIME；不是已知图片格式时返回 None
fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"BM") {
        return Some("image/bmp");
    }
    None
}

/// 读取实例目录下的图标 `versions/<dir>/tmml_instance_icon.png`，转为 base64 data URL；不存在返回 None
pub fn get_instance_icon(dir_name: &str) -> Result<Option<String>> {
    // 防止路径穿越
    if !is_safe_dir_name(dir_name) {
        return Ok(None);
    }
    let path = dirs::dot_minecraft()?
        .join("versions")
        .join(dir_name)
        .join(INSTANCE_ICON_FILE);
    if !path.exists() {
        return Ok(None);
    }
    use base64::{engine::general_purpose, Engine as _};
    let data = fs::read(&path)?;
    // 文件名是固定约定，真实格式以字节为准
    let mime = image_mime(&data).unwrap_or("image/png");
    Ok(Some(format!(
        "data:{};base64,{}",
        mime,
        general_purpose::STANDARD.encode(data)
    )))
}

/// 把图标字节写入指定实例目录（覆盖已有图标），供下载流程直接落盘。
///
/// 只接受能被魔数识别为图片、且体积不超限的字节，避免把错误页 / 超大文件写进实例目录。
pub fn write_instance_icon(game_dir: &Path, bytes: &[u8]) -> Result<()> {
    if bytes.is_empty() {
        bail!("图标内容为空");
    }
    if bytes.len() > MAX_INSTANCE_ICON_BYTES {
        bail!(
            "图标体积过大（{} 字节，上限 {} 字节）",
            bytes.len(),
            MAX_INSTANCE_ICON_BYTES
        );
    }
    if image_mime(bytes).is_none() {
        bail!("图标不是受支持的图片格式");
    }
    fs::create_dir_all(game_dir)
        .with_context(|| format!("创建实例目录 {} 失败", game_dir.display()))?;
    let path = game_dir.join(INSTANCE_ICON_FILE);
    fs::write(&path, bytes).with_context(|| format!("写入实例图标 {} 失败", path.display()))?;
    tracing::info!(icon = %path.display(), "已写入实例图标");
    Ok(())
}

/// 实例目录：`.minecraft/versions/<dir>`（内容安装需据此定位 mods / resourcepacks 等)
pub fn game_dir(instance_id: &str) -> Result<PathBuf> {
    Ok(dirs::dot_minecraft()?
        .join("versions")
        .join(resolve_dir(instance_id)))
}

/// 加载器探测用的最小 version JSON 视图
#[derive(serde::Deserialize)]
struct LoaderProbe {
    #[serde(default)]
    libraries: Vec<LoaderProbeLib>,
}

#[derive(serde::Deserialize)]
struct LoaderProbeLib {
    #[serde(default)]
    name: String,
}

/// 探测实例实际安装的模组加载器；纯净原版返回 `None`。
///
/// 加载器安装后会把库签名合并写入 `versions/<dir>/<version_id>.json`，因此读取其中
/// libraries 的名称即可判断，无需改动注册表 schema，对历史实例同样有效。
pub fn detect_loader(instance_id: &str) -> Option<String> {
    let info = get(instance_id).ok()??;
    let path = game_dir(instance_id)
        .ok()?
        .join(format!("{}.json", info.version_id));
    let text = fs::read_to_string(path).ok()?;
    let probe: LoaderProbe = serde_json::from_str(&text).ok()?;
    loader_from_libraries(&probe).map(str::to_owned)
}

fn loader_from_libraries(probe: &LoaderProbe) -> Option<&'static str> {
    for lib in &probe.libraries {
        let mut parts = lib.name.split(':');
        match (parts.next(), parts.next(), parts.next()) {
            (Some("net.fabricmc"), Some("fabric-loader"), Some(_)) => return Some("fabric"),
            (Some("org.quiltmc"), Some("quilt-loader"), Some(_)) => return Some("quilt"),
            (Some("net.minecraftforge"), Some("forge"), Some(_)) => return Some("forge"),
            (Some("net.neoforged"), Some("neoforge" | "forge"), Some(_)) => {
                return Some("neoforge")
            }
            _ => {}
        }
    }
    None
}

#[test]
fn loader_detection_uses_loader_artifact_coordinates() {
    for (name, expected) in [
        ("net.fabricmc:fabric-loader:0.16.0", Some("fabric")),
        ("org.quiltmc:quilt-loader:0.28.0", Some("quilt")),
        ("net.minecraftforge:forge:1.20.1-47.3.0", Some("forge")),
        ("net.neoforged:neoforge:21.1.1", Some("neoforge")),
        ("net.minecraftforge:mergetool:1.0", None),
    ] {
        let probe = LoaderProbe {
            libraries: vec![LoaderProbeLib {
                name: name.to_owned(),
            }],
        };
        assert_eq!(loader_from_libraries(&probe), expected);
    }
}

/// 实例内容来源记录：记录整合包安装与用户主动添加的路径。
///
/// 旧版本实例没有该文件时，仅以整合包安装时唯一写入的图标文件 `tmml_instance_icon.png`
/// 作为「旧版整合包」的正向标记；没有任何标记的旧实例视为无法可靠判断，绝不默认锁住。
pub const CONTENT_SOURCES_FILE: &str = "tmml_content_sources.json";
const CONTENT_SOURCES_VERSION: u32 = 1;
const MAX_CONTENT_SOURCES_BYTES: u64 = 4 * 1024 * 1024;
static CONTENT_SOURCES_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContentSources {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub is_modpack: bool,
    /// 整合包安装/覆盖写入的 mods、resourcepacks 相对路径（POSIX，如 `mods/foo.jar`）
    #[serde(default)]
    pub modpack_paths: Vec<String>,
    /// 用户通过启动器主动安装而解锁的路径；与 modpack_paths 冲突时以用户为准
    #[serde(default)]
    pub user_paths: Vec<String>,
}

fn legacy_modpack_marker(game_dir: &Path) -> bool {
    fs::symlink_metadata(game_dir.join(INSTANCE_ICON_FILE))
        .map(|m| !m.file_type().is_symlink() && m.is_file())
        .unwrap_or(false)
}

/// 旧版整合包没有内容来源记录时的补充识别：只接受解压 mods/resourcepacks 后的 modpack
/// 清单文件或明确的整合包安装标记文件，不把普通实例一概锁住。
fn legacy_pack_manifest_marker(game_dir: &Path) -> bool {
    let candidates = [
        game_dir.join("modrinth.index.json"),
        game_dir.join("manifest.json"),
        game_dir.join("minecraftinstance.json"),
        game_dir.join("tmml_modpack.json"),
    ];
    candidates.iter().any(|path| {
        fs::symlink_metadata(path)
            .map(|m| !m.file_type().is_symlink() && m.is_file())
            .unwrap_or(false)
    })
}

/// 规范化内容相对路径：必须是实例内 mods/ 或 resourcepacks/ 下的安全 POSIX 子路径。
/// 拒绝绝对路径、反斜杠、盘符、NUL、空段与 `..`。
pub fn normalize_content_path(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.starts_with('/')
        || raw.contains('\\')
        || raw.contains('\0')
        || raw.contains(':')
    {
        return None;
    }
    let segments: Vec<&str> = raw.split('/').collect();
    if segments.len() < 2 || !matches!(segments[0], "mods" | "resourcepacks" | "shaderpacks") {
        return None;
    }
    if segments
        .iter()
        .any(|s| s.is_empty() || *s == "." || *s == "..")
    {
        return None;
    }
    Some(segments.join("/"))
}

fn is_provenance_path(path: &str) -> bool {
    matches!(path.split('/').next(), Some("mods" | "resourcepacks"))
}

fn normalized_path_set(paths: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = paths
        .into_iter()
        .filter_map(|p| normalize_content_path(&p))
        .filter(|p| is_provenance_path(p))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// 读取实例目录下的来源记录。文件不存在或损坏时回退到旧版整合包标记；
/// 普通旧实例（无图标标记）判定为 `is_modpack = false`，不会被锁住。
pub fn read_content_sources_in(game_dir: &Path) -> ContentSources {
    let path = game_dir.join(CONTENT_SOURCES_FILE);
    if let Ok(meta) = fs::symlink_metadata(&path) {
        if !meta.file_type().is_symlink()
            && meta.is_file()
            && meta.len() <= MAX_CONTENT_SOURCES_BYTES
        {
            if let Ok(text) = fs::read_to_string(&path) {
                if let Ok(mut sources) = serde_json::from_str::<ContentSources>(&text) {
                    sources.version = CONTENT_SOURCES_VERSION;
                    sources.modpack_paths = normalized_path_set(sources.modpack_paths);
                    sources.user_paths = normalized_path_set(sources.user_paths);
                    return sources;
                }
            }
        }
    }
    // 旧实例只有图标这一处正向标记时按旧整合包保守锁定；没有任何标记的旧实例
    // 属于无法可靠判断的情况，不视为整合包、也不默认锁住。
    ContentSources {
        version: CONTENT_SOURCES_VERSION,
        is_modpack: legacy_modpack_marker(game_dir) || legacy_pack_manifest_marker(game_dir),
        ..ContentSources::default()
    }
}

fn write_content_sources_in(game_dir: &Path, sources: &ContentSources) -> Result<()> {
    let meta = fs::symlink_metadata(game_dir)
        .with_context(|| format!("实例目录不可用：{}", game_dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        bail!("实例目录不是普通目录");
    }
    let path = game_dir.join(CONTENT_SOURCES_FILE);
    if let Ok(meta) = fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            bail!("内容来源记录不是普通文件");
        }
    }
    let data = serde_json::to_vec_pretty(sources)?;
    if data.len() as u64 > MAX_CONTENT_SOURCES_BYTES {
        bail!("内容来源记录过大");
    }
    let temp = game_dir.join(format!(
        ".tmml_content_sources.{}.{}.tmp",
        std::process::id(),
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::write(&temp, &data).with_context(|| format!("写入内容来源记录失败：{}", temp.display()))?;
    if let Err(error) = fs::rename(&temp, &path) {
        let _ = fs::remove_file(&temp);
        return Err(error).with_context(|| format!("保存内容来源记录失败：{}", path.display()));
    }
    Ok(())
}

/// 判断某个已安装条目是否被整合包锁定：mods / resourcepacks 受保护；
/// 只有用户主动安装的 mods（user_paths）解锁，resourcepacks 即便经启动器
/// 手动添加也保持锁定；其它分类与非整合包实例一律不锁。
pub fn content_path_locked(sources: &ContentSources, category: &str, path: &str) -> bool {
    if !matches!(category, "mods" | "resourcepacks") || !sources.is_modpack {
        return false;
    }
    if category == "mods" && sources.user_paths.iter().any(|p| p == path) {
        return false;
    }
    true
}

/// 供替换/删除前校验：`path` 为相对实例目录的 POSIX 路径（如 `mods/foo.jar`）。
pub fn is_locked_path(instance_id: &str, path: &str) -> Result<bool> {
    let Some(normalized) = normalize_content_path(path) else {
        return Ok(false);
    };
    let category = normalized.split('/').next().unwrap_or("");
    let dir = game_dir(instance_id)?;
    Ok(content_path_locked(
        &read_content_sources_in(&dir),
        category,
        &normalized,
    ))
}

pub fn is_modpack_instance(instance_id: &str) -> Result<bool> {
    Ok(read_content_sources_in(&game_dir(instance_id)?).is_modpack)
}

/// 由整合包 apply 在实例目录写入来源记录；此时实例可能尚未注册，因此直接接收 game_dir。
pub fn mark_modpack_installed(game_dir: &Path, paths: &[String]) -> Result<()> {
    let _guard = CONTENT_SOURCES_LOCK
        .lock()
        .map_err(|e| anyhow!("内容来源记录锁失败：{e}"))?;
    let mut sources = read_content_sources_in(game_dir);
    sources.version = CONTENT_SOURCES_VERSION;
    sources.is_modpack = true;
    let mut modpack_paths = normalized_path_set(sources.modpack_paths);
    // 整合包重装/覆盖只重置整合包刚写入的路径：用户主动加入的 mods 解锁记录
    // 必须保留（除非同名路径被整合包重新覆盖），避免重装后丢失用户来源。
    for raw in paths {
        if let Some(path) = normalize_content_path(raw) {
            if !is_provenance_path(&path) {
                continue;
            }
            sources.user_paths.retain(|p| p != &path);
            modpack_paths.push(path);
        }
    }
    modpack_paths.sort();
    modpack_paths.dedup();
    sources.modpack_paths = modpack_paths;
    write_content_sources_in(game_dir, &sources)
}

fn record_user_paths_in(game_dir: &Path, paths: &[String]) -> Result<()> {
    let _guard = CONTENT_SOURCES_LOCK
        .lock()
        .map_err(|e| anyhow!("内容来源记录锁失败：{e}"))?;
    let mut sources = read_content_sources_in(game_dir);
    sources.version = CONTENT_SOURCES_VERSION;
    for raw in paths {
        if let Some(path) = normalize_content_path(raw) {
            if !path.starts_with("mods/") {
                continue;
            }
            sources.modpack_paths.retain(|p| p != &path);
            sources.user_paths.push(path);
        }
    }
    sources.user_paths.sort();
    sources.user_paths.dedup();
    write_content_sources_in(game_dir, &sources)
}

/// 普通内容安装成功后由 content/install.rs 调用：仅标记用户主动安装的 mods
/// 路径（相对实例目录 POSIX，如 `mods/foo.jar`）为解锁；资源包在整合包里仍锁定，
/// 整合包应用路径不得调用本函数。
pub fn record_user_installed_paths(instance_id: &str, paths: &[String]) -> Result<()> {
    get(instance_id)?.ok_or_else(|| anyhow!("实例 {} 不存在", instance_id))?;
    record_user_paths_in(&game_dir(instance_id)?, paths)
}

/// 实例内容上下文：供前端列表中请求远程匹配、判断整合包来源时使用。
#[derive(serde::Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstanceContentContext {
    pub game_version: String,
    pub loader: Option<String>,
    pub is_modpack: bool,
}

pub fn content_context(instance_id: &str) -> Result<InstanceContentContext> {
    let info = get(instance_id)?.ok_or_else(|| anyhow!("实例 {} 不存在", instance_id))?;
    Ok(InstanceContentContext {
        game_version: info.version_id,
        loader: detect_loader(instance_id),
        is_modpack: is_modpack_instance(instance_id)?,
    })
}

/// 实例摘要（附带加载器探测结果），供「附加项安装向导」选择目标实例
#[derive(serde::Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct InstanceSummary {
    pub id: String,
    pub version_id: String,
    pub name: String,
    pub path: String,
    pub created_at: String,
    /// `"fabric"` / `"neoforge"`；纯净原版为 `None`
    pub loader: Option<String>,
}

/// 列出全部实例并附带加载器探测结果（一次调用返回，避免前端逐实例查询）
pub fn list_detailed() -> Result<Vec<InstanceSummary>> {
    Ok(list()?
        .into_iter()
        .map(|i| {
            let loader = detect_loader(&i.id);
            InstanceSummary {
                id: i.id,
                version_id: i.version_id,
                name: i.name,
                path: i.path,
                created_at: i.created_at,
                loader,
            }
        })
        .collect())
}

/// 实例配置与全局默认托底合并：数组字段实例非空则用实例，否则用全局默认；分辨率为实例 or 全局默认
fn merge_with_defaults(config: InstanceConfig, defaults: &InstanceConfig) -> InstanceConfig {
    let pick = |instance: Vec<String>, default: &Vec<String>| {
        if instance.is_empty() {
            default.clone()
        } else {
            instance
        }
    };
    InstanceConfig {
        launch_command_prefix: pick(
            config.launch_command_prefix,
            &defaults.launch_command_prefix,
        ),
        launch_command_suffix: pick(
            config.launch_command_suffix,
            &defaults.launch_command_suffix,
        ),
        java_path: config.java_path.or_else(|| defaults.java_path.clone()),
        jvm_args: pick(config.jvm_args, &defaults.jvm_args),
        game_args: pick(config.game_args, &defaults.game_args),
        width: config.width.or(defaults.width),
        height: config.height.or(defaults.height),
    }
}

#[cfg(test)]
mod deletion_tests {
    use super::*;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(path: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "tmml-delete-test-{}-{}",
                std::process::id(),
                OffsetDateTime::now_utc().unix_timestamp_nanos()
            ));
            fs::create_dir_all(root.join("versions/world/saves")).unwrap();
            fs::create_dir_all(root.join("assets")).unwrap();
            fs::write(root.join("versions/world/saves/level.dat"), "test world").unwrap();
            fs::write(root.join("assets/shared"), "shared asset").unwrap();
            let entries = vec![MinecraftInstance {
                id: "world".into(),
                name: "World".into(),
                version_id: "1.21.1".into(),
                path: path.into(),
                created_at: String::new(),
            }];
            fs::write(
                root.join("tmml_instances.json"),
                serde_json::to_string(&entries).unwrap(),
            )
            .unwrap();
            Self(root)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn deletes_only_registered_instance_and_keeps_shared_assets() {
        let fixture = Fixture::new("versions/world");
        delete_at("world", &fixture.0).unwrap();
        assert!(!fixture.0.join("versions/world").exists());
        assert!(fixture.0.join("assets/shared").exists());
        let registry: Vec<MinecraftInstance> = serde_json::from_str(
            &fs::read_to_string(fixture.0.join("tmml_instances.json")).unwrap(),
        )
        .unwrap();
        assert!(registry.is_empty());
    }

    #[test]
    fn rejects_traversal_and_unregistered_ids() {
        for path in [
            "versions/..",
            "versions/../assets",
            "versions/.",
            "assets",
            "versions/world/saves",
            "versions/\\assets",
        ] {
            let fixture = Fixture::new(path);
            assert!(delete_at("world", &fixture.0).is_err(), "{path}");
            assert!(fixture.0.join("assets/shared").exists());
            assert!(fixture.0.join("versions/world/saves/level.dat").exists());
        }
        let fixture = Fixture::new("versions/world");
        assert!(delete_at("../assets", &fixture.0).is_err());
    }

    #[test]
    fn removes_stale_registry_entry_if_directory_is_already_missing() {
        let fixture = Fixture::new("versions/missing");
        delete_at("world", &fixture.0).unwrap();
        assert!(fixture.0.join("versions/world/saves/level.dat").exists());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_instance_without_touching_target() {
        let fixture = Fixture::new("versions/linked");
        std::os::unix::fs::symlink(fixture.0.join("assets"), fixture.0.join("versions/linked"))
            .unwrap();
        assert!(delete_at("world", &fixture.0).is_err());
        assert!(fixture.0.join("assets/shared").exists());
    }
}

#[cfg(test)]
mod content_source_tests {
    use super::*;

    fn temp_game(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tmml-content-sources-{tag}-{}-{}",
            std::process::id(),
            OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        fs::create_dir_all(dir.join("mods")).unwrap();
        fs::create_dir_all(dir.join("resourcepacks")).unwrap();
        dir
    }

    fn cleanup(dir: &Path) {
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn modpack_locks_mods_and_resourcepacks_but_user_mod_unlocks() {
        let game = temp_game("lock");
        mark_modpack_installed(
            &game,
            &["mods/pack.jar".into(), "resourcepacks/pack.zip".into()],
        )
        .unwrap();
        record_user_paths_in(
            &game,
            &["mods/user.jar".into(), "resourcepacks/user.zip".into()],
        )
        .unwrap();
        let sources = read_content_sources_in(&game);
        assert!(sources.is_modpack);
        assert!(!content_path_locked(&sources, "mods", "mods/user.jar"));
        assert!(content_path_locked(&sources, "mods", "mods/pack.jar"));
        // 资源包由整合包安装或用户手动加入都保持锁定
        assert!(content_path_locked(
            &sources,
            "resourcepacks",
            "resourcepacks/pack.zip"
        ));
        assert!(content_path_locked(
            &sources,
            "resourcepacks",
            "resourcepacks/user.zip"
        ));
        assert!(!content_path_locked(
            &sources,
            "shaderpacks",
            "shaderpacks/x.zip"
        ));
        cleanup(&game);
    }

    #[test]
    fn plain_instance_is_never_locked() {
        let game = temp_game("plain");
        let sources = read_content_sources_in(&game);
        assert!(!sources.is_modpack);
        assert!(!content_path_locked(&sources, "mods", "mods/a.jar"));
        assert!(!content_path_locked(
            &sources,
            "resourcepacks",
            "resourcepacks/a.zip"
        ));
        // 普通旧实例安装用户 mod 只产生来源记录，不会变成整合包
        record_user_paths_in(&game, &["mods/a.jar".into()]).unwrap();
        let after = read_content_sources_in(&game);
        assert!(!after.is_modpack);
        assert!(!content_path_locked(&after, "mods", "mods/a.jar"));
        cleanup(&game);
    }

    #[test]
    fn legacy_icon_is_positive_modpack_marker_and_roundtrips() {
        let game = temp_game("legacy");
        fs::write(game.join(INSTANCE_ICON_FILE), b"png").unwrap();
        let sources = read_content_sources_in(&game);
        assert!(sources.is_modpack);
        assert!(content_path_locked(&sources, "mods", "mods/a.jar"));
        // 记录用户解锁后徽标文件不再影响判定，且来源记录保持
        record_user_paths_in(&game, &["mods/a.jar".into()]).unwrap();
        let after = read_content_sources_in(&game);
        assert!(after.is_modpack);
        assert!(!content_path_locked(&after, "mods", "mods/a.jar"));
        cleanup(&game);
    }

    #[test]
    fn normalize_content_path_rejects_unsafe_paths() {
        for bad in [
            "",
            "/mods/a.jar",
            "mods\\a.jar",
            "../mods/a.jar",
            "mods/../a.jar",
            "mods//a.jar",
            "mods/a\0.jar",
            "C:mods/a.jar",
            "saves/a",
        ] {
            assert!(normalize_content_path(bad).is_none(), "{bad:?}");
        }
        assert_eq!(
            normalize_content_path("mods/a.jar").as_deref(),
            Some("mods/a.jar")
        );
        assert_eq!(
            normalize_content_path("resourcepacks/x/y.zip").as_deref(),
            Some("resourcepacks/x/y.zip")
        );
        assert_eq!(
            normalize_content_path("shaderpacks/s.zip").as_deref(),
            Some("shaderpacks/s.zip")
        );
    }

    #[test]
    fn concurrent_source_updates_do_not_lose_records() {
        let game = temp_game("concurrent");
        let game_a = game.clone();
        let game_b = game.clone();
        let a = std::thread::spawn(move || {
            for i in 0..40 {
                record_user_paths_in(&game_a, &[format!("mods/a{}\u{2e}jar", i)]).unwrap();
            }
        });
        let b = std::thread::spawn(move || {
            for i in 0..40 {
                record_user_paths_in(&game_b, &[format!("mods/b{}\u{2e}jar", i)]).unwrap();
            }
        });
        a.join().unwrap();
        b.join().unwrap();
        let sources = read_content_sources_in(&game);
        assert_eq!(sources.user_paths.len(), 80);
        cleanup(&game);
    }

    #[cfg(unix)]
    #[test]
    fn source_record_rejects_symlink_and_ignores_oversized() {
        use std::os::unix::fs::symlink;
        let game = temp_game("symlink");
        let outside = temp_game("outside");
        let target = outside.join("target.json");
        fs::write(&target, b"{}").unwrap();
        symlink(&target, game.join(CONTENT_SOURCES_FILE)).unwrap();
        let loaded = read_content_sources_in(&game);
        assert!(!loaded.is_modpack);
        write_content_sources_in(
            &game,
            &ContentSources {
                version: 1,
                is_modpack: true,
                ..ContentSources::default()
            },
        )
        .unwrap_err();
        fs::remove_file(game.join(CONTENT_SOURCES_FILE)).unwrap();
        let big = vec![b'a'; (MAX_CONTENT_SOURCES_BYTES + 1) as usize];
        fs::write(game.join(CONTENT_SOURCES_FILE), big).unwrap();
        assert!(!read_content_sources_in(&game).is_modpack);
        cleanup(&game);
        cleanup(&outside);
    }
}
