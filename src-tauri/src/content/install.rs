//! 内容文件落盘安装：把依赖解析产出的 [`InstallFile`] 清单写入目标实例目录。
//!
//! 复用 [`crate::downloader::core`] 的下载原语（临时分片 + SHA-1 校验 + 原子改名 +
//! 断点续传），并提供与「原版下载」一致的进度事件与取消语义。
//!
//! 安全约束：所有目标路径必须是实例目录内的安全相对路径；逐段拒绝符号链接；
//! 被整合包锁定的既有文件不得被覆盖；资源升级仅在下载与校验全部成功后替换旧文件，
//! 任何失败都保留旧文件。

use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use serde::Deserialize;
use tauri::Emitter;

use super::{ContentKind, InstallFile};
use crate::config::MainConfig;
use crate::downloader::core::{
    self, DownloadFinished, DownloadPhase, PhaseProgress, DOWNLOAD_FINISHED_EVENT,
};
use crate::downloader::sources;
use crate::instance;
use crate::{tasks::Registration, ToastPayload, TOAST_EVENT};

/// 资源升级请求：主文件替换实例内已有的旧文件，其余依赖照常安装。
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ContentUpgrade {
    /// 旧条目相对实例目录的 POSIX 路径（如 `mods/old.jar`、`mods/A/old.jar`）
    pub path: String,
    /// 本次主文件的新文件名（纯文件名）
    pub filename: String,
    /// 本次主文件所属的远程版本 id（用于确认主文件）
    pub version_id: String,
}

/// 清洗远端文件名：只接受纯文件名，拒绝路径分隔符、`..` 与绝对路径。
pub fn sanitize_file_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        bail!("文件名为空，已跳过");
    }
    if name.contains('/') || name.contains('\\') {
        bail!("文件名包含路径分隔符，已拒绝: {raw}");
    }
    if name == "." || name == ".." || name.contains('\0') || name.contains(':') {
        bail!("非法文件名: {raw}");
    }
    Ok(name.to_string())
}

/// 把相对实例目录的 POSIX 路径拆成安全路径段：必须是 `category/` 下的多段路径。
fn split_safe_rel(raw: &str, category: &str) -> Result<Vec<String>> {
    if raw.is_empty()
        || raw.starts_with('/')
        || raw.contains('\\')
        || raw.contains('\0')
        || raw.contains(':')
    {
        bail!("路径不是安全的实例内相对路径: {raw}");
    }
    let segments: Vec<String> = raw.split('/').map(ToString::to_string).collect();
    if segments.len() < 2
        || segments
            .iter()
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        bail!("路径越界或包含非法路径段: {raw}");
    }
    if segments[0] != category {
        bail!("路径不在 {category}/ 目录下: {raw}");
    }
    Ok(segments)
}

/// 逐段检查路径并返回绝对路径：拒绝符号链接、父级不是目录、越界路径。
/// `must_exist` 为真时要求最后一段是已存在的普通文件。
fn safe_existing_or_new(root: &Path, segments: &[String], must_exist: bool) -> Result<PathBuf> {
    let root_meta = std::fs::symlink_metadata(root)
        .with_context(|| format!("读取目录 {} 失败", root.display()))?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        bail!("目录不是普通目录: {}", root.display());
    }
    let root_canon = root
        .canonicalize()
        .with_context(|| format!("目录不可用: {}", root.display()))?;
    if segments.is_empty()
        || segments.iter().any(|segment| {
            segment.is_empty()
                || segment == "."
                || segment == ".."
                || segment.contains('/')
                || segment.contains('\\')
                || segment.contains('\0')
        })
    {
        bail!("非法路径段");
    }
    let mut current = root.to_path_buf();
    for (index, segment) in segments.iter().enumerate() {
        current.push(segment);
        let last = index + 1 == segments.len();
        match std::fs::symlink_metadata(&current) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    bail!("目标路径包含符号链接: {}", current.display());
                }
                if !last && !meta.is_dir() {
                    bail!("目标路径的父级不是目录: {}", current.display());
                }
                if last && meta.is_dir() {
                    bail!("目标路径是目录: {}", current.display());
                }
                if last && must_exist && !meta.is_file() {
                    bail!("目标不是普通文件: {}", current.display());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if must_exist {
                    bail!("目标文件不存在: {}", current.display());
                }
                if !last {
                    bail!("目标父目录不存在: {}", current.display());
                }
            }
            Err(error) => {
                return Err(error).with_context(|| format!("读取 {} 失败", current.display()))
            }
        }
    }
    let parent = current
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| root.to_path_buf());
    let parent_canon = parent
        .canonicalize()
        .with_context(|| format!("父目录不可用: {}", parent.display()))?;
    if !parent_canon.starts_with(&root_canon) {
        bail!("目标路径越界: {}", current.display());
    }
    Ok(current)
}

/// 确保实例目录下的分类目录存在且为普通目录（拒绝符号链接）。
fn ensure_category_root(game_dir: &Path, category: &str) -> Result<PathBuf> {
    let meta = std::fs::symlink_metadata(game_dir)
        .with_context(|| format!("实例目录不可用: {}", game_dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        bail!("实例目录不是普通目录");
    }
    let dir = game_dir.join(category);
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                bail!("分类目录不是普通目录: {}", dir.display());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(&dir)
                .with_context(|| format!("创建 {} 目录失败", dir.display()))?;
        }
        Err(error) => {
            return Err(error).with_context(|| format!("读取 {} 失败", dir.display()))
        }
    }
    let game_canon = game_dir
        .canonicalize()
        .with_context(|| format!("实例目录不可用: {}", game_dir.display()))?;
    let dir_canon = dir
        .canonicalize()
        .with_context(|| format!("分类目录不可用: {}", dir.display()))?;
    if dir_canon.parent() != Some(game_canon.as_path()) {
        bail!("分类目录越界: {}", dir.display());
    }
    Ok(dir)
}

fn ensure_unlocked(instance_id: &str, path: &str, what: &str) -> Result<()> {
    if instance::is_locked_path(instance_id, path)
        .with_context(|| format!("校验 {} 锁定状态失败", path))?
    {
        bail!("{what} {path} 由整合包管理，拒绝修改");
    }
    Ok(())
}

/// 升级锁校验：旧文件始终必须解锁；新目标只有与旧文件同路径（原地替换）或
/// 已存在时才检查锁定。不同文件名的新目标要求不存在，而 is_locked_path 对
/// 整合包中未记录的路径默认返回锁定，不能用来阻止合法的新文件名升级。
fn ensure_upgrade_unlocked(instance_id: &str, targets: &UpgradeTargets) -> Result<()> {
    ensure_unlocked(instance_id, &targets.old_rel, "旧文件")?;
    if new_target_needs_lock_check(
        &targets.old_rel,
        &targets.new_rel,
        std::fs::symlink_metadata(&targets.new_abs).is_ok(),
    ) {
        ensure_unlocked(instance_id, &targets.new_rel, "目标文件")?;
    }
    Ok(())
}

/// 升级新目标何时需要检查锁定：原地替换（同路径）或目标已存在时。
/// 不同文件名的新目标要求不存在，整合包实例中 is_locked_path 对未记录路径
/// 默认返回 true，不能用它来阻止合法的新文件名升级。
fn new_target_needs_lock_check(old_rel: &str, new_rel: &str, new_exists: bool) -> bool {
    old_rel == new_rel || new_exists
}

/// 一次升级的已验证目标。
struct UpgradeTargets {
    old_rel: String,
    old_abs: PathBuf,
    new_rel: String,
    new_abs: PathBuf,
}

/// 校验升级请求（纯本地检查，不涉及网络）：
/// - 主文件必须与 `upgrade` 指定的版本/文件名一致；
/// - 旧路径必须在对应分类目录内、存在且是普通文件；
/// - 新文件保留旧文件的父目录；新目标若已存在且不是旧文件则拒绝；
/// - 新旧路径与既有文件都不得是符号链接。
fn plan_upgrade(
    game_dir: &Path,
    category: &str,
    upgrade: &ContentUpgrade,
    files: &[InstallFile],
) -> Result<UpgradeTargets> {
    let main = files.first().ok_or_else(|| anyhow!("没有需要安装的文件"))?;
    if main.version_id != upgrade.version_id || main.filename != upgrade.filename {
        bail!("升级主文件与所选版本不一致");
    }
    let filename = sanitize_file_name(&upgrade.filename)?;
    let old_segments = split_safe_rel(&upgrade.path, category)?;
    let old_rel = old_segments.join("/");
    let mut new_segments = old_segments.clone();
    let last = new_segments.len() - 1;
    new_segments[last] = filename;
    let new_rel = new_segments.join("/");
    let old_abs = safe_existing_or_new(game_dir, &old_segments, true)?;
    let new_abs = safe_existing_or_new(game_dir, &new_segments, false)?;
    if new_rel != old_rel && std::fs::symlink_metadata(&new_abs).is_ok() {
        bail!("目标文件已存在，拒绝覆盖: {new_rel}");
    }
    // 依赖会安装在分类根目录；不得与升级的旧文件或新目标重名，避免依赖步骤提前改写旧文件。
    for dependency in &files[1..] {
        let dep_name = sanitize_file_name(&dependency.filename)?;
        let dep_rel = format!("{category}/{dep_name}");
        if dep_rel == old_rel || dep_rel == new_rel {
            bail!("依赖文件 {dep_name} 与升级目标重名，已拒绝升级");
        }
    }
    Ok(UpgradeTargets {
        old_rel,
        old_abs,
        new_rel,
        new_abs,
    })
}

/// 提交前同步校验升级请求（路径、锁定、目标占用与主文件一致性）；不涉及网络。
pub fn validate_upgrade_request(
    instance_id: &str,
    kind: ContentKind,
    upgrade: &ContentUpgrade,
    files: &[InstallFile],
) -> Result<()> {
    let sub_dir = kind
        .install_dir()
        .ok_or_else(|| anyhow!("{} 不支持按文件安装", kind.label()))?;
    let game_dir = instance::game_dir(instance_id)?;
    let targets = plan_upgrade(&game_dir, sub_dir, upgrade, files)?;
    ensure_upgrade_unlocked(instance_id, &targets)?;
    Ok(())
}

fn toast(
    level: &str,
    title: String,
    message: Option<String>,
    version_id: &str,
    install_id: &str,
    content_kind: &str,
) -> ToastPayload {
    ToastPayload {
        level: level.to_string(),
        title,
        message,
        kind: Some("download".into()),
        version_id: Some(version_id.to_string()),
        install_id: Some(install_id.to_string()),
        loader_kind: None,
        with_fabric_api: None,
        content_kind: Some(content_kind.to_string()),
        is_modpack: None,
    }
}

/// 安装一批内容文件到实例目录；返回实际写入/复用的文件数。
pub async fn install_files(
    app: &tauri::AppHandle,
    instance_id: &str,
    kind: ContentKind,
    files: &[InstallFile],
    install_id: &str,
    cancel: Arc<AtomicBool>,
    upgrade: Option<&ContentUpgrade>,
) -> Result<()> {
    if files.is_empty() {
        bail!("没有需要安装的文件");
    }
    let sub_dir = kind
        .install_dir()
        .ok_or_else(|| anyhow!("{} 不支持按文件安装", kind.label()))?;
    let info = instance::get(instance_id)?.ok_or_else(|| anyhow!("实例 {} 不存在", instance_id))?;
    let game_dir = instance::game_dir(instance_id)?;

    // 下载前先校验升级目标（路径、锁定、目标占用），任何失败都不触碰旧文件。
    let targets = match upgrade {
        Some(request) => {
            let targets = plan_upgrade(&game_dir, sub_dir, request, files)?;
            ensure_upgrade_unlocked(instance_id, &targets)?;
            Some(targets)
        }
        None => None,
    };

    let dir = ensure_category_root(&game_dir, sub_dir)?;

    let total_bytes: u64 = files.iter().map(|f| f.size).sum();
    let progress = PhaseProgress::new(
        app.clone(),
        info.version_id.clone(),
        install_id.to_string(),
        DownloadPhase::ContentFiles,
        files.len() as u64,
        total_bytes,
    );

    let concurrency = MainConfig::get().await.download_concurrency.max(1) as usize;
    // 依赖（非主文件）并发安装；依赖不登记为用户主动添加。
    let deps: Vec<InstallFile> = files[1..].to_vec();
    if !deps.is_empty() {
        let mut stream = futures_util::stream::iter(deps)
            .map(|file| {
                let dir = dir.clone();
                let progress = progress.clone();
                let cancel = cancel.clone();
                let instance_id = instance_id.to_string();
                let sub_dir = sub_dir.to_string();
                async move {
                    install_one(&dir, &instance_id, &sub_dir, &file, &progress, &cancel)
                        .await
                        .map(|_| ())
                }
            })
            .buffer_unordered(concurrency);
        while let Some(result) = stream.next().await {
            result?;
        }
    }

    let main = &files[0];
    match &targets {
        None => {
            let outcome =
                install_one(&dir, instance_id, sub_dir, main, &progress, &cancel).await?;
            // 仅明确由用户选择的模组主文件、且确实新写入（非复用）时登记为用户主动安装；
            // 资源包不解锁（由 instance 侧统一忽略），依赖不登记。
            // 被锁定的既有文件要么复用（Reused，不登记）要么在 install_one 内被拒绝，
            // 因此 Written 一定意味着可以安全登记为解锁路径（含整合包实例里新增的模组）。
            if matches!(outcome, InstallOutcome::Written) && kind == ContentKind::Mod {
                let name = sanitize_file_name(&main.filename)?;
                let rel = format!("{sub_dir}/{name}");
                if let Err(error) = instance::record_user_installed_paths(instance_id, &[rel]) {
                    tracing::warn!("记录用户安装路径失败: {error:#}");
                }
            }
        }
        Some(targets) => {
            install_upgrade_main(
                &game_dir,
                instance_id,
                sub_dir,
                main,
                targets,
                &progress,
                &cancel,
            )
            .await?;
        }
    }

    progress.emit(String::new(), 0, 0, 0, true, false);
    tracing::info!(
        instance = instance_id,
        kind = kind.as_str(),
        count = files.len(),
        upgraded = upgrade.is_some(),
        "内容文件安装完成"
    );
    Ok(())
}

/// 升级主文件：先下载到旧文件同目录的私有暂存名，校验通过后备份旧文件再原子替换；
/// 任何一步失败都恢复/保留旧文件并清理暂存文件。
async fn install_upgrade_main(
    game_dir: &Path,
    instance_id: &str,
    sub_dir: &str,
    file: &InstallFile,
    targets: &UpgradeTargets,
    progress: &PhaseProgress,
    cancel: &AtomicBool,
) -> Result<()> {
    let parent = targets
        .old_abs
        .parent()
        .ok_or_else(|| anyhow!("升级目标缺少父目录"))?;
    let stage = parent.join(format!(".tmml-upgrade-{}", uuid::Uuid::new_v4()));
    let result = download_and_commit_upgrade(
        game_dir,
        instance_id,
        sub_dir,
        file,
        targets,
        &stage,
        progress,
        cancel,
    )
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&stage).await;
        let _ = tokio::fs::remove_file(core::part_path(&stage)).await;
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn download_and_commit_upgrade(
    game_dir: &Path,
    instance_id: &str,
    sub_dir: &str,
    file: &InstallFile,
    targets: &UpgradeTargets,
    stage: &Path,
    progress: &PhaseProgress,
    cancel: &AtomicBool,
) -> Result<()> {
    sources::download_to_file(
        &file.url,
        stage,
        file.sha1.as_deref(),
        Some(progress),
        Some(cancel),
    )
    .await
    .with_context(|| format!("下载升级文件 {} 失败", file.filename))?;
    let meta = tokio::fs::metadata(stage)
        .await
        .with_context(|| format!("读取升级暂存文件失败: {}", stage.display()))?;
    if file.size > 0 && meta.len() != file.size {
        bail!(
            "升级文件大小校验失败: 期望 {} 实际 {}",
            file.size,
            meta.len()
        );
    }
    if core::is_cancelled(Some(cancel)) {
        bail!("下载已取消");
    }

    // 替换前再次校验路径、锁定与目标占用，避免下载期间目录被替换。
    let old_segments = split_safe_rel(&targets.old_rel, sub_dir)?;
    let new_segments = split_safe_rel(&targets.new_rel, sub_dir)?;
    let old_abs = safe_existing_or_new(game_dir, &old_segments, true)?;
    let new_abs = safe_existing_or_new(game_dir, &new_segments, false)?;
    if old_abs != targets.old_abs || new_abs != targets.new_abs {
        bail!("升级目标在校验后发生了变化，已保留旧文件");
    }
    ensure_upgrade_unlocked(instance_id, targets)?;
    if targets.new_rel != targets.old_rel && std::fs::symlink_metadata(&new_abs).is_ok() {
        bail!("目标文件已存在，拒绝覆盖: {}", targets.new_rel);
    }
    if core::is_cancelled(Some(cancel)) {
        bail!("下载已取消");
    }

    commit_upgrade_file(&old_abs, &new_abs, stage)
        .await
        .with_context(|| format!("替换升级文件失败，已保留旧文件: {}", targets.old_rel))?;
    if let Err(error) =
        instance::record_user_installed_paths(instance_id, &[targets.new_rel.clone()])
    {
        tracing::warn!("记录升级后的用户路径失败: {error:#}");
    }
    tracing::info!(
        instance = instance_id,
        from = %targets.old_rel,
        to = %targets.new_rel,
        "内容升级已替换旧文件"
    );
    Ok(())
}

/// 原子提交升级文件：先把旧文件改名备份，再把暂存文件改名到新目标；
/// 新目标改名失败时恢复旧文件，成功后删除备份。暂存文件与目标位于同一目录。
async fn commit_upgrade_file(old_abs: &Path, new_abs: &Path, stage: &Path) -> Result<()> {
    let backup_parent = old_abs
        .parent()
        .ok_or_else(|| anyhow!("升级目标缺少父目录"))?;
    let backup = backup_parent.join(format!(".tmml-upgrade-backup-{}", uuid::Uuid::new_v4()));
    tokio::fs::rename(old_abs, &backup)
        .await
        .with_context(|| format!("备份旧文件失败: {}", old_abs.display()))?;
    match tokio::fs::rename(stage, new_abs).await {
        Ok(()) => {
            let _ = tokio::fs::remove_file(&backup).await;
            Ok(())
        }
        Err(error) => {
            let _ = tokio::fs::rename(&backup, old_abs).await;
            Err(anyhow!(error))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstallOutcome {
    Reused,
    Written,
}

/// 安装单个文件：命中复用判定则跳过，否则下载（含 SHA-1 校验与原子改名）。
/// 被整合包锁定的既有文件只能复用，不能被覆盖，也不能因此登记为用户主动安装。
async fn install_one(
    dir: &Path,
    instance_id: &str,
    sub_dir: &str,
    file: &InstallFile,
    progress: &PhaseProgress,
    cancel: &AtomicBool,
) -> Result<InstallOutcome> {
    let name = sanitize_file_name(&file.filename)?;
    let rel = format!("{sub_dir}/{name}");
    let dest = safe_existing_or_new(dir, std::slice::from_ref(&name), false)?;
    let expected_size = if file.size > 0 { Some(file.size) } else { None };
    let locked = instance::is_locked_path(instance_id, &rel)
        .with_context(|| format!("校验 {rel} 锁定状态失败"))?;

    if core::file_matches(&dest, expected_size, file.sha1.as_deref(), false).await {
        let size = tokio::fs::metadata(&dest)
            .await
            .map(|m| m.len())
            .unwrap_or(file.size);
        progress.add_reused(size);
        // 复用不产生字节事件，直接推进一次计数型进度
        progress.emit_throttled(dest.display().to_string(), size, size, 0, false, true);
        return Ok(InstallOutcome::Reused);
    }
    if locked {
        bail!("目标文件 {rel} 由整合包管理，拒绝覆盖");
    }

    sources::download_to_file(
        &file.url,
        &dest,
        file.sha1.as_deref(),
        Some(progress),
        Some(cancel),
    )
    .await
    .with_context(|| format!("下载 {} 失败", file.filename))?;
    Ok(InstallOutcome::Written)
}

/// 附加项安装完整链路：持有已注册任务，发送开始/结束提示并执行落盘。
///
/// `install_id` 由前端生成并作为本次安装的唯一标识，与原版下载共用同一套
/// 进度事件与取消机制（`cancel_minecraft_download`）。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn install_content(
    app: tauri::AppHandle,
    instance_id: String,
    kind: ContentKind,
    files: Vec<InstallFile>,
    install_id: String,
    info: instance::InstanceInfo,
    registration: Registration,
    upgrade: Option<ContentUpgrade>,
) -> Result<()> {
    let cancel = registration.cancel.clone();
    let version_id = info.version_id.clone();
    let count = files.len();
    let action = if upgrade.is_some() { "升级" } else { "安装" };

    let _ = app.emit(
        TOAST_EVENT,
        &toast(
            "info",
            format!(
                "开始{} {} 到实例「{}」（共 {} 个文件）",
                action,
                kind.label(),
                info.name,
                count
            ),
            None,
            &version_id,
            &install_id,
            kind.as_str(),
        ),
    );

    let result = install_files(
        &app,
        &instance_id,
        kind,
        &files,
        &install_id,
        cancel.clone(),
        upgrade.as_ref(),
    )
    .await;
    let cancelled = cancel.load(Ordering::Relaxed);

    let (success, error, payload) = if cancelled {
        (
            false,
            Some("安装已取消".to_string()),
            toast(
                "warning",
                format!("已取消{} {} 到实例「{}」", action, kind.label(), info.name),
                Some("安装已取消".into()),
                &version_id,
                &install_id,
                kind.as_str(),
            ),
        )
    } else {
        match &result {
            Ok(()) => (
                true,
                None,
                toast(
                    "success",
                    format!("{} {} 完成（实例「{}」）", kind.label(), action, info.name),
                    Some(format!("共 {} 个文件已就绪", count)),
                    &version_id,
                    &install_id,
                    kind.as_str(),
                ),
            ),
            Err(e) => {
                // `{:#}` 打印 anyhow 的完整因果链，避免只看到最外层 context
                tracing::error!("安装内容到实例 {} 失败: {:#}", instance_id, e);
                (
                    false,
                    Some(format!("{:#}", e)),
                    toast(
                        "error",
                        format!("{} {} 失败（实例「{}」）", kind.label(), action, info.name),
                        Some(format!("{:#}", e)),
                        &version_id,
                        &install_id,
                        kind.as_str(),
                    ),
                )
            }
        }
    };

    let _ = app.emit(TOAST_EVENT, &payload);
    let _ = app.emit(
        DOWNLOAD_FINISHED_EVENT,
        &DownloadFinished {
            version_id: version_id.clone(),
            install_id: install_id.clone(),
            success,
            error: error.clone(),
        },
    );

    drop(registration);
    match error {
        Some(e) => Err(anyhow!(e)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(filename: &str, version_id: &str) -> InstallFile {
        InstallFile {
            project_id: Some("proj".into()),
            version_id: version_id.into(),
            title: "main".into(),
            filename: filename.into(),
            url: "https://example.invalid/file".into(),
            size: 0,
            sha1: None,
            kind: ContentKind::Mod,
            required: true,
        }
    }

    fn upgrade(path: &str, filename: &str) -> ContentUpgrade {
        ContentUpgrade {
            path: path.into(),
            filename: filename.into(),
            version_id: "v2".into(),
        }
    }

    fn temp_game() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("mods")).unwrap();
        dir
    }

    #[test]
    fn split_safe_rel_rejects_escape_and_wrong_category() {
        assert!(split_safe_rel("mods/a.jar", "mods").is_ok());
        assert!(split_safe_rel("mods/A/a.jar", "mods").is_ok());
        for bad in [
            "",
            "/mods/a.jar",
            "mods/../evil.jar",
            "mods/./a.jar",
            "mods//a.jar",
            "mods\\a.jar",
            "resourcepacks/a.zip",
            "mods",
            "mods/a.jar\0",
            "C:mods/a.jar",
        ] {
            assert!(split_safe_rel(bad, "mods").is_err(), "应拒绝: {bad}");
        }
    }

    #[test]
    fn plan_upgrade_keeps_parent_and_rejects_existing_new_target() {
        let game = temp_game();
        std::fs::create_dir_all(game.path().join("mods/A")).unwrap();
        std::fs::write(game.path().join("mods/A/old.jar"), b"old").unwrap();
        let files = vec![file("new.jar", "v2")];
        let targets = plan_upgrade(game.path(), "mods", &upgrade("mods/A/old.jar", "new.jar"), &files)
            .unwrap();
        assert_eq!(targets.old_rel, "mods/A/old.jar");
        assert_eq!(targets.new_rel, "mods/A/new.jar");
        assert_eq!(targets.new_abs, game.path().join("mods/A/new.jar"));

        // 新目标同名已存在且不是旧文件：拒绝覆盖
        std::fs::write(game.path().join("mods/A/new.jar"), b"other").unwrap();
        assert!(plan_upgrade(game.path(), "mods", &upgrade("mods/A/old.jar", "new.jar"), &files).is_err());
    }

    #[test]
    fn plan_upgrade_requires_old_file_and_matching_main() {
        let game = temp_game();
        let files = vec![file("new.jar", "v2")];
        assert!(plan_upgrade(game.path(), "mods", &upgrade("mods/missing.jar", "new.jar"), &files).is_err());
        std::fs::write(game.path().join("mods/old.jar"), b"old").unwrap();
        let wrong = vec![file("other.jar", "v2")];
        assert!(plan_upgrade(game.path(), "mods", &upgrade("mods/old.jar", "new.jar"), &wrong).is_err());
        let wrong_version = vec![file("new.jar", "v1")];
        assert!(plan_upgrade(game.path(), "mods", &upgrade("mods/old.jar", "new.jar"), &wrong_version).is_err());
    }

    #[test]
    fn rejects_symlink_targets_and_parents() {
        use std::os::unix::fs::symlink;
        let game = temp_game();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("old.jar"), b"old").unwrap();
        symlink(outside.path().join("old.jar"), game.path().join("mods/link.jar")).unwrap();
        let files = vec![file("new.jar", "v2")];
        assert!(plan_upgrade(game.path(), "mods", &upgrade("mods/link.jar", "new.jar"), &files).is_err());

        symlink(outside.path(), game.path().join("mods/linked")).unwrap();
        std::fs::write(outside.path().join("old2.jar"), b"old").unwrap();
        assert!(plan_upgrade(game.path(), "mods", &upgrade("mods/linked/old2.jar", "new.jar"), &files).is_err());
    }

    #[tokio::test]
    async fn commit_upgrade_replaces_old_file_and_cleans_backup() {
        let game = temp_game();
        let old = game.path().join("mods/old.jar");
        std::fs::write(&old, b"old").unwrap();
        let stage = game.path().join("mods/.tmml-upgrade-stage");
        std::fs::write(&stage, b"new").unwrap();
        let new_abs = game.path().join("mods/new.jar");
        commit_upgrade_file(&old, &new_abs, &stage).await.unwrap();
        assert!(!old.exists(), "旧文件应被移除");
        assert_eq!(std::fs::read(&new_abs).unwrap(), b"new");
        assert!(!stage.exists(), "暂存文件应已改名");
        let leftovers: Vec<_> = std::fs::read_dir(game.path().join("mods"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".tmml-upgrade"))
            .collect();
        assert!(leftovers.is_empty(), "不应残留暂存或备份文件: {leftovers:?}");
    }

    #[tokio::test]
    async fn commit_upgrade_failure_restores_old_file() {
        let game = temp_game();
        let old = game.path().join("mods/old.jar");
        std::fs::write(&old, b"old").unwrap();
        // 暂存文件不存在 → 改名失败，旧文件必须恢复
        let stage = game.path().join("mods/.tmml-upgrade-missing");
        let new_abs = game.path().join("mods/new.jar");
        assert!(commit_upgrade_file(&old, &new_abs, &stage).await.is_err());
        assert_eq!(std::fs::read(&old).unwrap(), b"old", "失败时必须保留旧文件");
        assert!(!new_abs.exists());
        let leftovers: Vec<_> = std::fs::read_dir(game.path().join("mods"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".tmml-upgrade"))
            .collect();
        assert!(leftovers.is_empty(), "恢复后不应残留备份: {leftovers:?}");
    }

    #[tokio::test]
    async fn commit_upgrade_same_name_replaces_in_place() {
        let game = temp_game();
        let old = game.path().join("mods/old.jar");
        std::fs::write(&old, b"old").unwrap();
        let stage = game.path().join("mods/.tmml-upgrade-stage");
        std::fs::write(&stage, b"new").unwrap();
        // 新旧文件名相同：仍经由备份完成替换
        commit_upgrade_file(&old, &old, &stage).await.unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"new");
    }

    #[test]
    fn upgrade_plan_rejects_dependency_name_collision() {
        let game = temp_game();
        std::fs::write(game.path().join("mods/old.jar"), b"old").unwrap();
        let main = file("new.jar", "v2");
        let mut dep = file("old.jar", "dep");
        dep.required = true;
        let files = vec![main, dep];
        assert!(plan_upgrade(game.path(), "mods", &upgrade("mods/old.jar", "new.jar"), &files).is_err());
    }

    #[test]
    fn new_target_lock_only_checked_in_place_or_when_present() {
        // 改名升级（新文件不存在）：不检查新目标锁，避免整合包默认锁定误伤
        assert!(!new_target_needs_lock_check("mods/old.jar", "mods/new.jar", false));
        // 原地替换：必须检查（旧文件已验锁）
        assert!(new_target_needs_lock_check("mods/old.jar", "mods/old.jar", true));
        // 新目标已存在：必须检查
        assert!(new_target_needs_lock_check("mods/old.jar", "mods/new.jar", true));
    }

    #[test]
    fn safe_existing_or_new_rejects_symlinked_root() {
        use std::os::unix::fs::symlink;
        let game = temp_game();
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), game.path().join("resourcepacks")).unwrap();
        assert!(safe_existing_or_new(&game.path().join("resourcepacks"), &["a.zip".into()], false).is_err());
        assert!(ensure_category_root(game.path(), "resourcepacks").is_err());
    }
}
