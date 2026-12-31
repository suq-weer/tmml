//! 实例内容浏览：列出实例下 mods / resourcepacks / shaderpacks / saves / screenshots 目录，
//! 并读取截图 data URL。
//!
//! 安全约束：实例目录必须是 `versions/` 的直接子目录且为普通目录（拒绝符号链接）；
//! 分类目录必须是实例目录下的固定子目录；列表会跳过符号链接条目；读取文件时限制大小并校验
//! 路径不越界。

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Cursor, Read},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde::Serialize;
use tauri_plugin_opener::OpenerExt;

use crate::appfile::dirs;

/// 分类 -> 实例内子目录（固定白名单）
fn category_dir_name(category: &str) -> Result<&'static str, String> {
    match category {
        "mods" => Ok("mods"),
        "resourcepacks" => Ok("resourcepacks"),
        "shaderpacks" => Ok("shaderpacks"),
        "saves" => Ok("saves"),
        "screenshots" => Ok("screenshots"),
        other => Err(format!("未知的实例内容分类：{other}")),
    }
}

/// 单个已安装条目的视图（与前端约定一致）
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct InstalledEntry {
    pub name: String,
    /// 相对实例目录的 POSIX 路径（如 `mods/foo.jar`），不暴露宿主机绝对路径
    pub path: String,
    pub size: Option<u64>,
    /// Unix 毫秒时间戳
    pub modified: Option<u64>,
    /// `file` | `directory`
    pub kind: String,
    pub metadata: BTreeMap<String, String>,
    /// 仅 mods / resourcepacks 条目提供：整合包来源且非用户主动添加时为 true
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
}

const MAX_ICON_BYTES: u64 = 256 * 1024;
const MAX_LEVEL_DAT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PACK_META_BYTES: u64 = 512 * 1024;
const MAX_SCREENSHOT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TEXT_BYTES: u64 = 512 * 1024;
const MAX_DIR_SCAN_ENTRIES: usize = 100_000;

fn safe_instance_id(instance_id: &str) -> bool {
    !instance_id.is_empty()
        && instance_id != "."
        && instance_id != ".."
        && !instance_id.contains('/')
        && !instance_id.contains('\\')
        && !instance_id.contains('\0')
}

/// 校验实例目录：必须位于 `versions/` 下、是普通目录（非符号链接），且规范化后直接位于 versions 中
fn validate_instance_dir(versions: &Path, dir: &Path) -> Result<PathBuf, String> {
    let meta = fs::symlink_metadata(dir).map_err(|e| format!("实例目录不可用: {e}"))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("实例目录不是普通目录".into());
    }
    let versions_canon = versions
        .canonicalize()
        .map_err(|e| format!("实例根目录不可用: {e}"))?;
    let dir_canon = dir
        .canonicalize()
        .map_err(|e| format!("实例目录不可用: {e}"))?;
    if dir_canon.parent() != Some(versions_canon.as_path()) {
        return Err("实例目录越界".into());
    }
    Ok(dir_canon)
}

fn resolve_instance_dir(instance_id: &str) -> Result<PathBuf, String> {
    if !safe_instance_id(instance_id) {
        return Err("实例标识不合法".into());
    }
    let root = dirs::dot_minecraft().map_err(|e| e.to_string())?;
    let versions = root.join("versions");
    let exists = crate::instance::get(instance_id)
        .map_err(|e| e.to_string())?
        .is_some();
    if !exists {
        return Err("实例不存在".into());
    }
    let dir = crate::instance::game_dir(instance_id).map_err(|e| e.to_string())?;
    validate_instance_dir(&versions, &dir)
}

/// 解析分类目录；目录不存在返回 Ok(None)，符号链接/非目录/越界返回 Err
fn category_dir(game_dir: &Path, category: &str) -> Result<Option<PathBuf>, String> {
    let sub = category_dir_name(category)?;
    let path = game_dir.join(sub);
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("读取分类目录失败: {e}")),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("分类目录不是普通目录".into());
    }
    let game_canon = game_dir
        .canonicalize()
        .map_err(|e| format!("实例目录不可用: {e}"))?;
    let path_canon = path
        .canonicalize()
        .map_err(|e| format!("分类目录不可用: {e}"))?;
    if path_canon.parent() != Some(game_canon.as_path()) {
        return Err("分类目录越界".into());
    }
    Ok(Some(path_canon))
}

// 命令入口

#[tauri::command]
pub async fn list_instance_installed(
    instance_id: String,
    category: String,
) -> Result<Vec<InstalledEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || list_installed(&instance_id, &category))
        .await
        .map_err(|e| format!("读取实例内容任务失败: {e}"))?
}

#[tauri::command]
pub async fn read_instance_screenshot(instance_id: String, name: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || read_screenshot(&instance_id, &name))
        .await
        .map_err(|e| format!("读取实例截图任务失败: {e}"))?
}

/// 获取实例内容上下文（游戏版本、加载器、是否整合包来源），供前端请求远程匹配。
#[tauri::command]
pub async fn get_instance_content_context(
    instance_id: String,
) -> Result<crate::instance::InstanceContentContext, String> {
    tauri::async_runtime::spawn_blocking(move || crate::instance::content_context(&instance_id))
        .await
        .map_err(|e| format!("读取实例内容上下文任务失败: {e}"))?
        .map_err(|e| e.to_string())
}

/// 删除实例内的一个可管理资源（仅 mods / shaderpacks / resourcepacks）；
/// 整合包来源的 mods / resourcepacks 在后端强制拒绝删除。
#[tauri::command]
pub async fn delete_instance_resource(
    instance_id: String,
    category: String,
    path: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || delete_resource(&instance_id, &category, &path))
        .await
        .map_err(|e| format!("删除实例资源任务失败: {e}"))?
}

/// 使用系统默认图片查看器打开实例截图。
#[tauri::command]
pub async fn open_instance_screenshot(
    app: tauri::AppHandle,
    instance_id: String,
    name: String,
) -> Result<(), String> {
    let path = tauri::async_runtime::spawn_blocking(move || screenshot_path(&instance_id, &name))
        .await
        .map_err(|e| format!("解析实例截图任务失败: {e}"))??;
    app.opener()
        .open_path(path.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|e| format!("打开截图失败: {e}"))
}

/// 用系统文件管理器打开实例的某个内容分类目录；目录不存在时创建。
#[tauri::command]
pub async fn open_instance_content_directory(
    app: tauri::AppHandle,
    instance_id: String,
    category: String,
) -> Result<(), String> {
    let path =
        tauri::async_runtime::spawn_blocking(move || ensure_category_dir(&instance_id, &category))
            .await
            .map_err(|e| format!("打开实例内容目录任务失败: {e}"))??;
    app.opener()
        .open_path(path.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|e| format!("打开目录失败: {e}"))
}

/// 用系统文件管理器打开 .minecraft 根目录（不存在时创建）。
#[tauri::command]
pub async fn open_minecraft_directory(app: tauri::AppHandle) -> Result<(), String> {
    let path =
        tauri::async_runtime::spawn_blocking(|| dirs::dot_minecraft().map_err(|e| e.to_string()))
            .await
            .map_err(|e| format!("打开游戏目录任务失败: {e}"))??;
    app.opener()
        .open_path(path.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|e| format!("打开目录失败: {e}"))
}

pub fn list_installed(instance_id: &str, category: &str) -> Result<Vec<InstalledEntry>, String> {
    let game_dir = resolve_instance_dir(instance_id)?;
    list_in(&game_dir, category)
}

pub fn read_screenshot(instance_id: &str, name: &str) -> Result<String, String> {
    let game_dir = resolve_instance_dir(instance_id)?;
    read_screenshot_in(&game_dir, name)
}

/// 删除资源：校验实例、分类、相对路径、符号链接与越界；
/// 整合包来源的 mods / resourcepacks 在后端强制拒绝删除。
pub fn delete_resource(instance_id: &str, category: &str, path: &str) -> Result<(), String> {
    let game_dir = resolve_instance_dir(instance_id)?;
    delete_resource_in(&game_dir, category, path)
}

fn screenshot_path(instance_id: &str, name: &str) -> Result<PathBuf, String> {
    let game_dir = resolve_instance_dir(instance_id)?;
    let (_, canon) = resolve_screenshot_in(&game_dir, name)?;
    Ok(canon)
}

fn ensure_category_dir(instance_id: &str, category: &str) -> Result<PathBuf, String> {
    let game_dir = resolve_instance_dir(instance_id)?;
    ensure_category_dir_in(&game_dir, category)
}

/// 在已校验的实例目录下取得分类目录；缺失时创建（符号链接 / 非目录一律拒绝）。
fn ensure_category_dir_in(game_dir: &Path, category: &str) -> Result<PathBuf, String> {
    let sub = category_dir_name(category)?;
    let path = game_dir.join(sub);
    match fs::symlink_metadata(&path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err("分类目录不是普通目录".into());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Err(create) = fs::create_dir(&path) {
                if create.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(format!("创建分类目录失败: {create}"));
                }
            }
        }
        Err(e) => return Err(format!("读取分类目录失败: {e}")),
    }
    category_dir(game_dir, category)?.ok_or_else(|| "分类目录不存在".to_string())
}

/// 列出分类目录内容（game_dir 需已校验）
fn list_in(game_dir: &Path, category: &str) -> Result<Vec<InstalledEntry>, String> {
    let sub = category_dir_name(category)?;
    let Some(dir) = category_dir(game_dir, category)? else {
        return Ok(Vec::new());
    };
    let sources = crate::instance::read_content_sources_in(game_dir);
    // mods / resourcepacks 允许子目录组织，递归收集且只保留对应扩展名文件。
    // shaderpacks 只扫顶层（.zip 与解压后的目录条目）；saves/screenshots 只扫顶层。
    if matches!(category, "mods" | "resourcepacks") {
        return list_recursive(&dir, sub, category, &sources);
    }
    let read_dir = fs::read_dir(&dir).map_err(|e| format!("读取分类目录失败: {e}"))?;
    let mut entries = Vec::new();
    for item in read_dir {
        let item = match item {
            Ok(i) => i,
            Err(_) => continue,
        };
        let name = item.file_name().to_string_lossy().into_owned();
        if name.is_empty() {
            continue;
        }
        let path = item.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let kind = if meta.is_dir() {
            "directory"
        } else if meta.is_file() {
            "file"
        } else {
            continue;
        };
        if category == "screenshots"
            && (kind != "file" || !screenshot_extension_ok(&name) || !is_image_file(&path))
        {
            continue;
        }
        if category == "shaderpacks" && !shaderpack_entry_ok(&path, kind) {
            continue;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64);
        let size = if kind == "file" {
            Some(meta.len())
        } else {
            None
        };
        let entry_path = format!("{sub}/{name}");
        let metadata = collect_metadata(category, &dir, &path, kind, &name, &entry_path);
        let locked = category_lock(&sources, category, &entry_path);
        entries.push(InstalledEntry {
            name,
            path: entry_path,
            size,
            modified,
            kind: kind.to_string(),
            metadata,
            locked,
        });
    }
    sort_entries(&mut entries);
    Ok(entries)
}

/// 递归列出 mods（只 .jar）与 resourcepacks（只 .zip）。
/// 子目录本身不作为条目；符号链接（文件或目录）一律跳过；条目 path 仍为相对实例目录的 POSIX 路径。
fn list_recursive(
    root: &Path,
    sub: &str,
    category: &str,
    sources: &crate::instance::ContentSources,
) -> Result<Vec<InstalledEntry>, String> {
    let mut entries = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    let mut visited = 0usize;
    while let Some(dir) = stack.pop() {
        let read_dir = match fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => continue,
        };
        for item in read_dir {
            let Ok(item) = item else { continue };
            visited += 1;
            if visited > MAX_DIR_SCAN_ENTRIES {
                return Ok(with_sorted(entries));
            }
            let path = item.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let name = item.file_name().to_string_lossy().into_owned();
            if name.is_empty() || !recursive_entry_ok(category, &path) {
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .ok()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|| name.clone());
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64);
            let entry_path = format!("{sub}/{rel}");
            let metadata = collect_metadata(category, root, &path, "file", &name, &entry_path);
            let locked = category_lock(sources, category, &entry_path);
            entries.push(InstalledEntry {
                name,
                path: entry_path,
                size: Some(meta.len()),
                modified,
                kind: "file".to_string(),
                metadata,
                locked,
            });
        }
    }
    Ok(with_sorted(entries))
}

fn with_sorted(mut entries: Vec<InstalledEntry>) -> Vec<InstalledEntry> {
    sort_entries(&mut entries);
    entries
}

/// mods / resourcepacks 附带锁定状态；其它分类不返回该字段。
fn category_lock(
    sources: &crate::instance::ContentSources,
    category: &str,
    path: &str,
) -> Option<bool> {
    if matches!(category, "mods" | "resourcepacks") {
        Some(crate::instance::content_path_locked(
            sources, category, path,
        ))
    } else {
        None
    }
}

fn sort_entries(entries: &mut [InstalledEntry]) {
    entries.sort_by(|a, b| {
        let ad = a.kind == "directory";
        let bd = b.kind == "directory";
        bd.cmp(&ad)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// 递归扫描只接受指定扩展名的普通文件
fn recursive_entry_ok(category: &str, path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match category {
        "mods" => ext == "jar",
        "resourcepacks" => ext == "zip",
        _ => false,
    }
}

/// 光影包顶层只列出 .zip 文件和目录条目（解压后的光影包），隐藏 .txt 配置等其它文件
fn shaderpack_entry_ok(path: &Path, kind: &str) -> bool {
    match kind {
        "directory" => true,
        "file" => path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("zip"))
            .unwrap_or(false),
        _ => false,
    }
}

// 元数据提取

fn collect_metadata(
    category: &str,
    category_root: &Path,
    path: &Path,
    kind: &str,
    name: &str,
    rel_path: &str,
) -> BTreeMap<String, String> {
    let mut meta = BTreeMap::new();
    let result = match category {
        "mods" => mod_metadata(path, kind, &mut meta),
        "resourcepacks" => pack_metadata(category_root, path, kind, &mut meta),
        "shaderpacks" => shaderpack_metadata(category_root, path, kind, rel_path, &mut meta),
        "saves" => save_metadata(category_root, path, kind, name, &mut meta),
        "screenshots" => screenshot_metadata(path, kind, &mut meta),
        _ => None,
    };
    let _ = result;
    meta
}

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

fn to_data_url(bytes: &[u8]) -> Option<String> {
    let mime = image_mime(bytes)?;
    Some(format!("data:{mime};base64,{}", BASE64.encode(bytes)))
}

/// 读取普通文件（大小受限，拒绝符号链接与越界路径）
fn read_contained_file(root_canon: &Path, path: &Path, max: u64) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > max {
        return None;
    }
    let canon = path.canonicalize().ok()?;
    if !canon.starts_with(root_canon) {
        return None;
    }
    let file = File::open(&canon).ok()?;
    let mut buf = Vec::new();
    file.take(max + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > max {
        return None;
    }
    Some(buf)
}

/// 读取普通文件（同样拒绝符号链接与越界，但错误原因可区分）
fn read_contained_file_checked(
    root_canon: &Path,
    path: &Path,
    max: u64,
) -> Result<Vec<u8>, String> {
    let meta = fs::symlink_metadata(path).map_err(|_| "截图不存在".to_string())?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("截图不存在".into());
    }
    if meta.len() > max {
        return Err("截图文件过大".into());
    }
    let canon = path.canonicalize().map_err(|_| "截图不存在".to_string())?;
    if !canon.starts_with(root_canon) {
        return Err("截图路径越界".into());
    }
    let file = File::open(&canon).map_err(|e| format!("读取截图失败: {e}"))?;
    let mut buf = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取截图失败: {e}"))?;
    if buf.len() as u64 > max {
        return Err("截图文件过大".into());
    }
    Ok(buf)
}

/// 在 zip 中按候选顺序读取一个受限文件
fn read_zip_entry(path: &Path, names: &[&str], max: u64) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    for name in names {
        let Ok(mut entry) = archive.by_name(name) else {
            continue;
        };
        if entry.size() > max {
            return None;
        }
        let mut buf = Vec::new();
        if entry.by_ref().take(max + 1).read_to_end(&mut buf).is_err() {
            return None;
        }
        if buf.len() as u64 > max {
            return None;
        }
        return Some(buf);
    }
    None
}

fn json_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(items) => items
            .iter()
            .map(json_text)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        serde_json::Value::Object(map) => {
            let mut parts = Vec::new();
            if let Some(t) = map.get("text") {
                parts.push(json_text(t));
            }
            if let Some(serde_json::Value::String(key)) = map.get("translate") {
                parts.push(key.clone());
            }
            if let Some(args) = map.get("with") {
                parts.push(json_text(args));
            }
            if let Some(extra) = map.get("extra") {
                parts.push(json_text(extra));
            }
            parts
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        }
        other => other.to_string(),
    }
}

fn clean_text(s: &str) -> String {
    s.trim().to_string()
}

fn insert_if_nonempty(meta: &mut BTreeMap<String, String>, key: &str, value: impl Into<String>) {
    let value = value.into();
    let value = clean_text(&value);
    if !value.is_empty() {
        meta.insert(key.to_string(), value);
    }
}

// 模组元数据

fn mod_metadata(path: &Path, kind: &str, meta: &mut BTreeMap<String, String>) -> Option<()> {
    if kind != "file" {
        return None;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext != "jar" && ext != "zip" {
        return None;
    }
    // Fabric
    if let Some(bytes) = read_zip_entry(path, &["fabric.mod.json"], MAX_TEXT_BYTES) {
        if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            let get = |key: &str| json.get(key);
            insert_if_nonempty(
                meta,
                "modId",
                get("id").and_then(|v| v.as_str()).unwrap_or(""),
            );
            insert_if_nonempty(
                meta,
                "name",
                get("name").and_then(|v| v.as_str()).unwrap_or(""),
            );
            insert_if_nonempty(
                meta,
                "version",
                get("version").and_then(|v| v.as_str()).unwrap_or(""),
            );
            if let Some(authors) = get("authors") {
                let names: Vec<String> = authors
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|a| {
                                a.as_str().map(str::to_string).or_else(|| {
                                    a.get("name").and_then(|n| n.as_str()).map(str::to_string)
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                insert_if_nonempty(meta, "authors", names.join(", "));
            }
            if let Some(desc) = get("description") {
                insert_if_nonempty(meta, "description", json_text(desc));
            }
            insert_if_nonempty(meta, "loader", "fabric");
            return Some(());
        }
    }
    // Quilt
    if let Some(bytes) = read_zip_entry(path, &["quilt.mod.json"], MAX_TEXT_BYTES) {
        if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            let loader = json.get("quilt_loader");
            let md = loader.and_then(|l| l.get("metadata"));
            insert_if_nonempty(
                meta,
                "modId",
                loader
                    .and_then(|l| l.get("id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
            );
            insert_if_nonempty(
                meta,
                "name",
                md.and_then(|m| m.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
            );
            insert_if_nonempty(
                meta,
                "version",
                loader
                    .and_then(|l| l.get("version"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
            );
            if let Some(contributors) = md.and_then(|m| m.get("contributors")) {
                let names: Vec<String> = match contributors {
                    serde_json::Value::Array(items) => items
                        .iter()
                        .filter_map(|c| c.as_str().map(str::to_string))
                        .collect(),
                    serde_json::Value::Object(map) => map.keys().cloned().collect(),
                    _ => Vec::new(),
                };
                insert_if_nonempty(meta, "authors", names.join(", "));
            }
            if let Some(desc) = md.and_then(|m| m.get("description")) {
                insert_if_nonempty(meta, "description", json_text(desc));
            }
            insert_if_nonempty(meta, "loader", "quilt");
            return Some(());
        }
    }
    // NeoForge / Forge
    for (entry_name, loader) in [
        ("META-INF/neoforge.mods.toml", "neoforge"),
        ("META-INF/mods.toml", "forge"),
    ] {
        if let Some(bytes) = read_zip_entry(path, &[entry_name], MAX_TEXT_BYTES) {
            let text = String::from_utf8_lossy(&bytes);
            let parsed = parse_mods_toml(&text);
            let manifest_version = read_zip_entry(path, &["META-INF/MANIFEST.MF"], 64 * 1024)
                .map(|b| parse_manifest_version(&String::from_utf8_lossy(&b)))
                .unwrap_or_default();
            let version = parsed
                .version
                .map(|v| {
                    if v.contains("${file.jarVersion}") {
                        v.replace("${file.jarVersion}", &manifest_version)
                    } else {
                        v
                    }
                })
                .unwrap_or_default();
            insert_if_nonempty(meta, "modId", parsed.mod_id.unwrap_or_default());
            insert_if_nonempty(meta, "name", parsed.display_name.unwrap_or_default());
            insert_if_nonempty(meta, "version", version);
            insert_if_nonempty(meta, "authors", parsed.authors.unwrap_or_default());
            insert_if_nonempty(meta, "description", parsed.description.unwrap_or_default());
            insert_if_nonempty(meta, "loader", loader);
            return Some(());
        }
    }
    // 旧版 Forge mcmod.info
    if let Some(bytes) = read_zip_entry(path, &["mcmod.info"], MAX_TEXT_BYTES) {
        if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            let mods = json
                .get("modList")
                .and_then(|v| v.as_array())
                .or_else(|| json.as_array())
                .cloned()
                .unwrap_or_default();
            if let Some(first) = mods.first() {
                insert_if_nonempty(
                    meta,
                    "modId",
                    first.get("modid").and_then(|v| v.as_str()).unwrap_or(""),
                );
                insert_if_nonempty(
                    meta,
                    "name",
                    first.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                );
                insert_if_nonempty(
                    meta,
                    "version",
                    first.get("version").and_then(|v| v.as_str()).unwrap_or(""),
                );
                if let Some(authors) = first.get("authorList").and_then(|v| v.as_array()) {
                    let names: Vec<String> = authors
                        .iter()
                        .filter_map(|a| a.as_str().map(str::to_string))
                        .collect();
                    insert_if_nonempty(meta, "authors", names.join(", "));
                }
                insert_if_nonempty(
                    meta,
                    "description",
                    first
                        .get("description")
                        .and_then(|v| v.as_str())
                        .unwrap_or(""),
                );
                insert_if_nonempty(meta, "loader", "forge");
                return Some(());
            }
        }
    }
    None
}

#[derive(Default)]
struct ModsToml {
    mod_id: Option<String>,
    display_name: Option<String>,
    version: Option<String>,
    authors: Option<String>,
    description: Option<String>,
}

fn parse_mods_toml(text: &str) -> ModsToml {
    let Ok(value) = text.parse::<toml::Value>() else {
        return ModsToml::default();
    };
    let Some(first) = value
        .get("mods")
        .and_then(|m| m.as_array())
        .and_then(|a| a.first())
    else {
        return ModsToml::default();
    };
    let get_str = |key: &str| first.get(key).and_then(|v| v.as_str()).map(str::to_string);
    ModsToml {
        mod_id: get_str("modId"),
        display_name: get_str("displayName"),
        version: get_str("version"),
        authors: get_str("authors"),
        description: get_str("description"),
    }
}

fn parse_manifest_version(text: &str) -> String {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Implementation-Version:") {
            return rest.trim().to_string();
        }
    }
    String::new()
}

// 资源包 / 光影元数据

fn pack_metadata(
    category_root: &Path,
    path: &Path,
    kind: &str,
    meta: &mut BTreeMap<String, String>,
) -> Option<()> {
    let root_canon = category_root.canonicalize().ok()?;
    let (pack_meta_bytes, icon_bytes, readme_text, license_text) = if kind == "directory" {
        let meta = read_contained_file(&root_canon, &path.join("pack.mcmeta"), MAX_PACK_META_BYTES);
        let icon = read_contained_file(&root_canon, &path.join("pack.png"), MAX_ICON_BYTES)
            .or_else(|| read_contained_file(&root_canon, &path.join("icon.png"), MAX_ICON_BYTES));
        let readme = read_pack_text(
            &root_canon,
            path,
            kind,
            &["README.md", "README.txt", "readme.md", "readme.txt"],
            false,
        );
        let license = read_pack_text(
            &root_canon,
            path,
            kind,
            &["LICENSE", "LICENSE.txt", "LICENSE.md"],
            false,
        );
        (meta, icon, readme, license)
    } else if kind == "file" {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext != "zip" && ext != "jar" {
            return None;
        }
        let meta = read_zip_entry(path, &["pack.mcmeta"], MAX_PACK_META_BYTES);
        let icon = read_zip_entry(path, &["pack.png", "icon.png"], MAX_ICON_BYTES);
        let readme = read_pack_text(
            &root_canon,
            path,
            kind,
            &["README.md", "README.txt", "readme.md", "readme.txt"],
            true,
        );
        let license = read_pack_text(
            &root_canon,
            path,
            kind,
            &["LICENSE", "LICENSE.txt", "LICENSE.md"],
            true,
        );
        (meta, icon, readme, license)
    } else {
        return None;
    };
    if let Some(bytes) = pack_meta_bytes {
        if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if let Some(pack) = json.get("pack") {
                if let Some(format) = pack.get("pack_format") {
                    if let Some(n) = format.as_u64() {
                        meta.insert("packFormat".into(), n.to_string());
                    }
                }
                if let Some(formats) = pack.get("supported_formats") {
                    let text = match formats {
                        serde_json::Value::Array(arr) => arr
                            .iter()
                            .filter_map(|v| v.as_u64())
                            .map(|n| n.to_string())
                            .collect::<Vec<_>>()
                            .join(", "),
                        serde_json::Value::Object(map) => {
                            match (map.get("min_inclusive"), map.get("max_inclusive")) {
                                (Some(min), Some(max)) => format!(
                                    "{}-{}",
                                    min.as_u64().unwrap_or(0),
                                    max.as_u64().unwrap_or(0)
                                ),
                                _ => String::new(),
                            }
                        }
                        _ => String::new(),
                    };
                    if !text.is_empty() {
                        meta.insert("supportedFormats".into(), text);
                    }
                }
                if let Some(desc) = pack.get("description") {
                    insert_if_nonempty(meta, "description", json_text(desc));
                }
                // 有些整合包/资源包作者会在 pack.mcmeta 顶层或 pack 内附上非标准但显式的
                // 版本/作者信息；只读取明确存在的字段，不做来源猜测。
            }
            for source in [json.get("pack"), Some(&json)].into_iter().flatten() {
                if let Some(version) = source.get("version").and_then(|v| v.as_str()) {
                    insert_if_nonempty(meta, "version", version);
                }
                if let Some(author) = source.get("author").or_else(|| source.get("authors")) {
                    let text = json_text(author);
                    insert_if_nonempty(meta, "authors", text);
                }
            }
        }
    }
    if let Some(bytes) = icon_bytes {
        if let Some(url) = to_data_url(&bytes) {
            meta.insert("icon".into(), url);
        }
    }
    if let Some(text) = readme_text {
        insert_if_nonempty(meta, "localDescription", summarize_pack_text(&text));
    }
    if let Some(text) = license_text {
        insert_if_nonempty(meta, "license", summarize_pack_text(&text));
    }
    Some(())
}

/// 资源包/光影包可选的显式文本字段（README/LICENSE）：只读取受大小限制的普通文件或 zip 根目录条目，
/// 绝不执行内容，也不据此推断作者或版本。
fn read_pack_text(
    root_canon: &Path,
    path: &Path,
    kind: &str,
    names: &[&str],
    in_zip: bool,
) -> Option<String> {
    if kind == "directory" {
        for name in names {
            if let Some(bytes) = read_contained_file(root_canon, &path.join(name), 16 * 1024) {
                let text = String::from_utf8_lossy(&bytes).trim().to_string();
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
        return None;
    }
    if in_zip {
        if let Some(bytes) = read_zip_entry(path, names, 16 * 1024) {
            let text = String::from_utf8_lossy(&bytes).trim().to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    None
}

fn summarize_pack_text(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if out.chars().count() >= 400 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out.trim().to_string()
}

// 光影包元数据

/// 光影包元数据：pack.mcmeta/图标与资源包一致；另外按同名 "<条目名>.txt"（或 .zip.txt）
/// 读取 Iris/OptiFine 的光影配置预览，写入 metadata.shaderConfig（受限大小，拒绝越界）。
fn shaderpack_metadata(
    category_root: &Path,
    path: &Path,
    kind: &str,
    rel_path: &str,
    meta: &mut BTreeMap<String, String>,
) -> Option<()> {
    if pack_metadata(category_root, path, kind, meta).is_none() {
        return None;
    }
    if let Some(config) = read_shader_config(category_root, path, kind, rel_path) {
        insert_if_nonempty(meta, "shaderConfig", config);
    }
    Some(())
}

fn read_shader_config(
    category_root: &Path,
    path: &Path,
    kind: &str,
    rel_path: &str,
) -> Option<String> {
    let root_canon = category_root.canonicalize().ok()?;
    // 相对分类根目录的路径，如 "pack.zip" 或 "nested/pack.zip"；分类前缀不在其中
    let sub_rel = rel_path
        .split_once('/')
        .map(|(_, rest)| rest)
        .unwrap_or(rel_path);
    let names = shader_config_names(sub_rel, kind);
    let base = path.parent()?;
    for name in &names {
        let file = base.join(name);
        if let Some(bytes) = read_contained_file(&root_canon, &file, MAX_TEXT_BYTES) {
            let text = String::from_utf8_lossy(&bytes).trim().to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    // zip 内嵌同名配置文件（部分光影包会把配置放进压缩包）
    if kind == "file" {
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        if let Some(bytes) = read_zip_entry(path, &refs, MAX_TEXT_BYTES) {
            let text = String::from_utf8_lossy(&bytes).trim().to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    None
}

/// 光影配置候选名：目录光影包用 <目录名>.txt；
/// 压缩包光影包优先 <pack.zip>.txt（如 pack.zip.txt），后备 <pack>.txt。
fn shader_config_names(sub_rel: &str, kind: &str) -> Vec<String> {
    let mut names = Vec::new();
    if kind == "directory" {
        names.push(format!("{sub_rel}.txt"));
        return names;
    }
    names.push(format!("{sub_rel}.txt"));
    let lower = sub_rel.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        let stem = &sub_rel[..sub_rel.len() - 4];
        names.push(format!("{stem}.txt"));
    }
    names
}

// 存档元数据

fn save_metadata(
    category_root: &Path,
    path: &Path,
    kind: &str,
    name: &str,
    meta: &mut BTreeMap<String, String>,
) -> Option<()> {
    if kind != "directory" {
        return None;
    }
    let root_canon = category_root.canonicalize().ok()?;
    if let Some(level) =
        read_contained_file(&root_canon, &path.join("level.dat"), MAX_LEVEL_DAT_BYTES)
    {
        if let Some(info) = parse_level_dat(&level) {
            if let Some(level_name) = info.level_name {
                insert_if_nonempty(meta, "levelName", level_name);
            }
            if let Some(version) = info.version_name {
                insert_if_nonempty(meta, "versionName", version);
            }
            if let Some(last_played) = info.last_played {
                meta.insert("lastPlayed".into(), last_played.to_string());
            }
        }
    }
    if meta.get("levelName").is_none() {
        meta.insert("levelName".into(), name.to_string());
    }
    if let Some(size) = dir_size(path) {
        meta.insert("sizeOnDisk".into(), human_size(size));
    }
    if let Some(icon) = read_contained_file(&root_canon, &path.join("icon.png"), MAX_ICON_BYTES) {
        if let Some(url) = to_data_url(&icon) {
            meta.insert("icon".into(), url);
        }
    }
    Some(())
}

fn dir_size(path: &Path) -> Option<u64> {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = stack.pop() {
        let read_dir = fs::read_dir(&dir).ok()?;
        for item in read_dir {
            let Ok(item) = item else { continue };
            seen += 1;
            if seen > MAX_DIR_SCAN_ENTRIES {
                return Some(total);
            }
            let Ok(meta) = fs::symlink_metadata(item.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(item.path());
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    Some(total)
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

struct LevelInfo {
    level_name: Option<String>,
    version_name: Option<String>,
    last_played: Option<i64>,
}

fn parse_level_dat(bytes: &[u8]) -> Option<LevelInfo> {
    use flate2::read::GzDecoder;
    let mut decoder = GzDecoder::new(Cursor::new(bytes));
    let mut raw = Vec::new();
    (&mut decoder)
        .take(MAX_LEVEL_DAT_BYTES + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() as u64 > MAX_LEVEL_DAT_BYTES {
        return None;
    }
    let mut reader = NbtReader { data: &raw, pos: 0 };
    let root_tag = reader.read_u8()?;
    if root_tag != 10 {
        return None;
    }
    let _root_name = reader.read_string()?;
    let mut info = LevelInfo {
        level_name: None,
        version_name: None,
        last_played: None,
    };
    loop {
        let tag = reader.read_u8()?;
        if tag == 0 {
            break;
        }
        let name = reader.read_string()?;
        if name == "Data" && tag == 10 {
            reader.parse_data(&mut info, 1)?;
        } else {
            reader.skip(tag, 1)?;
        }
    }
    Some(info)
}

struct NbtReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> NbtReader<'a> {
    fn skip_n(&mut self, n: usize) -> Option<()> {
        let end = self.pos.checked_add(n)?;
        self.data.get(self.pos..end)?;
        self.pos = end;
        Some(())
    }
    fn read_u8(&mut self) -> Option<u8> {
        let value = *self.data.get(self.pos)?;
        self.pos += 1;
        Some(value)
    }
    fn read_u16(&mut self) -> Option<u16> {
        let bytes = self.data.get(self.pos..self.pos + 2)?;
        self.pos += 2;
        Some(u16::from_be_bytes([bytes[0], bytes[1]]))
    }
    fn read_i32(&mut self) -> Option<i32> {
        let bytes = self.data.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
    fn read_i64(&mut self) -> Option<i64> {
        let bytes = self.data.get(self.pos..self.pos + 8)?;
        self.pos += 8;
        Some(i64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }
    fn read_string(&mut self) -> Option<String> {
        let len = self.read_u16()? as usize;
        let end = self.pos.checked_add(len)?;
        let bytes = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(String::from_utf8_lossy(bytes).into_owned())
    }
    fn parse_data(&mut self, info: &mut LevelInfo, depth: usize) -> Option<()> {
        if depth > 64 {
            return None;
        }
        loop {
            let tag = self.read_u8()?;
            if tag == 0 {
                return Some(());
            }
            let name = self.read_string()?;
            match (name.as_str(), tag) {
                ("LevelName", 8) => info.level_name = Some(self.read_string()?),
                ("LastPlayed", 4) => info.last_played = Some(self.read_i64()?),
                ("Version", 10) => loop {
                    let inner = self.read_u8()?;
                    if inner == 0 {
                        break;
                    }
                    let inner_name = self.read_string()?;
                    if inner_name == "Name" && inner == 8 {
                        info.version_name = Some(self.read_string()?);
                    } else {
                        self.skip(inner, depth + 1)?;
                    }
                },
                _ => self.skip(tag, depth + 1)?,
            }
        }
    }
    fn skip(&mut self, tag: u8, depth: usize) -> Option<()> {
        if depth > 64 {
            return None;
        }
        match tag {
            1 => self.skip_n(1),
            2 => self.skip_n(2),
            3 => self.skip_n(4),
            4 => self.skip_n(8),
            5 => self.skip_n(4),
            6 => self.skip_n(8),
            7 => {
                let len = self.read_i32()?;
                if len < 0 {
                    return None;
                }
                self.skip_n(len as usize)
            }
            8 => {
                let _ = self.read_string()?;
                Some(())
            }
            9 => {
                let elem = self.read_u8()?;
                let len = self.read_i32()?;
                if len < 0 {
                    return None;
                }
                for _ in 0..len {
                    self.skip(elem, depth + 1)?;
                }
                Some(())
            }
            10 => {
                loop {
                    let inner = self.read_u8()?;
                    if inner == 0 {
                        break;
                    }
                    let _ = self.read_string()?;
                    self.skip(inner, depth + 1)?;
                }
                Some(())
            }
            11 => {
                let len = self.read_i32()?;
                if len < 0 {
                    return None;
                }
                self.skip_n((len as usize).checked_mul(4)?)
            }
            12 => {
                let len = self.read_i32()?;
                if len < 0 {
                    return None;
                }
                self.skip_n((len as usize).checked_mul(8)?)
            }
            _ => None,
        }
    }
}

// 截图

fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        if bytes.len() < 24 {
            return None;
        }
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut pos = 2usize;
        while pos + 4 <= bytes.len() {
            if bytes[pos] != 0xFF {
                pos += 1;
                continue;
            }
            let marker = bytes[pos + 1];
            pos += 2;
            if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
                continue;
            }
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            if pos + 2 > bytes.len() {
                break;
            }
            let len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
            if len < 2 || pos + len > bytes.len() {
                break;
            }
            let is_sof = matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF);
            if is_sof && len >= 7 {
                let h = u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]) as u32;
                let w = u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]) as u32;
                if w > 0 && h > 0 {
                    return Some((w, h));
                }
            }
            pos += len;
        }
    }
    if (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) && bytes.len() >= 10 {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
    None
}

fn screenshot_metadata(path: &Path, kind: &str, meta: &mut BTreeMap<String, String>) -> Option<()> {
    if kind != "file" {
        return None;
    }
    let meta_file = fs::symlink_metadata(path).ok()?;
    if meta_file.len() > MAX_SCREENSHOT_BYTES {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut buf = Vec::new();
    file.by_ref().take(64 * 1024).read_to_end(&mut buf).ok()?;
    let (w, h) = image_dimensions(&buf)?;
    meta.insert("width".into(), w.to_string());
    meta.insert("height".into(), h.to_string());
    Some(())
}

/// 只按文件头判断是否为受支持的图片（截图列表用于过滤明显非图片的文件）
fn is_image_file(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut buf = Vec::new();
    if file.take(64 * 1024).read_to_end(&mut buf).is_err() {
        return false;
    }
    image_mime(&buf).is_some()
}

fn safe_screenshot_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && !name.contains(':')
}

fn screenshot_extension_ok(name: &str) -> bool {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
    )
}

fn resolve_screenshot_in(game_dir: &Path, name: &str) -> Result<(PathBuf, PathBuf), String> {
    if !safe_screenshot_name(name) {
        return Err("截图名称不合法".into());
    }
    if !screenshot_extension_ok(name) {
        return Err("不是受支持的图片文件".into());
    }
    let Some(screenshots) = category_dir(game_dir, "screenshots")? else {
        return Err("截图不存在".into());
    };
    let path = screenshots.join(name);
    let canon = path.canonicalize().map_err(|_| "截图不存在".to_string())?;
    if canon.parent() != Some(screenshots.as_path()) {
        return Err("截图路径越界".into());
    }
    let meta = fs::symlink_metadata(&path).map_err(|_| "截图不存在".to_string())?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("截图不存在".into());
    }
    if !is_image_file(&canon) {
        return Err("截图不是受支持的图片格式".into());
    }
    Ok((path, canon))
}

fn read_screenshot_in(game_dir: &Path, name: &str) -> Result<String, String> {
    let Some(screenshots) = category_dir(game_dir, "screenshots")? else {
        return Err("截图不存在".into());
    };
    let (_, canon) = resolve_screenshot_in(game_dir, name)?;
    let bytes = read_contained_file_checked(&screenshots, &canon, MAX_SCREENSHOT_BYTES)?;
    to_data_url(&bytes).ok_or_else(|| "截图不是受支持的图片格式".to_string())
}

/// 删除资源的安全路径校验：分类白名单 + 相对实例目录的 POSIX 路径 + 逐段拒绝符号链接。
fn delete_resource_in(game_dir: &Path, category: &str, path: &str) -> Result<(), String> {
    if !matches!(category, "mods" | "shaderpacks" | "resourcepacks") {
        return Err(format!("不允许删除该分类的资源：{category}"));
    }
    let sub = category_dir_name(category)?;
    let normalized = crate::instance::normalize_content_path(path)
        .ok_or_else(|| "资源路径不合法".to_string())?;
    let segments: Vec<&str> = normalized.split('/').collect();
    if segments.first().copied() != Some(sub) || segments.len() < 2 {
        return Err("资源路径不属于该分类".into());
    }
    for segment in &segments[1..] {
        if segment.is_empty() || *segment == "." || *segment == ".." {
            return Err("资源路径越界".into());
        }
    }
    let sources = crate::instance::read_content_sources_in(game_dir);
    if sources.is_modpack && matches!(category, "mods" | "resourcepacks") {
        return Err("整合包实例的模组与资源包不可删除".into());
    }
    let root = category_dir(game_dir, category)?.ok_or_else(|| "资源不存在".to_string())?;
    let relative: PathBuf = segments[1..].iter().collect();
    let mut target = root.clone();
    for part in relative.components() {
        target.push(part);
        let meta = fs::symlink_metadata(&target).map_err(|_| "资源不存在".to_string())?;
        if meta.file_type().is_symlink() {
            return Err("资源路径包含符号链接，拒绝删除".into());
        }
    }
    let meta = fs::symlink_metadata(&target).map_err(|_| "资源不存在".to_string())?;
    if meta.file_type().is_symlink() {
        return Err("资源路径包含符号链接，拒绝删除".into());
    }
    let canon = target
        .canonicalize()
        .map_err(|_| "资源不存在".to_string())?;
    if canon == root
        || !canon.starts_with(&root)
        || canon
            .strip_prefix(&root)
            .map(|p| p.as_os_str().is_empty())
            .unwrap_or(true)
    {
        return Err("资源路径越界".into());
    }
    match category {
        "shaderpacks" => {
            if meta.is_file() {
                fs::remove_file(&canon).map_err(|e| format!("删除资源失败: {e}"))?;
            } else if meta.is_dir() {
                if dir_contains_symlink(&canon) {
                    return Err("资源目录包含符号链接，拒绝删除".into());
                }
                fs::remove_dir_all(&canon).map_err(|e| format!("删除资源失败: {e}"))?;
            } else {
                return Err("资源类型不受支持".into());
            }
        }
        _ => {
            if !meta.is_file() {
                return Err("资源类型不受支持".into());
            }
            fs::remove_file(&canon).map_err(|e| format!("删除资源失败: {e}"))?;
        }
    }
    Ok(())
}

fn dir_contains_symlink(root: &Path) -> bool {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        for item in read_dir {
            let Ok(item) = item else { continue };
            let path = item.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                return true;
            }
            if meta.is_dir() {
                stack.push(path);
            }
        }
    }
    false
}

// 测试

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const PNG_1X1: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, b'I',
        b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
    ];

    fn gzip(data: &[u8]) -> Vec<u8> {
        use flate2::{write::GzEncoder, Compression};
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    fn zip_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn nbt_str(out: &mut Vec<u8>, tag: u8, name: &str) {
        out.push(tag);
        out.extend_from_slice(&(name.len() as u16).to_be_bytes());
        out.extend_from_slice(name.as_bytes());
    }

    fn nbt_string_value(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&(value.len() as u16).to_be_bytes());
        out.extend_from_slice(value.as_bytes());
    }

    fn level_dat(level_name: &str, version: &str, last_played: i64) -> Vec<u8> {
        let mut out = Vec::new();
        nbt_str(&mut out, 10, "");
        nbt_str(&mut out, 10, "Data");
        nbt_str(&mut out, 8, "LevelName");
        nbt_string_value(&mut out, level_name);
        nbt_str(&mut out, 4, "LastPlayed");
        out.extend_from_slice(&last_played.to_be_bytes());
        nbt_str(&mut out, 10, "Version");
        nbt_str(&mut out, 8, "Name");
        nbt_string_value(&mut out, version);
        out.push(0);
        out.push(0);
        out.push(0);
        gzip(&out)
    }

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("versions/demo");
        fs::create_dir_all(game.join("mods")).unwrap();
        fs::create_dir_all(game.join("resourcepacks")).unwrap();
        fs::create_dir_all(game.join("shaderpacks")).unwrap();
        fs::create_dir_all(game.join("saves")).unwrap();
        fs::create_dir_all(game.join("screenshots")).unwrap();
        dir
    }

    #[test]
    fn lists_fabric_mod_metadata() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        let json = br#"{"id":"example","name":"Example Mod","version":"1.2.3","authors":["Alice",{"name":"Bob"}],"description":"A test mod","schemaVersion":1}"#;
        fs::write(
            game.join("mods/example.jar"),
            zip_with(&[("fabric.mod.json", json)]),
        )
        .unwrap();
        let items = list_in(&game, "mods").unwrap();
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.name, "example.jar");
        assert_eq!(item.path, "mods/example.jar");
        assert_eq!(item.kind, "file");
        assert!(item.size.unwrap() > 0);
        assert!(item.modified.is_some());
        assert_eq!(
            item.metadata.get("modId").map(String::as_str),
            Some("example")
        );
        assert_eq!(
            item.metadata.get("name").map(String::as_str),
            Some("Example Mod")
        );
        assert_eq!(
            item.metadata.get("version").map(String::as_str),
            Some("1.2.3")
        );
        assert_eq!(
            item.metadata.get("authors").map(String::as_str),
            Some("Alice, Bob")
        );
        assert_eq!(
            item.metadata.get("description").map(String::as_str),
            Some("A test mod")
        );
        assert_eq!(
            item.metadata.get("loader").map(String::as_str),
            Some("fabric")
        );
    }

    #[test]
    fn lists_forge_mods_toml_metadata() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        let toml = r#"modLoader="javafml"
loaderVersion="[47,)"
license="MIT"
[[mods]]
modId="forge_example"
version="${file.jarVersion}"
displayName="Forge Example"
authors="Carol"
description='''
A long
description
'''
"#;
        let manifest = b"Manifest-Version: 1.0\nImplementation-Version: 9.9.9\n\n";
        fs::write(
            game.join("mods/forge.jar"),
            zip_with(&[
                ("META-INF/mods.toml", toml.as_bytes()),
                ("META-INF/MANIFEST.MF", manifest),
            ]),
        )
        .unwrap();
        let items = list_in(&game, "mods").unwrap();
        let m = &items[0].metadata;
        assert_eq!(m.get("modId").map(String::as_str), Some("forge_example"));
        assert_eq!(m.get("name").map(String::as_str), Some("Forge Example"));
        assert_eq!(m.get("version").map(String::as_str), Some("9.9.9"));
        assert_eq!(m.get("authors").map(String::as_str), Some("Carol"));
        assert_eq!(
            m.get("description").map(String::as_str),
            Some("A long\ndescription")
        );
        assert_eq!(m.get("loader").map(String::as_str), Some("forge"));
    }

    #[test]
    fn lists_neoforge_and_quilt_metadata() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        let toml = r#"modLoader="javafml"
license="MIT"
[[mods]]
modId="neo_example"
version="2.0.0"
displayName="Neo Example"
authors="Dana"
description="NeoForge mod"
"#;
        fs::write(
            game.join("mods/neo.jar"),
            zip_with(&[("META-INF/neoforge.mods.toml", toml.as_bytes())]),
        )
        .unwrap();
        let quilt = br#"{"schema_version":1,"quilt_loader":{"group":"org.example","id":"qid","version":"0.1.0","metadata":{"name":"Quilt Mod","description":"Quilt test","contributors":{"Eve":"Developer"}}}}"#;
        fs::write(
            game.join("mods/quilt.jar"),
            zip_with(&[("quilt.mod.json", quilt)]),
        )
        .unwrap();
        let items = list_in(&game, "mods").unwrap();
        let neo = items.iter().find(|i| i.name == "neo.jar").unwrap();
        assert_eq!(
            neo.metadata.get("modId").map(String::as_str),
            Some("neo_example")
        );
        assert_eq!(
            neo.metadata.get("loader").map(String::as_str),
            Some("neoforge")
        );
        let q = items.iter().find(|i| i.name == "quilt.jar").unwrap();
        assert_eq!(q.metadata.get("modId").map(String::as_str), Some("qid"));
        assert_eq!(
            q.metadata.get("name").map(String::as_str),
            Some("Quilt Mod")
        );
        assert_eq!(q.metadata.get("authors").map(String::as_str), Some("Eve"));
        assert_eq!(q.metadata.get("loader").map(String::as_str), Some("quilt"));
    }

    #[test]
    fn lists_supported_formats_for_resourcepack() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::write(
            game.join("resourcepacks/Pack.zip"),
            zip_with(&[(
                "pack.mcmeta",
                br#"{"pack":{"pack_format":22,"supported_formats":{"min_inclusive":15,"max_inclusive":22},"description":"Compat"}}"#,
            )]),
        )
        .unwrap();
        let items = list_in(&game, "resourcepacks").unwrap();
        let m = &items[0].metadata;
        assert_eq!(m.get("packFormat").map(String::as_str), Some("22"));
        assert_eq!(m.get("supportedFormats").map(String::as_str), Some("15-22"));
    }

    #[test]
    fn lists_resourcepack_zip_metadata_and_skips_directories() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        // 资源包列表只列 .zip；解压后的目录不会被当作条目。
        fs::create_dir_all(game.join("resourcepacks/My Pack")).unwrap();
        fs::write(
            game.join("resourcepacks/My Pack/pack.mcmeta"),
            br#"{"pack":{"pack_format":15,"description":{"text":"Pretty pack"}}}"#,
        )
        .unwrap();
        fs::write(
            game.join("resourcepacks/packed.zip"),
            zip_with(&[
                (
                    "pack.mcmeta",
                    br#"{"pack":{"pack_format":22,"description":"Zip pack"}}"#,
                ),
                ("pack.png", PNG_1X1),
            ]),
        )
        .unwrap();
        let items = list_in(&game, "resourcepacks").unwrap();
        assert_eq!(items.len(), 1);
        let pack = &items[0];
        assert_eq!(pack.name, "packed.zip");
        assert_eq!(pack.kind, "file");
        assert_eq!(pack.path, "resourcepacks/packed.zip");
        assert_eq!(
            pack.metadata.get("packFormat").map(String::as_str),
            Some("22")
        );
        assert_eq!(
            pack.metadata.get("description").map(String::as_str),
            Some("Zip pack")
        );
        assert!(pack
            .metadata
            .get("icon")
            .unwrap()
            .starts_with("data:image/png;base64,"));
    }

    #[test]
    fn lists_save_metadata_from_level_dat() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        let world = game.join("saves/My World");
        fs::create_dir_all(&world).unwrap();
        fs::write(
            world.join("level.dat"),
            level_dat("My World", "1.21.1", 1_700_000_000_000),
        )
        .unwrap();
        fs::write(world.join("icon.png"), PNG_1X1).unwrap();
        let items = list_in(&game, "saves").unwrap();
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.path, "saves/My World");
        assert_eq!(item.kind, "directory");
        let m = &item.metadata;
        assert_eq!(m.get("levelName").map(String::as_str), Some("My World"));
        assert_eq!(m.get("versionName").map(String::as_str), Some("1.21.1"));
        assert_eq!(
            m.get("lastPlayed").map(String::as_str),
            Some("1700000000000")
        );
        assert!(m.get("sizeOnDisk").is_some());
        assert!(m.get("icon").unwrap().starts_with("data:image/png;base64,"));
    }

    #[test]
    fn lists_and_reads_screenshots() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::write(game.join("screenshots/shot.png"), PNG_1X1).unwrap();
        let items = list_in(&game, "screenshots").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].size, Some(PNG_1X1.len() as u64));
        assert_eq!(
            items[0].metadata.get("width").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            items[0].metadata.get("height").map(String::as_str),
            Some("1")
        );
        let url = read_screenshot_in(&game, "shot.png").unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        let decoded = BASE64.decode(url.split_once(',').unwrap().1).unwrap();
        assert_eq!(decoded, PNG_1X1);
    }

    #[test]
    fn screenshot_list_skips_non_image_entries() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::write(game.join("screenshots/shot.png"), PNG_1X1).unwrap();
        fs::write(game.join("screenshots/notes.txt"), b"hello").unwrap();
        fs::create_dir_all(game.join("screenshots/nested.png")).unwrap();
        fs::write(game.join("screenshots/not-an-image.png"), b"plain text").unwrap();
        let items = list_in(&game, "screenshots").unwrap();
        assert_eq!(
            items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
            vec!["shot.png"]
        );
        let list = list_in(&game, "screenshots").unwrap();
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn rejects_non_image_content_even_with_image_extension() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::write(game.join("screenshots/fake.png"), b"not an image").unwrap();
        assert!(read_screenshot_in(&game, "fake.png").is_err());
    }

    #[test]
    fn missing_category_returns_empty_list() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::remove_dir_all(game.join("mods")).unwrap();
        assert!(list_in(&game, "mods").unwrap().is_empty());
    }

    #[test]
    fn rejects_unknown_category_and_traversal() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        for bad in ["", "..", "../mods", "mods/../saves", "other"] {
            assert!(list_in(&game, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn rejects_unsafe_instance_ids_and_dirs() {
        for bad in ["", ".", "..", "a/b", "a\\b", "../x"] {
            assert!(!safe_instance_id(bad), "{bad}");
            assert!(resolve_instance_dir(bad).is_err(), "{bad}");
        }
        let root = tempfile::tempdir().unwrap();
        let versions = root.path().join("versions");
        fs::create_dir_all(versions.join("ok")).unwrap();
        fs::create_dir_all(root.path().join("outside")).unwrap();
        assert!(validate_instance_dir(&versions, &versions.join("ok")).is_ok());
        assert!(validate_instance_dir(&versions, &root.path().join("outside")).is_err());
        assert!(validate_instance_dir(&versions, &versions.join("missing")).is_err());
    }

    #[test]
    fn rejects_screenshot_name_traversal() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::write(game.join("screenshots/shot.png"), PNG_1X1).unwrap();
        fs::write(game.join("secret.png"), PNG_1X1).unwrap();
        for bad in [
            "",
            ".",
            "..",
            "../secret.png",
            "a/shot.png",
            "a\\shot.png",
            "/etc/passwd",
            "C:shot.png",
            "../mods/x.png",
        ] {
            assert!(read_screenshot_in(&game, bad).is_err(), "{bad}");
        }
        assert!(read_screenshot_in(&game, "shot.txt").is_err());
        assert!(read_screenshot_in(&game, "missing.png").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn skips_symlink_entries_and_rejects_symlink_category() {
        use std::os::unix::fs::symlink;
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::write(dir.path().join("outside.jar"), b"secret").unwrap();
        symlink(dir.path().join("outside.jar"), game.join("mods/link.jar")).unwrap();
        let items = list_in(&game, "mods").unwrap();
        assert!(items.is_empty());
        fs::remove_dir_all(game.join("shaderpacks")).unwrap();
        fs::create_dir_all(dir.path().join("outside_shaders")).unwrap();
        symlink(dir.path().join("outside_shaders"), game.join("shaderpacks")).unwrap();
        assert!(list_in(&game, "shaderpacks").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_screenshot_file() {
        use std::os::unix::fs::symlink;
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        let outside = dir.path().join("outside.png");
        fs::write(&outside, PNG_1X1).unwrap();
        symlink(&outside, game.join("screenshots/link.png")).unwrap();
        assert!(list_in(&game, "screenshots").unwrap().is_empty());
        assert!(read_screenshot_in(&game, "link.png").is_err());
    }

    #[test]
    fn screenshot_dimensions_support_jpeg() {
        // SOI + SOF0 marker: height=2, width=3
        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x02, 0x00, 0x03, 0x03, 0x01, 0x11,
            0x00, 0x02, 0x11, 0x00, 0x03, 0x11, 0x00, 0xFF, 0xD9,
        ];
        assert_eq!(image_dimensions(&jpeg), Some((3, 2)));
    }

    #[test]
    fn recursively_lists_mods_only_jars() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::create_dir_all(game.join("mods/nested/deeper")).unwrap();
        fs::write(game.join("mods/top.jar"), b"top").unwrap();
        fs::write(game.join("mods/readme.txt"), b"skip").unwrap();
        fs::write(game.join("mods/not-a-jar.zip"), b"skip").unwrap();
        fs::write(game.join("mods/nested/deeper/inner.jar"), b"inner").unwrap();
        fs::create_dir_all(game.join("mods/folder.jar")).unwrap();
        let items = list_in(&game, "mods").unwrap();
        let paths: Vec<&str> = items.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths, vec!["mods/nested/deeper/inner.jar", "mods/top.jar"]);
        assert_eq!(items[0].name, "inner.jar");
        assert_eq!(items[0].kind, "file");
    }

    #[cfg(unix)]
    #[test]
    fn recursive_scan_skips_symlinked_dirs_and_files() {
        use std::os::unix::fs::symlink;
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.jar"), b"secret").unwrap();
        symlink(&outside, game.join("mods/linked")).unwrap();
        symlink(outside.join("secret.jar"), game.join("mods/link.jar")).unwrap();
        fs::write(game.join("mods/real.jar"), b"real").unwrap();
        let items = list_in(&game, "mods").unwrap();
        assert_eq!(
            items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
            vec!["real.jar"]
        );
    }

    #[test]
    fn recursively_lists_resourcepacks_only_zips() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::create_dir_all(game.join("resourcepacks/nested/More")).unwrap();
        fs::write(
            game.join("resourcepacks/root.zip"),
            zip_with(&[("pack.mcmeta", b"{\"pack\":{\"pack_format\":22}}")]),
        )
        .unwrap();
        fs::write(game.join("resourcepacks/nested/inner.zip"), b"zip").unwrap();
        fs::write(game.join("resourcepacks/nested/ignore.txt"), b"skip").unwrap();
        fs::create_dir_all(game.join("resourcepacks/nested/dir-pack")).unwrap();
        fs::write(
            game.join("resourcepacks/nested/dir-pack/pack.mcmeta"),
            b"{}",
        )
        .unwrap();
        let items = list_in(&game, "resourcepacks").unwrap();
        assert_eq!(
            items.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(),
            vec!["resourcepacks/nested/inner.zip", "resourcepacks/root.zip"]
        );
        assert_eq!(items[0].name, "inner.zip");
    }

    #[test]
    fn shaderpack_listing_keeps_top_level_zips_and_dirs_and_reads_config() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::write(
            game.join("shaderpacks/zip_shader.zip"),
            zip_with(&[(".", b"")]),
        )
        .unwrap();
        fs::write(game.join("shaderpacks/zip_shader.zip.txt"), "zipcfg").unwrap();
        fs::write(game.join("shaderpacks/zip_shader.txt"), "zipfallback").unwrap();
        fs::create_dir_all(game.join("shaderpacks/folder_shader")).unwrap();
        fs::write(game.join("shaderpacks/folder_shader.txt"), "foldercfg").unwrap();
        fs::write(game.join("shaderpacks/notes.txt"), "hidden").unwrap();
        fs::write(game.join("shaderpacks/unpacked.zip"), b"zip").unwrap();
        let items = list_in(&game, "shaderpacks").unwrap();
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["folder_shader", "unpacked.zip", "zip_shader.zip"]
        );
        // 优先 pack.zip.txt，而不是 pack.txt 后备
        let zipped = items.iter().find(|i| i.name == "zip_shader.zip").unwrap();
        assert_eq!(
            zipped.metadata.get("shaderConfig").map(String::as_str),
            Some("zipcfg")
        );
        let unpacked = items.iter().find(|i| i.name == "folder_shader").unwrap();
        assert_eq!(
            unpacked.metadata.get("shaderConfig").map(String::as_str),
            Some("foldercfg")
        );
        // 没有同名配置的光影包不应有 shaderConfig
        let no_cfg = items.iter().find(|i| i.name == "unpacked.zip").unwrap();
        assert!(no_cfg.metadata.get("shaderConfig").is_none());
    }

    #[test]
    fn shaderpack_config_falls_back_to_stem_txt() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::write(game.join("shaderpacks/pack.zip"), b"zip").unwrap();
        fs::write(game.join("shaderpacks/pack.txt"), "fallback").unwrap();
        let items = list_in(&game, "shaderpacks").unwrap();
        let item = items.iter().find(|i| i.name == "pack.zip").unwrap();
        assert_eq!(
            item.metadata.get("shaderConfig").map(String::as_str),
            Some("fallback")
        );
    }

    #[test]
    fn shaderpack_config_only_reads_bounded_text_files() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::write(game.join("shaderpacks/pack.zip"), b"zip").unwrap();
        let big = "a".repeat((MAX_TEXT_BYTES + 1) as usize);
        fs::write(game.join("shaderpacks/pack.zip.txt"), big).unwrap();
        let items = list_in(&game, "shaderpacks").unwrap();
        let item = items.iter().find(|i| i.name == "pack.zip").unwrap();
        assert!(item.metadata.get("shaderConfig").is_none());
    }

    #[test]
    fn open_directory_commands_are_registered_with_tauri() {
        let lib = include_str!("lib.rs");
        for command in [
            "instance_browser::list_instance_installed",
            "instance_browser::read_instance_screenshot",
            "instance_browser::open_instance_content_directory",
            "instance_browser::open_minecraft_directory",
            "instance_browser::get_instance_content_context",
            "instance_browser::delete_instance_resource",
            "instance_browser::open_instance_screenshot",
        ] {
            assert!(lib.contains(command), "缺少命令注册: {command}");
        }
    }

    #[test]
    fn ensure_category_dir_creates_missing_and_rejects_symlink() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::remove_dir_all(game.join("shaderpacks")).unwrap();
        let created = ensure_category_dir_in(&game, "shaderpacks").unwrap();
        assert!(created.is_dir());
        // 再调用返回同一目录
        assert_eq!(
            ensure_category_dir_in(&game, "shaderpacks").unwrap(),
            created
        );
        assert!(ensure_category_dir_in(&game, "unknown").is_err());
        // 分类目录是符号链接时拒绝
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            fs::remove_dir_all(game.join("screenshots")).unwrap();
            let outside = dir.path().join("outside-shots");
            fs::create_dir_all(&outside).unwrap();
            symlink(&outside, game.join("screenshots")).unwrap();
            assert!(ensure_category_dir_in(&game, "screenshots").is_err());
        }
    }

    #[test]
    fn malformed_level_dat_is_ignored() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        let world = game.join("saves/Broken");
        fs::create_dir_all(&world).unwrap();
        fs::write(world.join("level.dat"), b"not gzip").unwrap();
        let items = list_in(&game, "saves").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].metadata.get("levelName").map(String::as_str),
            Some("Broken")
        );
    }

    #[test]
    fn lists_locked_state_for_modpack_and_user_unlock() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::write(game.join("mods/pack.jar"), b"x").unwrap();
        fs::write(game.join("mods/user.jar"), b"x").unwrap();
        fs::write(game.join("resourcepacks/pack.zip"), b"x").unwrap();
        fs::write(game.join("resourcepacks/user.zip"), b"x").unwrap();
        crate::instance::mark_modpack_installed(
            &game,
            &["mods/pack.jar".into(), "resourcepacks/pack.zip".into()],
        )
        .unwrap();
        let user_dir = game.clone();
        // content/sources 的 record_user_paths_in 是私有函数；直接写来源文件验证列表读取。
        let mut sources = crate::instance::read_content_sources_in(&game);
        sources.user_paths.push("mods/user.jar".into());
        sources.user_paths.push("resourcepacks/user.zip".into());
        fs::write(
            user_dir.join(crate::instance::CONTENT_SOURCES_FILE),
            serde_json::to_string_pretty(&sources).unwrap(),
        )
        .unwrap();
        let mods = list_in(&game, "mods").unwrap();
        let by_name = |name: &str| mods.iter().find(|i| i.name == name).unwrap();
        assert_eq!(by_name("pack.jar").locked, Some(true));
        assert_eq!(by_name("user.jar").locked, Some(false));
        let packs = list_in(&game, "resourcepacks").unwrap();
        assert_eq!(
            packs.iter().find(|i| i.name == "pack.zip").unwrap().locked,
            Some(true)
        );
        // 资源包即使用户经启动器添加也保持锁定
        assert_eq!(
            packs.iter().find(|i| i.name == "user.zip").unwrap().locked,
            Some(true)
        );
        // 其它分类不返回 locked
        fs::write(game.join("screenshots/s.png"), PNG_1X1).unwrap();
        let shots = list_in(&game, "screenshots").unwrap();
        assert_eq!(shots[0].locked, None);
    }

    #[test]
    fn deletes_plain_mods_and_rejects_unknown_category_paths() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::write(game.join("mods/a.jar"), b"x").unwrap();
        fs::write(game.join("resourcepacks/r.zip"), b"x").unwrap();
        delete_resource_in(&game, "mods", "mods/a.jar").unwrap();
        assert!(!game.join("mods/a.jar").exists());
        delete_resource_in(&game, "resourcepacks", "resourcepacks/r.zip").unwrap();
        assert!(!game.join("resourcepacks/r.zip").exists());
        for (category, path) in [
            ("mods", "mods/../resourcepacks/r.zip"),
            ("mods", "/mods/a.jar"),
            ("mods", "resourcepacks/r.zip"),
            ("saves", "saves/world"),
            ("screenshots", "screenshots/s.png"),
            ("mods", "mods/missing.jar"),
        ] {
            assert!(
                delete_resource_in(&game, category, path).is_err(),
                "{category} {path}"
            );
        }
    }

    #[test]
    fn modpack_delete_rejects_all_mods_and_resourcepacks() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::write(game.join("mods/pack.jar"), b"x").unwrap();
        fs::write(game.join("mods/user.jar"), b"x").unwrap();
        fs::write(game.join("resourcepacks/pack.zip"), b"x").unwrap();
        fs::write(game.join("shaderpacks/sh.zip"), b"x").unwrap();
        crate::instance::mark_modpack_installed(
            &game,
            &["mods/pack.jar".into(), "resourcepacks/pack.zip".into()],
        )
        .unwrap();
        let mut sources = crate::instance::read_content_sources_in(&game);
        sources.user_paths.push("mods/user.jar".into());
        fs::write(
            game.join(crate::instance::CONTENT_SOURCES_FILE),
            serde_json::to_string_pretty(&sources).unwrap(),
        )
        .unwrap();
        assert!(delete_resource_in(&game, "mods", "mods/pack.jar").is_err());
        assert!(game.join("mods/pack.jar").exists());
        assert!(delete_resource_in(&game, "resourcepacks", "resourcepacks/pack.zip").is_err());
        assert!(game.join("resourcepacks/pack.zip").exists());
        assert!(delete_resource_in(&game, "mods", "mods/user.jar").is_err());
        assert!(game.join("mods/user.jar").exists());
        // 光影包不受整合包锁定限制
        delete_resource_in(&game, "shaderpacks", "shaderpacks/sh.zip").unwrap();
        assert!(!game.join("shaderpacks/sh.zip").exists());
    }

    #[test]
    fn deletes_unpacked_shaderpack_directory_only() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::create_dir_all(game.join("shaderpacks/packdir/sub")).unwrap();
        fs::write(game.join("shaderpacks/packdir/sub/a.txt"), b"x").unwrap();
        delete_resource_in(&game, "shaderpacks", "shaderpacks/packdir").unwrap();
        assert!(!game.join("shaderpacks/packdir").exists());
    }

    #[cfg(unix)]
    #[test]
    fn delete_rejects_symlinks_and_symlinked_parents() {
        use std::os::unix::fs::symlink;
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        let outside = dir.path().join("outside.jar");
        fs::write(&outside, b"secret").unwrap();
        symlink(&outside, game.join("mods/link.jar")).unwrap();
        assert!(delete_resource_in(&game, "mods", "mods/link.jar").is_err());
        assert!(outside.exists());
        fs::create_dir_all(dir.path().join("outside_dir/nested")).unwrap();
        fs::write(dir.path().join("outside_dir/nested/x.jar"), b"x").unwrap();
        symlink(dir.path().join("outside_dir"), game.join("mods/linked")).unwrap();
        assert!(delete_resource_in(&game, "mods", "mods/linked/nested/x.jar").is_err());
        assert!(dir.path().join("outside_dir/nested/x.jar").exists());
    }

    #[test]
    fn resourcepack_local_metadata_only_reads_explicit_fields() {
        let dir = fixture();
        let game = dir.path().join("versions/demo");
        fs::write(
            game.join("resourcepacks/Explicit.zip"),
            zip_with(&[
                (
                    "pack.mcmeta",
                    br#"{"pack":{"pack_format":22,"description":"Pack","version":"1.4.2","author":"Ada"}}"#,
                ),
                ("README.md", b"# Pack\nThis is a description"),
            ]),
        )
        .unwrap();
        let items = list_in(&game, "resourcepacks").unwrap();
        let m = &items[0].metadata;
        assert_eq!(m.get("version").map(String::as_str), Some("1.4.2"));
        assert_eq!(m.get("authors").map(String::as_str), Some("Ada"));
        assert!(m
            .get("localDescription")
            .unwrap()
            .contains("This is a description"));
        // 未声明 version/author 时不猜测
        fs::write(
            game.join("resourcepacks/Plain.zip"),
            zip_with(&[(
                "pack.mcmeta",
                br#"{"pack":{"pack_format":22,"description":"Plain"}}"#,
            )]),
        )
        .unwrap();
        let plain = list_in(&game, "resourcepacks").unwrap();
        let plain = plain.iter().find(|i| i.name == "Plain.zip").unwrap();
        assert!(plain.metadata.get("version").is_none());
        assert!(plain.metadata.get("authors").is_none());
    }
}
