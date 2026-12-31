//! Parse and apply Modrinth mrpack and CurseForge manifest ZIP packs.
//! Archive declarations, not catalogue tags, are authoritative for Minecraft/loaders.
use super::{curseforge, modrinth, ContentSource, ContentVersion};
use crate::{
    config::MainConfig,
    downloader::{
        core::{self, DownloadPhase, PhaseProgress},
        sources,
    },
};
use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha1::Digest;
use std::{
    collections::HashMap,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

#[derive(Deserialize, Debug, Clone)]
struct ModpackFile {
    path: String,
    #[serde(default)]
    hashes: HashMap<String, String>,
    #[serde(default)]
    env: ModpackEnv,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default, rename = "fileSize")]
    file_size: u64,
}
#[derive(Deserialize, Debug, Clone, Default)]
struct ModpackEnv {
    #[serde(default)]
    client: Option<String>,
}
#[derive(Deserialize, Debug)]
struct ModpackIndex {
    #[serde(default)]
    name: String,
    files: Vec<ModpackFile>,
    dependencies: HashMap<String, String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    #[serde(default)]
    name: String,
    minecraft: ManifestMinecraft,
    files: Vec<ManifestFile>,
    overrides: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestMinecraft {
    version: String,
    mod_loaders: Vec<ManifestLoader>,
}
#[derive(Deserialize)]
struct ManifestLoader {
    id: String,
    #[serde(default)]
    primary: bool,
}
#[derive(Deserialize)]
struct ManifestFile {
    #[serde(rename = "projectID")]
    project_id: u64,
    #[serde(rename = "fileID")]
    file_id: u64,
    required: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModpackMetadata {
    pub mc_version: String,
    pub loader: String,
    pub loader_version: String,
    pub name: String,
    pub warnings: Vec<String>,
}
pub struct PreparedPack {
    pub info: ModpackMetadata,
    files: Vec<ModpackFile>,
    bytes: Vec<u8>,
    prefixes: Vec<String>,
    source: ContentSource,
    project_id: String,
}

fn sanitize_rel_path(raw: &str) -> Result<PathBuf> {
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains('\0') {
        bail!("整合包路径不是安全相对路径: {raw}");
    }
    let mut out = PathBuf::new();
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." || segment.contains(':') {
            bail!("整合包路径越界或包含盘符: {raw}");
        }
        out.push(segment);
    }
    if out.as_os_str().is_empty() {
        bail!("整合包路径为空");
    }
    Ok(out)
}
// Reject existing symlinks too: lexical ZIP checks alone do not contain writes.
fn safe_destination(root: &Path, raw: &str) -> Result<PathBuf> {
    let rel = sanitize_rel_path(raw)?;
    let mut dest = root.to_path_buf();
    if std::fs::symlink_metadata(&dest).is_ok_and(|m| m.file_type().is_symlink()) {
        bail!("实例目录不能为符号链接");
    }
    for part in rel.components() {
        dest.push(part);
        if std::fs::symlink_metadata(&dest).is_ok_and(|m| m.file_type().is_symlink()) {
            bail!("整合包目标路径包含符号链接: {raw}");
        }
    }
    Ok(dest)
}
fn check_cancel(cancel: Option<&AtomicBool>) -> Result<()> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        bail!("安装已取消");
    }
    Ok(())
}
fn loader_info(
    mc: String,
    loaders: Vec<(String, String)>,
    name: String,
) -> Result<ModpackMetadata> {
    if mc.trim().is_empty() {
        bail!("整合包缺少 Minecraft 精确版本");
    }
    if loaders.len() != 1 {
        bail!("整合包必须声明唯一的加载器与精确版本");
    }
    let (loader, loader_version) = loaders.into_iter().next().unwrap();
    if !matches!(loader.as_str(), "fabric" | "neoforge") {
        bail!("暂不支持整合包加载器 {loader}，仅支持 Fabric / NeoForge");
    }
    if !loader_version
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_digit)
        || loader_version.contains(['*', '>', '<', '=', ' ', '|', '^', '~'])
    {
        bail!("整合包未声明精确加载器版本");
    }
    Ok(ModpackMetadata {
        mc_version: mc,
        loader,
        loader_version,
        name,
        warnings: vec![],
    })
}
fn parse_mrpack(text: &str) -> Result<(ModpackMetadata, Vec<ModpackFile>)> {
    let index: ModpackIndex =
        serde_json::from_str(text).context("解析 modrinth.index.json 失败")?;
    let loaders = [
        ("fabric-loader", "fabric"),
        ("neoforge", "neoforge"),
        ("forge", "forge"),
        ("quilt-loader", "quilt"),
    ]
    .into_iter()
    .filter_map(|(key, kind)| {
        index
            .dependencies
            .get(key)
            .map(|v| (kind.to_string(), v.clone()))
    })
    .collect();
    let info = loader_info(
        index
            .dependencies
            .get("minecraft")
            .cloned()
            .unwrap_or_default(),
        loaders,
        index.name,
    )?;
    for file in &index.files {
        sanitize_rel_path(&file.path)?;
    }
    Ok((info, index.files))
}
fn parse_manifest(text: &str) -> Result<(ModpackMetadata, Manifest)> {
    let manifest: Manifest = serde_json::from_str(text).context("解析 manifest.json 失败")?;
    sanitize_rel_path(&manifest.overrides)?;
    // A primary flag does not make a second loader safe to ignore.
    let loaders = manifest
        .minecraft
        .mod_loaders
        .iter()
        .map(|l| {
            let _ = l.primary;
            let (kind, version) = l.id.split_once('-').unwrap_or((&l.id, ""));
            (kind.to_string(), version.to_string())
        })
        .collect();
    let info = loader_info(
        manifest.minecraft.version.clone(),
        loaders,
        manifest.name.clone(),
    )?;
    Ok((info, manifest))
}
fn verify_hashes(bytes: &[u8], hashes: &HashMap<String, String>) -> Result<()> {
    if let Some(expected) = hashes.get("sha1") {
        if format!("{:x}", sha1::Sha1::digest(bytes)) != expected.to_ascii_lowercase() {
            bail!("SHA-1 校验失败");
        }
    }
    if let Some(expected) = hashes.get("sha512") {
        if format!("{:x}", sha2::Sha512::digest(bytes)) != expected.to_ascii_lowercase() {
            bail!("SHA-512 校验失败");
        }
    }
    Ok(())
}
fn archive_text(bytes: &[u8], name: &str) -> Result<String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).context("整合包不是有效 ZIP")?;
    let mut text = String::new();
    archive
        .by_name(name)?
        .take(16 * 1024 * 1024)
        .read_to_string(&mut text)?;
    Ok(text)
}
fn override_rel<'a>(name: &'a str, prefixes: &[String]) -> Option<&'a str> {
    prefixes
        .iter()
        .find_map(|p| name.strip_prefix(p))
        .filter(|r| !r.is_empty())
}
fn validate_archive(bytes: &[u8], prefixes: &[String]) -> Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        sanitize_rel_path(entry.name())?;
        if let Some(rel) = override_rel(entry.name(), prefixes) {
            sanitize_rel_path(rel)?;
            if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
                bail!("整合包覆盖层不允许符号链接");
            }
        }
    }
    Ok(())
}
async fn cancelable<T>(
    cancel: Option<&AtomicBool>,
    future: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::pin!(future);
    loop {
        check_cancel(cancel)?;
        tokio::select! { value = &mut future => return value, _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {} }
    }
}
pub async fn prepare(
    source: ContentSource,
    version_id: &str,
    cancel: Option<&AtomicBool>,
) -> Result<PreparedPack> {
    let version: ContentVersion =
        cancelable(cancel, super::get_version(source, version_id.to_string())).await?;
    let file = version
        .primary_file()
        .ok_or_else(|| anyhow!("整合包版本没有平台允许的下载地址"))?;
    let bytes = cancelable(cancel, sources::fetch_bytes(&file.url, &[])).await?;
    if file.size > 0 && file.size != bytes.len() as u64 {
        bail!("整合包归档大小校验失败");
    }
    let mut hashes = file
        .sha1
        .as_ref()
        .map(|s| HashMap::from([("sha1".to_string(), s.clone())]))
        .unwrap_or_default();
    if let Some(hash) = &file.sha512 {
        hashes.insert("sha512".into(), hash.clone());
    }
    verify_hashes(&bytes, &hashes)?;
    let (mut info, files, prefixes) = match source {
        ContentSource::Modrinth => {
            let (info, files) = parse_mrpack(&archive_text(&bytes, "modrinth.index.json")?)?;
            (
                info,
                files,
                vec!["overrides/".into(), "client-overrides/".into()],
            )
        }
        ContentSource::CurseForge => {
            let (mut info, manifest) = parse_manifest(&archive_text(&bytes, "manifest.json")?)?;
            let mut files = vec![];
            for entry in manifest.files {
                check_cancel(cancel)?;
                if !entry.required {
                    info.warnings.push(format!(
                        "已跳过可选文件 {}:{}（未自动安装）",
                        entry.project_id, entry.file_id
                    ));
                    continue;
                }
                let folder = cancelable(
                    cancel,
                    curseforge::project_install_folder(&entry.project_id.to_string()),
                )
                .await?;
                let detail = cancelable(
                    cancel,
                    curseforge::get_file(&entry.project_id.to_string(), &entry.file_id.to_string()),
                )
                .await
                .with_context(|| {
                    format!("无法解析必需文件 {}:{}", entry.project_id, entry.file_id)
                })?;
                let file = detail.primary_file().ok_or_else(|| {
                    anyhow!(
                        "必需文件 {}:{} 不允许自动下载，请从 CurseForge 手动获取",
                        entry.project_id,
                        entry.file_id
                    )
                })?;
                // API filenames must be a single basename, not a path supplied by a pack.
                if sanitize_rel_path(&file.filename)?.components().count() != 1 {
                    bail!("CurseForge 文件名不安全");
                }
                files.push(ModpackFile {
                    path: format!("{}/{}", folder, file.filename),
                    hashes: file
                        .sha1
                        .as_ref()
                        .map(|h| HashMap::from([("sha1".into(), h.clone())]))
                        .unwrap_or_default(),
                    env: ModpackEnv::default(),
                    downloads: vec![file.url.clone()],
                    file_size: file.size,
                });
            }
            let prefix = sanitize_rel_path(&manifest.overrides)?
                .to_string_lossy()
                .replace('\\', "/")
                + "/";
            (info, files, vec![prefix])
        }
    };
    if info.name.is_empty() {
        info.name = version.name;
    }
    validate_archive(&bytes, &prefixes)?;
    Ok(PreparedPack {
        info,
        files,
        bytes,
        prefixes,
        source,
        project_id: version.project_id,
    })
}
/// Browsing only uses provider metadata; downloading the archive belongs to installation.
pub async fn metadata(source: ContentSource, version_id: &str) -> Result<ModpackMetadata> {
    let version = super::get_version(source, version_id.to_string()).await?;
    if let Some(reason) = &version.download_unavailable_reason {
        bail!("{reason}");
    }
    metadata_from_tags(
        &version.game_versions,
        &version.loaders,
        version.name.clone(),
    )
}

fn metadata_from_tags(
    games: &[String],
    loaders: &[String],
    name: String,
) -> Result<ModpackMetadata> {
    let mut games: Vec<_> = games
        .iter()
        .filter(|v| !v.trim().is_empty())
        .cloned()
        .collect();
    games.sort();
    games.dedup();
    let mut loaders: Vec<_> = loaders.iter().map(|v| v.to_ascii_lowercase()).collect();
    loaders.sort();
    loaders.dedup();
    if games.len() != 1 {
        bail!("平台 API 未提供唯一的 Minecraft 版本，无法确定整合包环境");
    }
    if loaders.len() != 1 {
        bail!("平台 API 未提供唯一的加载器类型，无法确定整合包环境");
    }
    let loader = loaders.remove(0);
    if !matches!(loader.as_str(), "fabric" | "neoforge") {
        bail!("暂不支持整合包加载器 {loader}，仅支持 Fabric / NeoForge");
    }
    Ok(ModpackMetadata {
        mc_version: games.remove(0),
        loader,
        // Provider catalogue tags do not declare the exact runtime dependency.
        loader_version: String::new(),
        name,
        warnings: vec![],
    })
}
pub fn validate_selection(
    info: &ModpackMetadata,
    mc: &str,
    loader: Option<&crate::loader::LoaderRequest>,
) -> Result<()> {
    let req = loader.ok_or_else(|| anyhow!("整合包需要声明的精确加载器"))?;
    if mc != info.mc_version
        || req.kind.as_str() != info.loader
        || (!req.version.is_empty() && req.version != info.loader_version)
        || req.with_fabric_api
    {
        bail!(
            "整合包环境不匹配：需要 Minecraft {} / {} {}（不能附加最新 Fabric API）",
            info.mc_version,
            info.loader,
            info.loader_version
        );
    }
    Ok(())
}
/// An empty client version means the pack, rather than the catalogue's latest build, chooses it.
pub fn resolve_loader(
    info: &ModpackMetadata,
    mc: &str,
    requested: Option<&crate::loader::LoaderRequest>,
) -> Result<crate::loader::LoaderRequest> {
    validate_selection(info, mc, requested)?;
    Ok(crate::loader::LoaderRequest {
        kind: requested.unwrap().kind,
        version: info.loader_version.clone(),
        with_fabric_api: false,
    })
}

async fn install_icon(game_dir: &Path, source: ContentSource, project_id: &str) -> Result<()> {
    let url = match source {
        ContentSource::Modrinth => modrinth::project_icon_url(project_id).await?,
        ContentSource::CurseForge => curseforge::project_icon_url(project_id).await?,
    };
    if let Some(url) = url {
        crate::instance::write_instance_icon(game_dir, &sources::fetch_bytes(&url, &[]).await?)?;
    }
    Ok(())
}
pub async fn apply(
    app: &tauri::AppHandle,
    game_dir: &Path,
    pack: PreparedPack,
    mc_version: &str,
    install_id: &str,
    cancel: Arc<AtomicBool>,
) -> Result<()> {
    check_cancel(Some(&cancel))?;
    for warning in &pack.info.warnings {
        tracing::warn!("{warning}");
    }
    let targets: Vec<_> = pack
        .files
        .iter()
        .cloned()
        .filter(|f| f.env.client.as_deref() != Some("unsupported"))
        .collect();
    let total_bytes = targets.iter().map(|f| f.file_size).sum();
    let progress = PhaseProgress::new(
        app.clone(),
        mc_version.into(),
        install_id.into(),
        DownloadPhase::ModpackFiles,
        targets.len() as u64,
        total_bytes,
    );
    let concurrency = MainConfig::get().await.download_concurrency.max(1) as usize;
    let mut stream = futures_util::stream::iter(targets)
        .map(|file| {
            let progress = progress.clone();
            let cancel = cancel.clone();
            async move { download_one(game_dir, &file, &progress, &cancel).await }
        })
        .buffer_unordered(concurrency);
    while let Some(result) = stream.next().await {
        result?;
    }
    progress.emit(String::new(), 0, 0, 0, true, false);
    let mut owned_paths = pack_file_paths(&pack.files);
    owned_paths.extend(override_content_paths(&pack.bytes, &pack.prefixes));
    extract_overrides(
        app,
        game_dir,
        &pack.bytes,
        &pack.prefixes,
        mc_version,
        install_id,
        &cancel,
    )?;
    // 记录整合包来源：此后 mods / resourcepacks 默认锁定，只有用户经启动器主动
    // 安装的 mods 才解锁。历史整合包由 instance 模块的图标标记保守识别。
    crate::instance::mark_modpack_installed(game_dir, &owned_paths)
        .context("记录整合包来源失败")?;
    if let Err(e) = cancelable(
        Some(&cancel),
        install_icon(game_dir, pack.source, &pack.project_id),
    )
    .await
    {
        tracing::warn!("整合包图标写入失败: {e:#}");
    }
    check_cancel(Some(&cancel))?;
    Ok(())
}
async fn download_one(
    game_dir: &Path,
    file: &ModpackFile,
    progress: &PhaseProgress,
    cancel: &AtomicBool,
) -> Result<()> {
    check_cancel(Some(cancel))?;
    let dest = safe_destination(game_dir, &file.path)?;
    let sha1 = file.hashes.get("sha1").map(String::as_str);
    if core::file_matches(
        &dest,
        (file.file_size > 0).then_some(file.file_size),
        sha1,
        false,
    )
    .await
    {
        if let Ok(bytes) = tokio::fs::read(&dest).await {
            if verify_hashes(&bytes, &file.hashes).is_ok() {
                progress.add_reused(bytes.len() as u64);
                return Ok(());
            }
        }
    }
    // Download to a private sibling; an existing instance file must survive
    // network errors, failed mirrors, cancellation, and checksum mismatches.
    let stage_name = format!(".tmml-pack-{}", uuid::Uuid::new_v4());
    let stage = dest.with_file_name(stage_name);
    let mut errors = vec![];
    for url in &file.downloads {
        check_cancel(Some(cancel))?;
        let result = async {
            sources::download_to_file(url, &stage, sha1, Some(progress), Some(cancel)).await?;
            let bytes = tokio::fs::read(&stage).await?;
            if file.file_size > 0 && bytes.len() as u64 != file.file_size {
                bail!("文件大小校验失败");
            }
            verify_hashes(&bytes, &file.hashes)?;
            check_cancel(Some(cancel))?;
            safe_destination(game_dir, &file.path)?;
            tokio::fs::rename(&stage, &dest)
                .await
                .context("提交整合包文件失败")?;
            Ok::<(), anyhow::Error>(())
        }
        .await;
        match result {
            Ok(()) => return Ok(()),
            Err(e) => {
                let _ = tokio::fs::remove_file(&stage).await;
                let _ = tokio::fs::remove_file(core::part_path(&stage)).await;
                errors.push(e.to_string());
            }
        }
    }
    check_cancel(Some(cancel))?;
    bail!("下载整合包文件 {} 失败: {}", file.path, errors.join("; "))
}
fn extract_overrides(
    app: &tauri::AppHandle,
    game_dir: &Path,
    bytes: &[u8],
    prefixes: &[String],
    mc: &str,
    install_id: &str,
    cancel: &AtomicBool,
) -> Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    let progress = PhaseProgress::new(
        app.clone(),
        mc.into(),
        install_id.into(),
        DownloadPhase::ModpackOverrides,
        archive.len() as u64,
        0,
    );
    for i in 0..archive.len() {
        check_cancel(Some(cancel))?;
        let mut entry = archive.by_index(i)?;
        let Some(rel) = override_rel(entry.name(), prefixes) else {
            continue;
        };
        let dest = safe_destination(game_dir, rel)?;
        if entry.is_dir() {
            std::fs::create_dir_all(&dest)?;
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut output = std::fs::File::create(&dest)?;
        let mut buffer = [0u8; 65536];
        loop {
            check_cancel(Some(cancel))?;
            let count = entry.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            std::io::Write::write_all(&mut output, &buffer[..count])?;
        }
        progress.add_file();
        progress.emit_throttled(dest.display().to_string(), 0, 0, 0, false, false);
    }
    progress.emit(String::new(), 0, 0, 0, true, false);
    Ok(())
}

/// 整合包显式下载清单里的内容相对路径（含客户端不安装的文件，标记后仅对落盘条目生效）。
fn pack_file_paths(files: &[ModpackFile]) -> Vec<String> {
    files.iter().map(|f| f.path.clone()).collect()
}

/// 整合包覆盖层里的 mods / resourcepacks / shaderpacks 相对路径（只取文件，跳过目录）。
fn override_content_paths(bytes: &[u8], prefixes: &[String]) -> Vec<String> {
    let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(bytes)) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        if let Some(rel) = override_rel(entry.name(), prefixes) {
            paths.push(rel.replace('\\', "/"));
        }
    }
    paths
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn api_metadata_identifies_loader_without_an_archive_or_exact_version() {
        for loader in ["fabric", "neoforge"] {
            let metadata = metadata_from_tags(
                &["1.21.1".into(), "1.21.1".into()],
                &[loader.into(), loader.to_uppercase()],
                "API pack".into(),
            )
            .unwrap();
            assert_eq!(metadata.mc_version, "1.21.1");
            assert_eq!(metadata.loader, loader);
            assert!(metadata.loader_version.is_empty());
            assert_eq!(metadata.name, "API pack");
        }
    }

    #[test]
    fn api_metadata_rejects_ambiguous_missing_and_unsupported_environments() {
        let strings = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for (games, loaders) in [
            (vec![], vec!["fabric"]),
            (vec!["1.20.1", "1.21.1"], vec!["fabric"]),
            (vec!["1.21.1"], vec![]),
            (vec!["1.21.1"], vec!["fabric", "neoforge"]),
            (vec!["1.21.1"], vec!["forge"]),
        ] {
            assert!(
                metadata_from_tags(&strings(&games), &strings(&loaders), String::new()).is_err()
            );
        }
    }

    #[test]
    fn installation_uses_exact_pack_loader_when_api_has_no_version() {
        let info = loader_info(
            "1.21.1".into(),
            vec![("fabric".into(), "0.16.9".into())],
            "pack".into(),
        )
        .unwrap();
        let mut requested = crate::loader::LoaderRequest {
            kind: crate::loader::LoaderKind::Fabric,
            version: String::new(),
            with_fabric_api: false,
        };
        let resolved = resolve_loader(&info, "1.21.1", Some(&requested)).unwrap();
        assert_eq!(resolved.version, "0.16.9");
        assert!(!resolved.with_fabric_api);
        assert!(resolve_loader(&info, "1.20.1", Some(&requested)).is_err());
        requested.kind = crate::loader::LoaderKind::NeoForge;
        assert!(resolve_loader(&info, "1.21.1", Some(&requested)).is_err());
        requested.kind = crate::loader::LoaderKind::Fabric;
        requested.with_fabric_api = true;
        assert!(resolve_loader(&info, "1.21.1", Some(&requested)).is_err());
    }

    #[test]
    fn paths_reject_escape() {
        for p in [
            "/etc/passwd",
            "\\\\host\\file",
            "../x",
            "a/../../x",
            "C:\\x",
            "a\\..\\x",
            "",
            "a\0b",
        ] {
            assert!(sanitize_rel_path(p).is_err(), "{p:?}");
        }
        assert_eq!(
            sanitize_rel_path("config\\safe.json").unwrap(),
            PathBuf::from("config/safe.json")
        );
    }
    #[test]
    fn mrpack_exact_loader() {
        let (info, _) = parse_mrpack(r#"{"name":"test","files":[],"dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.9"}}"#).unwrap();
        assert_eq!(info.mc_version, "1.21.1");
        assert_eq!(info.loader_version, "0.16.9");
        assert!(loader_info(
            "1.21".into(),
            vec![("forge".into(), "52.0.1".into())],
            "".into()
        )
        .is_err());
        assert!(loader_info(
            "1.21".into(),
            vec![
                ("fabric".into(), "latest".into()),
                ("quilt".into(), "1".into())
            ],
            "".into()
        )
        .is_err());
    }
    #[test]
    fn cf_manifest_and_overrides() {
        let (info, manifest) = parse_manifest(r#"{"minecraft":{"version":"1.21.1","modLoaders":[{"id":"neoforge-21.1.80","primary":true}]},"files":[{"projectID":12,"fileID":34,"required":true}],"overrides":"custom/config"}"#).unwrap();
        assert_eq!(info.loader_version, "21.1.80");
        assert_eq!(manifest.files[0].file_id, 34);
        assert!(parse_manifest(r#"{"minecraft":{"version":"1.20","modLoaders":[{"id":"fabric-0.16"}]},"files":[],"overrides":"../escape"}"#).is_err());
    }
    #[test]
    fn backend_rejects_changed_environment() {
        let info = loader_info(
            "1.21.1".into(),
            vec![("fabric".into(), "0.16.9".into())],
            "test".into(),
        )
        .unwrap();
        let mut req = crate::loader::LoaderRequest {
            kind: crate::loader::LoaderKind::Fabric,
            version: "0.16.9".into(),
            with_fabric_api: false,
        };
        assert!(validate_selection(&info, "1.21.1", Some(&req)).is_ok());
        assert!(validate_selection(&info, "1.21", Some(&req)).is_err());
        assert!(validate_selection(&info, "1.21.1", None).is_err());
        req.version = "0.17.0".into();
        assert!(validate_selection(&info, "1.21.1", Some(&req)).is_err());
        assert!(loader_info(
            "1.21.1".into(),
            vec![("fabric".into(), "latest".into())],
            "".into()
        )
        .is_err());
    }
    #[test]
    fn zip_overrides_cannot_escape() {
        use std::io::Write;
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(
                "overrides/../escape",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer.write_all(b"unsafe").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        assert!(validate_archive(&bytes, &["overrides/".into()]).is_err());
    }
    #[test]
    fn hashes_checked() {
        let good = format!("{:x}", sha2::Sha512::digest(b"test"));
        assert!(verify_hashes(b"test", &HashMap::from([("sha512".into(), good)])).is_ok());
        assert!(verify_hashes(b"test", &HashMap::from([("sha512".into(), "bad".into())])).is_err());
    }
}
