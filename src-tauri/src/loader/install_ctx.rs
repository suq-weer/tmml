//! 加载器安装上下文：一次「原版已下载、待装加载器」的全部本地路径与信息。

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use tauri::AppHandle;

use crate::downloader::{
    core::{DownloadPhase, PhaseProgress},
    deserializer::VersionContent,
};

pub struct InstallContext {
    /// 实例目录 versions/<dir>
    pub game_dir: PathBuf,
    /// .minecraft/libraries
    pub libraries_dir: PathBuf,
    /// .minecraft（供处理器 {ROOT} 变量使用，{ROOT}/libraries 即库目录）
    pub dot_minecraft: PathBuf,
    /// 原版客户端 versions/<dir>/<version_id>.jar
    pub client_jar: PathBuf,
    /// java 可执行文件（绝对路径或仅 java）
    pub java_bin: String,
    /// 原版版本 JSON（作为合并基底）
    pub base: VersionContent,
    /// Tauri 应用句柄，用于向前端推送安装进度
    pub app: AppHandle,
    /// 进度事件使用的版本号（与下载 Toast 的 versionId 一致）
    pub version_id: String,
    /// 本次安装的唯一标识（＝实例目录名），用于区分多实例并发的进度与取消
    pub install_id: String,
    /// 取消标志，贯穿加载器安装全过程
    pub cancel: Arc<AtomicBool>,
}

impl InstallContext {
    /// 处理器/下载用的独立临时目录（安装失败即清理）
    pub fn temp_dir(&self) -> PathBuf {
        self.game_dir.join(".loader-tmp")
    }

    pub fn minecraft_version(&self) -> &str {
        &self.base.id
    }

    /// 本次安装是否已被取消
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// 取消则返回错误；供各安装阶段作为检查点使用
    pub fn check_cancel(&self) -> anyhow::Result<()> {
        if self.is_cancelled() {
            anyhow::bail!("安装已取消");
        }
        Ok(())
    }

    /// 构造一个加载器安装阶段的进度上报器，复用原版下载的进度事件格式
    pub(crate) fn progress(
        &self,
        phase: DownloadPhase,
        count: u64,
        bytes_total: u64,
    ) -> PhaseProgress {
        PhaseProgress::new(
            self.app.clone(),
            self.version_id.clone(),
            self.install_id.clone(),
            phase,
            count,
            bytes_total,
        )
    }
}
