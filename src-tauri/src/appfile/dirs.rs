use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Ok, Result};
use directories::ProjectDirs;

pub fn project() -> Result<ProjectDirs> {
    directories::ProjectDirs::from("top", "xiaosuoaa", "tmml")
        .context("无法确定系统项目目录，请检查环境变量")
}

pub fn config() -> Result<PathBuf> {
    let binding: ProjectDirs = project()?;
    let config: &Path = binding.config_dir();
    fs::create_dir_all(config)?;
    return Ok(config.to_path_buf());
}

pub fn log() -> Result<PathBuf> {
    let log = config()?.join("logs");
    fs::create_dir(&log)?;
    return Ok(log);
}

pub fn dot_minecraft() -> Result<PathBuf> {
    let dot = config()?.join(".minecraft");
    fs::create_dir_all(&dot)?;
    return Ok(dot);
}

/// 启动器自建 JDK 目录（下载的运行时落盘于此，与系统安装的 Java 隔离）
pub fn jdk_root() -> Result<PathBuf> {
    let root = config()?.join("jdk");
    fs::create_dir_all(&root)?;
    return Ok(root);
}

/// 自定义外观背景图目录：用户选中的图片会被复制到这里，配置中只记录文件名，
/// 因此原图被移动/删除后主题仍然可用。
pub fn backgrounds() -> Result<PathBuf> {
    let root = config()?.join("backgrounds");
    fs::create_dir_all(&root)?;
    return Ok(root);
}
