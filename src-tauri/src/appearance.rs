//! 外观主题：自定义背景图的导入/读取与窗口特效。
//!
//! 设计要点：
//! - 用户选中的图片会被**复制**到 `backgrounds/` 目录并按内容 SHA-1 命名，
//!   配置里只记录文件名，因此原图被移动/删除后主题依然可用，重复导入也不会产生多份副本；
//! - 图片通过 base64 data URL 回传给前端，避免为 assetProtocol 额外配置路径白名单
//!   （启动器数据目录来自 `ProjectDirs::config_dir()`，与 Tauri 的 `$APPDATA` 解析结果不一致）；
//! - 透明窗口特效只覆盖 Windows（Tauri 的窗口特效仅支持 Windows / macOS），
//!   Linux 由合成器决定，因此这里只「尝试」应用并静默降级。

use std::path::{Path, PathBuf};

use base64::Engine;
use sha1::{Digest, Sha1};
use tauri::window::EffectsBuilder;
use tauri::WebviewWindow;

use crate::appfile::dirs;
use crate::config::AppearanceScheme;

/// 允许导入的图片扩展名 → MIME。既是白名单，也用于读取时拼装 data URL。
const ALLOWED_IMAGE_EXTENSIONS: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("webp", "image/webp"),
    ("gif", "image/gif"),
    ("bmp", "image/bmp"),
];

/// 单张背景图大小上限（32 MiB）：避免超大图拖慢 WebView 合成与内存占用
const MAX_BACKGROUND_BYTES: u64 = 32 * 1024 * 1024;

fn mime_of_extension(ext: &str) -> Option<&'static str> {
    let lower = ext.to_ascii_lowercase();
    ALLOWED_IMAGE_EXTENSIONS
        .iter()
        .find(|(allowed, _)| *allowed == lower)
        .map(|(_, mime)| *mime)
}

/// 背景图在 `backgrounds/` 下的完整路径。
///
/// 只取文件名部分，杜绝 `../` 之类的路径穿越；空文件名视为非法。
fn background_path(name: &str) -> Result<PathBuf, String> {
    if name.trim().is_empty() {
        return Err("背景图文件名为空".into());
    }
    let file_name = Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| "非法的背景图文件名".to_string())?;
    if file_name.trim().is_empty() {
        return Err("非法的背景图文件名".into());
    }
    let dir = dirs::backgrounds().map_err(|e| e.to_string())?;
    Ok(dir.join(file_name))
}

fn human_size(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    format!("{:.1} MB", bytes as f64 / MIB)
}

/// 导入背景图：校验扩展名与大小后按内容 SHA-1 命名复制到 `backgrounds/`，返回文件名。
#[tauri::command]
pub async fn import_background_image(source_path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || import_background_image_blocking(&source_path))
        .await
        .map_err(|e| format!("导入背景图任务失败: {e}"))?
}

fn import_background_image_blocking(source_path: &str) -> Result<String, String> {
    let source = PathBuf::from(source_path);
    let meta = std::fs::metadata(&source).map_err(|e| format!("无法读取所选图片: {e}"))?;
    if !meta.is_file() {
        return Err("所选路径不是一个文件".into());
    }
    if meta.len() > MAX_BACKGROUND_BYTES {
        return Err(format!(
            "图片过大（{}），请选择 {} 以内的图片",
            human_size(meta.len()),
            human_size(MAX_BACKGROUND_BYTES)
        ));
    }

    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if mime_of_extension(&ext).is_none() {
        return Err(format!(
            "不支持的图片格式「.{}」，仅支持 png / jpg / jpeg / webp / gif / bmp",
            if ext.is_empty() { "未知" } else { &ext }
        ));
    }

    let bytes = std::fs::read(&source).map_err(|e| format!("读取图片失败: {e}"))?;
    let digest = Sha1::digest(&bytes);
    let name = format!("{}.{}", hex::encode(&digest[..]), ext);

    let target = background_path(&name)?;
    if !target.exists() {
        std::fs::write(&target, &bytes).map_err(|e| format!("保存背景图失败: {e}"))?;
    }

    tracing::info!("已导入背景图 {}", name);
    Ok(name)
}

/// 读取 `backgrounds/` 下的背景图为 data URL；文件不存在或格式不支持时返回 `None`。
#[tauri::command]
pub async fn read_background_image(name: String) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || read_background_image_blocking(&name))
        .await
        .map_err(|e| format!("读取背景图任务失败: {e}"))?
}

fn read_background_image_blocking(name: &str) -> Result<Option<String>, String> {
    if name.trim().is_empty() {
        return Ok(None);
    }
    let path = background_path(name)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let Some(mime) = mime_of_extension(&ext) else {
        return Ok(None);
    };

    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        // 图片被手动删除属于可预期的降级场景：回退为纯色，不打扰用户
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("读取背景图失败: {e}")),
    };

    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(Some(format!("data:{mime};base64,{encoded}")))
}

/// 删除 `backgrounds/` 下的背景图（文件已不存在视为成功）。
#[tauri::command]
pub async fn delete_background_image(name: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        if name.trim().is_empty() {
            return Ok(());
        }
        let path = background_path(&name)?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("删除背景图失败: {e}")),
        }
    })
    .await
    .map_err(|e| format!("删除背景图任务失败: {e}"))?
}

/// 应用窗口外观方案：透明方案尝试开启亚克力，其余方案清除特效。
///
/// 特效失败（系统不支持 / 合成器不支持）只记录日志并静默降级为透明窗口，
/// 不影响正常使用。
#[tauri::command]
pub fn apply_window_appearance(window: WebviewWindow, scheme: AppearanceScheme) -> Result<(), String> {
    let effects = match scheme {
        AppearanceScheme::Transparent => Some(transparent_effects().build()),
        AppearanceScheme::None | AppearanceScheme::Custom => None,
    };
    if let Err(e) = window.set_effects(effects) {
        tracing::warn!("应用窗口特效失败，已降级为透明窗口: {}", e);
    }
    Ok(())
}

/// 透明方案的窗口特效集合。
///
/// Tauri 的窗口特效仅实现了 Windows / macOS（Linux 由合成器决定），
/// 本项目不构建 macOS，因此只有 Windows 会真正带上亚克力效果，
/// 其余平台返回空集合，由「透明窗口 + 半透明表面色」兜底。
fn transparent_effects() -> EffectsBuilder {
    #[cfg(windows)]
    {
        use tauri::window::Effect;
        EffectsBuilder::new().effect(Effect::Acrylic)
    }
    #[cfg(not(windows))]
    {
        EffectsBuilder::new()
    }
}
