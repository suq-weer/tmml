//! 应用缓存占用统计与安全清理。
//!
//! 范围（只包含“删掉后联网即可重新生成”的应用级缓存，绝不触碰实例、存档、
//! 账号/档案、JDK、日志、配置，以及已安装实例运行所需的 `.minecraft/assets`
//! 与 `.minecraft/libraries`）：
//!
//! - `skins`：`<config>/.cache/skins/*.png`（Mojang 皮肤缓存）
//! - `yggdrasil_icons`：`<config>/yggdrasil_icons/*.json`（皮肤站图标缓存）
//!
//! 这两个缓存均由写入方使用“根目录下的一级平铺文件名”保存（皮肤为
//! `<uuid>.png`，图标为 `<provider-id>.json`），因此这里只遍历根目录的直接子项，
//! 不进入任何子目录（任何子目录都视为非白名单目录，完全不碰）。
//!
//! 安全边界：
//! - 只删除白名单扩展名的普通文件，不递归、不删除目录、不删除类别根目录；
//! - 不跟随任何符号链接 / Windows 重解析点（根目录、上级目录或子项），遇到只跳过并计数；
//! - 不删除硬链接文件（链接数不为 1 的文件只忽略，不统计也不清理）；
//! - 临时文件（`.tmp`、`.tmml-part`、`.tmml-pack-*` 及隐藏文件）绝不会被统计或删除；
//! - 若目录内存在最近仍在写入的临时文件/缓存文件，该类别标记为 `busy`，清理时整类跳过
//!   并返回可重试的失败项，避免与正在进行的写入竞争；
//! - 删除前复核从应用配置目录到缓存根目录的整条祖先链；Unix 上还会把根目录 pin 成
//!   目录句柄并用 `unlinkat` 删除，即使根/祖先目录在扫描后被替换也不会越界删除；
//! - 返回给前端的错误信息不包含绝对路径。
//!
//! 前端契约（camelCase）：
//! - `get_cache_usage() -> CacheUsage`
//! - `clear_cache(categories?: string[]) -> CacheClearResult`
//!   `None`（不传）表示清理全部类别；`Some([])` 为空操作；未知类别返回中文错误。

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;

use crate::appfile::dirs;

/// 目录内出现最近仍在写入的临时文件后，在该窗口内认为缓存“忙碌”。
const ACTIVE_MARKER_WINDOW: Duration = Duration::from_secs(15 * 60);
/// 可清理文件在写入后的极短保护窗口（皮肤缓存直接 `fs::write`，没有临时文件）。
const JUST_WRITTEN_WINDOW: Duration = Duration::from_secs(5);

/// 缓存类别标识，序列化为 snake_case 字符串。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheCategoryId {
    Skins,
    YggdrasilIcons,
}

impl CacheCategoryId {
    const ALL: [Self; 2] = [Self::Skins, Self::YggdrasilIcons];

    fn as_str(self) -> &'static str {
        match self {
            Self::Skins => "skins",
            Self::YggdrasilIcons => "yggdrasil_icons",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "skins" => Some(Self::Skins),
            "yggdrasil_icons" => Some(Self::YggdrasilIcons),
            _ => None,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Skins => 0,
            Self::YggdrasilIcons => 1,
        }
    }
}

/// 单个缓存类别的占用情况（camelCase 返回给前端）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheCategoryUsage {
    pub id: CacheCategoryId,
    pub label: String,
    pub description: String,
    /// 可清理普通文件的字节数。
    pub bytes: u64,
    /// 可清理普通文件数量。
    pub files: u64,
    /// 是否所有实例共享、清理后影响现有实例；当前两类均为 `false`。
    pub shared: bool,
    /// 目录内检测到最近仍在写入的缓存/临时文件，或目录不可读；此时清理会整类跳过。
    pub busy: bool,
    /// 扫描时跳过（不跟随）的符号链接数量。
    pub skipped_symlinks: u64,
}

/// `get_cache_usage` 的返回值。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheUsage {
    pub total_bytes: u64,
    pub total_files: u64,
    pub categories: Vec<CacheCategoryUsage>,
    pub skipped_symlinks: u64,
    /// 扫描完成时的 Unix 毫秒时间戳。
    pub scanned_at_ms: u64,
}

/// 单个类别清理失败/被安全策略跳过的信息。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheClearFailure {
    pub id: CacheCategoryId,
    pub label: String,
    pub message: String,
    /// `true` 表示稍后重试即可（忙碌/被占用/部分 IO 失败）；`false` 表示不应重试（根目录是符号链接）。
    pub retryable: bool,
}

/// `clear_cache` 的返回值。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheClearResult {
    pub freed_bytes: u64,
    pub removed_files: u64,
    pub failures: Vec<CacheClearFailure>,
    /// 清理后重新扫描得到的结果，前端可直接用它刷新面板。
    pub usage: CacheUsage,
}

/// 获取缓存占用（Tauri 异步命令）。
#[tauri::command]
pub async fn get_cache_usage() -> Result<CacheUsage, String> {
    tauri::async_runtime::spawn_blocking(get_cache_usage_blocking)
        .await
        .map_err(|_| "扫描缓存占用任务失败，请稍后重试".to_string())?
}

/// 清理指定缓存类别（Tauri 异步命令）。
///
/// - `categories` 省略（`None`）表示清理全部类别；
/// - `Some([])` 为空操作，只返回当前占用；
/// - 传未知类别会返回中文错误，不会执行任何删除。
#[tauri::command]
pub async fn clear_cache(categories: Option<Vec<String>>) -> Result<CacheClearResult, String> {
    let selected = resolve_selection(categories)?;
    tauri::async_runtime::spawn_blocking(move || clear_cache_blocking(&selected))
        .await
        .map_err(|_| "清理缓存任务失败，请稍后重试".to_string())?
}

fn get_cache_usage_blocking() -> Result<CacheUsage, String> {
    let roots = Roots::app().map_err(|_| "无法定位应用缓存目录，请检查系统目录设置".to_string())?;
    Ok(scan_categories(&roots, SystemTime::now()))
}

fn clear_cache_blocking(selected: &[CacheCategoryId]) -> Result<CacheClearResult, String> {
    let roots = Roots::app().map_err(|_| "无法定位应用缓存目录，请检查系统目录设置".to_string())?;
    Ok(clear_categories(&roots, selected, SystemTime::now()))
}

/// 把前端传入的类别字符串解析、去重并按固定顺序排列。
fn resolve_selection(categories: Option<Vec<String>>) -> Result<Vec<CacheCategoryId>, String> {
    let Some(raw) = categories else {
        return Ok(CacheCategoryId::ALL.to_vec());
    };
    let mut selected = Vec::new();
    for item in raw {
        // 不回显前端传入的原始字符串，避免把任意输入（可能含本机路径）回传给界面。
        let id = CacheCategoryId::parse(item.trim())
            .ok_or_else(|| "存在未知缓存类别，未执行任何清理".to_string())?;
        if !selected.contains(&id) {
            selected.push(id);
        }
    }
    selected.sort_by_key(|id| id.index());
    Ok(selected)
}

// | 类别定义与路径 |

struct CategorySpec {
    label: &'static str,
    description: &'static str,
}

fn spec(id: CacheCategoryId) -> CategorySpec {
    match id {
        CacheCategoryId::Skins => CategorySpec {
            label: "皮肤缓存",
            description: "已缓存的玩家皮肤图片；清理后再次预览或获取头像时会重新从 Mojang 下载，不影响游戏档案与存档。",
        },
        CacheCategoryId::YggdrasilIcons => CategorySpec {
            label: "皮肤站图标缓存",
            description: "第三方皮肤站的图标缓存；清理后刷新时会重新获取，不影响账号、皮肤站配置与游戏启动。",
        },
    }
}

/// 两个缓存类别的根目录（由运行环境解析；测试中直接构造临时目录）。
struct Roots {
    config: PathBuf,
    skins: PathBuf,
    yggdrasil_icons: PathBuf,
}

impl Roots {
    fn app() -> anyhow::Result<Self> {
        let config = dirs::config()?;
        let skins = config.join(".cache").join("skins");
        let yggdrasil_icons = config.join("yggdrasil_icons");
        Ok(Self {
            config,
            skins,
            yggdrasil_icons,
        })
    }

    fn root(&self, id: CacheCategoryId) -> &Path {
        match id {
            CacheCategoryId::Skins => &self.skins,
            CacheCategoryId::YggdrasilIcons => &self.yggdrasil_icons,
        }
    }

    /// 从应用配置目录到缓存根目录的祖先链（含根目录）。
    ///
    /// 皮肤目录为 `<config>/.cache/skins`，图标目录为 `<config>/yggdrasil_icons`。
    fn ancestors(&self, id: CacheCategoryId) -> Vec<PathBuf> {
        match id {
            CacheCategoryId::Skins => vec![
                self.config.clone(),
                self.config.join(".cache"),
                self.skins.clone(),
            ],
            CacheCategoryId::YggdrasilIcons => {
                vec![self.config.clone(), self.yggdrasil_icons.clone()]
            }
        }
    }
}

// | 文件名安全规则 |

/// 明确属于写入过程中的临时/分片文件（用于判断缓存是否忙碌）。
fn is_temp_marker(name: &str) -> bool {
    name.starts_with(".tmp")
        || name.ends_with(".tmp")
        || name.ends_with(".tmml-part")
        || name.starts_with(".tmml-pack-")
}

/// 是否为临时/分片/隐藏文件。此类文件绝不统计、绝不删除。
fn is_temp_name(name: &str) -> bool {
    name.starts_with('.') || is_temp_marker(name)
}

/// 白名单：只有这些普通文件会被统计和清理。
fn is_cleanable(id: CacheCategoryId, name: &str) -> bool {
    if is_temp_name(name) {
        return false;
    }
    match id {
        // 皮肤缓存为 `<uuid>.png`
        CacheCategoryId::Skins => name.len() > 4 && name.to_ascii_lowercase().ends_with(".png"),
        // 皮肤站图标缓存为 `<provider-id>.json`
        CacheCategoryId::YggdrasilIcons => {
            name.len() > 5 && name.to_ascii_lowercase().ends_with(".json")
        }
    }
}

#[cfg(windows)]
fn is_link_meta(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_REPARSE_POINT：符号链接、目录联接、挂载点等一律视为“不跟随”的链接。
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
fn is_link_meta(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// 文件修改时间是否落在 `window` 内（未来时间戳视为刚写入，偏安全）。
fn modified_within(meta: &fs::Metadata, now: SystemTime, window: Duration) -> bool {
    match meta.modified() {
        Ok(time) => match now.duration_since(time) {
            Ok(age) => age <= window,
            Err(_) => true,
        },
        Err(_) => false,
    }
}

fn epoch_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// | 扫描 |

/// 祖先链复核结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AncestorCheck {
    /// 每一级都是真实目录（不是符号链接/重解析点）。
    Ok,
    /// 某一级是符号链接/重解析点；不应重试，需用户检查目录。
    Link,
    /// 某一级尚不存在（缓存从未生成）。
    Missing,
    /// 某一级存在但不可用/不是目录/无法读取。
    Unusable,
}

/// 复核从应用配置目录到缓存根目录的整条祖先链。
///
/// 用 `symlink_metadata`（不跟随链接）逐级检查：只有每一级都是真实目录才允许继续。
fn check_ancestors(ancestors: &[PathBuf]) -> AncestorCheck {
    if ancestors.is_empty() {
        return AncestorCheck::Unusable;
    }
    for path in ancestors {
        match fs::symlink_metadata(path) {
            Ok(meta) => {
                if is_link_meta(&meta) {
                    return AncestorCheck::Link;
                }
                if !meta.is_dir() {
                    return AncestorCheck::Unusable;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return AncestorCheck::Missing,
            Err(_) => return AncestorCheck::Unusable,
        }
    }
    AncestorCheck::Ok
}

#[derive(Debug, Default)]
struct Tally {
    bytes: u64,
    files: u64,
    skipped_symlinks: u64,
    busy: bool,
}

/// 缓存根目录状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RootState {
    /// 根目录（或其上级）尚不存在，视为空缓存。
    Missing,
    /// 根目录或其上级是符号链接/重解析点：不跟随、不清理。
    Link,
    /// 根目录或其上级不可读/不是目录：不能安全清理。
    Unusable,
    /// 根目录已通过祖先链复核，完成了平铺扫描。
    Scanned,
}

#[derive(Debug)]
struct ScanOutcome {
    state: RootState,
    tally: Tally,
    /// 白名单内可清理的直接子项文件名（不含路径；删除时逐个重新校验）。
    files: Vec<String>,
}

/// 文件是否带多个硬链接（或无法确认链接数为 1）。此类文件绝不统计、绝不删除。
#[cfg(unix)]
fn has_multiple_links(meta: &fs::Metadata, _path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() > 1
}

#[cfg(windows)]
#[repr(C)]
struct WindowsFileTime {
    low_date_time: u32,
    high_date_time: u32,
}

#[cfg(windows)]
#[repr(C)]
#[allow(dead_code)]
struct WindowsByHandleFileInformation {
    file_attributes: u32,
    creation_time: WindowsFileTime,
    last_access_time: WindowsFileTime,
    last_write_time: WindowsFileTime,
    volume_serial_number: u32,
    file_size_high: u32,
    file_size_low: u32,
    number_of_links: u32,
    file_index_high: u32,
    file_index_low: u32,
}

// 与 Win32 `BY_HANDLE_FILE_INFORMATION` 的 C 布局一致（4 + 3×8 + 6×4 = 52 字节）；
// 若布局意外变化，在 Windows 上直接编译失败，而不是运行时读错字段。
#[cfg(windows)]
const _: () = assert!(std::mem::size_of::<WindowsByHandleFileInformation>() == 52);
#[cfg(windows)]
const _: () = assert!(std::mem::size_of::<WindowsFileTime>() == 8);

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetFileInformationByHandle(
        file: *mut std::ffi::c_void,
        info: *mut WindowsByHandleFileInformation,
    ) -> i32;
}

/// Windows 上用稳定的 Win32 FFI 读取链接数。
///
/// 不使用 `MetadataExt::number_of_links`（`windows_by_handle` 仍属不稳定特性）。
/// 任何打开/查询失败都按“可能有多链接”保守处理：不统计、不删除。
#[cfg(windows)]
fn has_multiple_links(_meta: &fs::Metadata, path: &Path) -> bool {
    use std::os::windows::io::AsRawHandle;

    let Ok(file) = fs::File::open(path) else {
        return true;
    };
    let mut info = std::mem::MaybeUninit::<WindowsByHandleFileInformation>::zeroed();
    // SAFETY: `file` 在调用期间存活；`info` 是足够大小且按 C ABI 布局的缓冲区。
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) };
    if ok == 0 {
        return true;
    }
    // SAFETY: 调用成功表示 Win32 已完整写入该结构。
    let info = unsafe { info.assume_init() };
    info.number_of_links != 1
}

#[cfg(not(any(unix, windows)))]
fn has_multiple_links(_meta: &fs::Metadata, _path: &Path) -> bool {
    true
}

/// 扫描一个缓存根目录的**直接子项**（两类缓存均由写入方保持一级平铺）。
///
/// 不进入任何子目录；不跟随符号链接；跳过硬链接与非白名单文件名。
fn scan_flat(
    root: &Path,
    ancestors: &[PathBuf],
    id: CacheCategoryId,
    now: SystemTime,
) -> ScanOutcome {
    let mut outcome = ScanOutcome {
        state: RootState::Missing,
        tally: Tally::default(),
        files: Vec::new(),
    };

    match check_ancestors(ancestors) {
        AncestorCheck::Ok => {}
        AncestorCheck::Link => {
            outcome.state = RootState::Link;
            outcome.tally.skipped_symlinks = 1;
            return outcome;
        }
        AncestorCheck::Missing => return outcome,
        AncestorCheck::Unusable => {
            outcome.state = RootState::Unusable;
            return outcome;
        }
    }

    // 祖先链已保证根目录是真实目录；仍用 read_dir 的错误来识别不可读目录。
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(_) => {
            outcome.state = RootState::Unusable;
            return outcome;
        }
    };
    outcome.state = RootState::Scanned;

    for entry in entries.flatten() {
        // 只接受合法 UTF-8 文件名（缓存写入方生成的标识均为 ASCII）。
        // 非 UTF-8 名称直接忽略，不统计也不删除。
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let path = root.join(&name);
        // symlink_metadata 不跟随链接，避免通过链接逃逸到缓存目录之外。
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };

        if is_link_meta(&meta) {
            outcome.tally.skipped_symlinks += 1;
            continue;
        }

        if meta.is_dir() {
            // 写入方不会在缓存根目录下创建子目录：任何子目录（无论名字是否在白名单）
            // 都属于非白名单目录，不进入、不统计、不删除。
            continue;
        }

        if !meta.is_file() {
            continue;
        }

        if is_temp_name(&name) {
            // 活跃临时文件：不统计、不删除，只用于标记类别忙碌。
            if is_temp_marker(&name) && modified_within(&meta, now, ACTIVE_MARKER_WINDOW) {
                outcome.tally.busy = true;
            }
            continue;
        }

        if !is_cleanable(id, &name) {
            continue;
        }

        // 硬链接：可能指向缓存目录之外的同 inode 文件，拒绝统计与删除。
        if has_multiple_links(&meta, &path) {
            continue;
        }

        // 刚写入的缓存文件也视为活跃，避免清理与写入竞争。
        if modified_within(&meta, now, JUST_WRITTEN_WINDOW) {
            outcome.tally.busy = true;
        }

        outcome.tally.bytes = outcome.tally.bytes.saturating_add(meta.len());
        outcome.tally.files += 1;
        outcome.files.push(name);
    }

    outcome
}

fn scan_categories(roots: &Roots, now: SystemTime) -> CacheUsage {
    let mut categories = Vec::with_capacity(CacheCategoryId::ALL.len());
    let mut total_bytes = 0u64;
    let mut total_files = 0u64;
    let mut skipped_symlinks = 0u64;

    for id in CacheCategoryId::ALL {
        let spec = spec(id);
        let ancestors = roots.ancestors(id);
        let outcome = scan_flat(roots.root(id), &ancestors, id, now);
        let busy = outcome.tally.busy || outcome.state == RootState::Unusable;
        total_bytes = total_bytes.saturating_add(outcome.tally.bytes);
        total_files = total_files.saturating_add(outcome.tally.files);
        skipped_symlinks = skipped_symlinks.saturating_add(outcome.tally.skipped_symlinks);
        categories.push(CacheCategoryUsage {
            id,
            label: spec.label.to_string(),
            description: spec.description.to_string(),
            bytes: outcome.tally.bytes,
            files: outcome.tally.files,
            shared: false,
            busy,
            skipped_symlinks: outcome.tally.skipped_symlinks,
        });
    }

    CacheUsage {
        total_bytes,
        total_files,
        categories,
        skipped_symlinks,
        scanned_at_ms: epoch_ms(now),
    }
}

// | 清理 |

fn failure(id: CacheCategoryId, message: impl Into<String>, retryable: bool) -> CacheClearFailure {
    CacheClearFailure {
        id,
        label: spec(id).label.to_string(),
        message: message.into(),
        retryable,
    }
}

/// 清理选定类别，并返回清理后的占用快照。
fn clear_categories(
    roots: &Roots,
    selected: &[CacheCategoryId],
    now: SystemTime,
) -> CacheClearResult {
    let mut freed_bytes = 0u64;
    let mut removed_files = 0u64;
    let mut failures = Vec::new();

    for &id in selected {
        let root = roots.root(id);
        let ancestors = roots.ancestors(id);
        let outcome = scan_flat(root, &ancestors, id, now);

        match outcome.state {
            RootState::Link => {
                // 根目录或上级目录是链接：完全不动，且重试也不会变化。
                failures.push(failure(
                    id,
                    "缓存目录或其上级目录是符号链接，为防止误删已跳过；请检查该目录设置",
                    false,
                ));
                continue;
            }
            RootState::Unusable => {
                failures.push(failure(id, "无法读取缓存目录，请检查权限后重试", true));
                continue;
            }
            RootState::Missing => continue,
            RootState::Scanned => {}
        }

        if outcome.tally.busy {
            // 整个类别不删任何文件，避免与正在进行的写入竞争。
            failures.push(failure(
                id,
                "检测到最近仍在写入的缓存文件，请稍后重试",
                true,
            ));
            continue;
        }

        let deleted = delete_anchored(root, id, &ancestors, &outcome.files);
        freed_bytes = freed_bytes.saturating_add(deleted.freed_bytes);
        removed_files += deleted.removed_files;
        if let Some(issue) = deleted.issue {
            failures.push(failure(id, issue.message(), issue.retryable()));
        }
    }

    let usage = scan_categories(roots, now);
    CacheClearResult {
        freed_bytes,
        removed_files,
        failures,
        usage,
    }
}

/// 删除阶段遇到的安全/IO 问题。消息均为静态中文文案，不含任何绝对路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeleteIssue {
    AncestorLink,
    AncestorUnusable,
    DirChanged,
    Io,
}

impl DeleteIssue {
    fn message(self) -> &'static str {
        match self {
            Self::AncestorLink => "缓存目录或其上级目录是符号链接，为防止误删已跳过清理",
            Self::AncestorUnusable => "缓存目录或其上级目录不可用，请稍后重试",
            Self::DirChanged => "缓存目录在清理过程中发生变化，请稍后重试",
            Self::Io => "部分缓存文件删除失败，请稍后重试",
        }
    }

    fn retryable(self) -> bool {
        !matches!(self, Self::AncestorLink)
    }

    fn from_ancestor_check(check: AncestorCheck) -> Option<Self> {
        match check {
            AncestorCheck::Ok => None,
            AncestorCheck::Link => Some(Self::AncestorLink),
            AncestorCheck::Missing | AncestorCheck::Unusable => Some(Self::AncestorUnusable),
        }
    }
}

#[derive(Debug, Default)]
struct DeleteOutcome {
    freed_bytes: u64,
    removed_files: u64,
    issue: Option<DeleteIssue>,
}

impl DeleteOutcome {
    fn note_issue(&mut self, issue: DeleteIssue) {
        if self.issue.is_none() {
            self.issue = Some(issue);
        }
    }
}

/// 删除前对单个直接子项做最终校验。
enum LeafCheck {
    /// 文件已不存在（可能被并发清理）。
    Gone,
    /// 已不是可安全删除的白名单普通文件（链接/目录/硬链接/改名等），跳过。
    Skip,
    /// 可以删除，值为文件字节数。
    Remove(u64),
    /// 读取元数据时出现 IO 错误。
    Io,
}

fn inspect_leaf(root: &Path, id: CacheCategoryId, name: &str) -> LeafCheck {
    let path = root.join(name);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return LeafCheck::Gone,
        Err(_) => return LeafCheck::Io,
    };
    if is_link_meta(&meta)
        || !meta.is_file()
        || !is_cleanable(id, name)
        || has_multiple_links(&meta, &path)
    {
        return LeafCheck::Skip;
    }
    LeafCheck::Remove(meta.len())
}

// Unix 的 `unlinkat`：相对于已 pin 的目录句柄删除单个文件名，永不解析路径中的根/祖先目录。
#[cfg(unix)]
extern "C" {
    fn unlinkat(
        dirfd: std::os::fd::RawFd,
        pathname: *const std::os::raw::c_char,
        flags: std::os::raw::c_int,
    ) -> std::os::raw::c_int;
}

/// 删除缓存根目录下的白名单直接子项。
///
/// - 先复核从应用配置目录到根目录的整条祖先链；
/// - Unix：打开根目录得到目录句柄，校验 `(dev, ino)` 与扫描时一致后，用
///   `unlinkat(dirfd, name, 0)` 删除；即使根目录或祖先在扫描后被替换成符号链接/其它目录，
///   删除也只作用于已打开的那个真实缓存目录内部，不会越界；
/// - 非 Unix（Windows）：每个文件删除前重新复核整条祖先链，并且只按白名单普通文件、
///   单硬链接、非重解析点校验后调用 `remove_file`。
fn delete_anchored(
    root: &Path,
    id: CacheCategoryId,
    ancestors: &[PathBuf],
    names: &[String],
) -> DeleteOutcome {
    let mut outcome = DeleteOutcome::default();
    if let Some(issue) = DeleteIssue::from_ancestor_check(check_ancestors(ancestors)) {
        outcome.note_issue(issue);
        return outcome;
    }

    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::MetadataExt;

        // 先对根目录做一次不跟随链接的 lstat，并记录其身份。
        let expected = match fs::symlink_metadata(root) {
            Ok(meta) if meta.is_dir() && !is_link_meta(&meta) => (meta.dev(), meta.ino()),
            Ok(_) => {
                outcome.note_issue(DeleteIssue::AncestorLink);
                return outcome;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                outcome.note_issue(DeleteIssue::DirChanged);
                return outcome;
            }
            Err(_) => {
                outcome.note_issue(DeleteIssue::AncestorUnusable);
                return outcome;
            }
        };

        // 打开目录句柄并校验身份：路径若在 lstat 之后被替换（包括换成符号链接/
        // 指向其它目录的链接），fstat 得到的 (dev, ino) 会与预期不一致，直接中止。
        let dir = match fs::File::open(root) {
            Ok(dir) => dir,
            Err(_) => {
                outcome.note_issue(DeleteIssue::DirChanged);
                return outcome;
            }
        };
        match dir.metadata() {
            Ok(meta) if meta.is_dir() && (meta.dev(), meta.ino()) == expected => {}
            Ok(_) => {
                outcome.note_issue(DeleteIssue::DirChanged);
                return outcome;
            }
            Err(_) => {
                outcome.note_issue(DeleteIssue::DirChanged);
                return outcome;
            }
        }

        for name in names {
            // 每次删除前都复核祖先链；一旦目录结构被替换就停止，不再继续删除。
            if let Some(issue) = DeleteIssue::from_ancestor_check(check_ancestors(ancestors)) {
                outcome.note_issue(issue);
                break;
            }
            let size = match inspect_leaf(root, id, name) {
                LeafCheck::Gone | LeafCheck::Skip => continue,
                LeafCheck::Io => {
                    outcome.note_issue(DeleteIssue::Io);
                    continue;
                }
                LeafCheck::Remove(size) => size,
            };
            let Ok(c_name) = CString::new(name.as_str()) else {
                continue;
            };
            // SAFETY: `c_name` 是以 NUL 结尾的有效字符串，`dir` 在本次调用期间存活。
            let rc = unsafe { unlinkat(dir.as_raw_fd(), c_name.as_ptr(), 0) };
            if rc == 0 {
                outcome.freed_bytes = outcome.freed_bytes.saturating_add(size);
                outcome.removed_files += 1;
            } else {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::NotFound {
                    outcome.note_issue(DeleteIssue::Io);
                }
            }
        }
    }

    #[cfg(not(unix))]
    {
        for name in names {
            if let Some(issue) = DeleteIssue::from_ancestor_check(check_ancestors(ancestors)) {
                outcome.note_issue(issue);
                break;
            }
            let size = match inspect_leaf(root, id, name) {
                LeafCheck::Gone | LeafCheck::Skip => continue,
                LeafCheck::Io => {
                    outcome.note_issue(DeleteIssue::Io);
                    continue;
                }
                LeafCheck::Remove(size) => size,
            };
            match fs::remove_file(root.join(name)) {
                Ok(()) => {
                    outcome.freed_bytes = outcome.freed_bytes.saturating_add(size);
                    outcome.removed_files += 1;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(_) => outcome.note_issue(DeleteIssue::Io),
            }
        }
    }

    outcome
}

// | 测试 |

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "tmml-maintenance-cache-{tag}-{}-{}",
                std::process::id(),
                uuid::Uuid::new_v4()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn roots_in(base: &Path) -> Roots {
        let config = base.to_path_buf();
        Roots {
            skins: config.join(".cache").join("skins"),
            yggdrasil_icons: config.join("yggdrasil_icons"),
            config,
        }
    }

    fn write(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    /// 一个远未来的“当前时间”，让所有刚写入的测试文件都超过活跃窗口。
    fn later() -> SystemTime {
        SystemTime::now() + Duration::from_secs(3600)
    }

    fn usage_for(usage: &CacheUsage, id: CacheCategoryId) -> &CacheCategoryUsage {
        usage.categories.iter().find(|c| c.id == id).unwrap()
    }

    #[test]
    fn scan_counts_only_whitelisted_cleanable_files() {
        let temp = TempDir::new("scan");
        let roots = roots_in(temp.path());

        write(&roots.skins.join("alice.png"), b"0123456789");
        write(&roots.skins.join("notes.txt"), b"not a cache file");
        write(&roots.skins.join(".hidden.png"), b"hidden cache file");
        write(&roots.skins.join("half.png.tmml-part"), b"partial download");
        write(&roots.yggdrasil_icons.join("littleskin.json"), b"icon-json");
        write(&roots.yggdrasil_icons.join("other.png"), b"not an icon");
        write(&roots.yggdrasil_icons.join(".tmp-write"), b"tmp");

        let usage = scan_categories(&roots, later());

        assert_eq!(CacheCategoryId::ALL.len(), usage.categories.len());
        let skins = usage_for(&usage, CacheCategoryId::Skins);
        assert_eq!(skins.id.as_str(), "skins");
        assert_eq!(skins.bytes, 10);
        assert_eq!(skins.files, 1);
        assert!(!skins.shared);
        assert!(!skins.busy);
        assert!(!skins.label.is_empty());
        assert!(!skins.description.is_empty());

        let icons = usage_for(&usage, CacheCategoryId::YggdrasilIcons);
        assert_eq!(icons.id.as_str(), "yggdrasil_icons");
        assert_eq!(icons.bytes, 9);
        assert_eq!(icons.files, 1);
        assert!(!icons.busy);

        assert_eq!(usage.total_bytes, 19);
        assert_eq!(usage.total_files, 2);
        assert_eq!(usage.skipped_symlinks, 0);
    }

    #[test]
    fn clear_removes_only_flat_whitelisted_files_and_keeps_temp_and_subdirs() {
        let temp = TempDir::new("clear");
        let roots = roots_in(temp.path());

        write(&roots.skins.join("alice.png"), &[1u8; 10]);
        write(&roots.skins.join("keep.txt"), b"keep me");
        write(&roots.skins.join("half.png.tmml-part"), b"partial");
        // 写入方不会生成子目录；即使子目录里放着白名单扩展名的文件，
        // 也属于非白名单目录，绝不能进入或删除。
        write(&roots.skins.join("nested").join("bob.png"), &[2u8; 5]);
        write(&roots.yggdrasil_icons.join("littleskin.json"), &[3u8; 7]);
        write(&roots.yggdrasil_icons.join("nested").join("x.json"), b"{}");

        let result = clear_categories(&roots, &CacheCategoryId::ALL, later());

        assert!(
            result.failures.is_empty(),
            "failures: {:?}",
            result.failures
        );
        assert_eq!(result.freed_bytes, 17);
        assert_eq!(result.removed_files, 2);
        assert_eq!(result.usage.total_bytes, 0);
        assert_eq!(result.usage.total_files, 0);

        assert!(!roots.skins.join("alice.png").exists());
        assert!(!roots.yggdrasil_icons.join("littleskin.json").exists());
        // 非白名单文件与临时分片必须原样保留；根目录本身也不能被删除。
        assert!(roots.skins.join("keep.txt").exists());
        assert!(roots.skins.join("half.png.tmml-part").exists());
        assert!(roots.skins.join("nested").join("bob.png").exists());
        assert!(roots.yggdrasil_icons.join("nested").join("x.json").exists());
        assert!(roots.skins.is_dir());
        assert!(roots.yggdrasil_icons.is_dir());
        assert!(roots.skins.join("nested").is_dir());
    }

    #[test]
    fn empty_selection_is_a_noop_and_unknown_ids_are_rejected() {
        let temp = TempDir::new("selection");
        let roots = roots_in(temp.path());
        write(&roots.skins.join("alice.png"), b"keep");

        assert_eq!(
            resolve_selection(None).unwrap(),
            CacheCategoryId::ALL.to_vec()
        );
        assert!(resolve_selection(Some(vec![])).unwrap().is_empty());
        assert_eq!(
            resolve_selection(Some(vec![
                "yggdrasil_icons".into(),
                "skins".into(),
                "skins".into()
            ]))
            .unwrap(),
            CacheCategoryId::ALL.to_vec()
        );

        let error = resolve_selection(Some(vec!["minecraft_assets".into()])).unwrap_err();
        assert!(error.contains("未知缓存类别"), "unexpected error: {error}");
        // 前端传入的任意输入（即使长得像本机绝对路径）也不得被回显到错误里。
        let raw = "/tmp/secret/cache-list";
        let error = resolve_selection(Some(vec![raw.into()])).unwrap_err();
        assert!(error.contains("未知缓存类别"), "unexpected error: {error}");
        assert!(!error.contains(raw), "错误信息不得回显输入路径: {error}");

        let result = clear_categories(&roots, &[], later());
        assert_eq!(result.freed_bytes, 0);
        assert_eq!(result.removed_files, 0);
        assert!(result.failures.is_empty());
        // 空操作不删除任何文件，usage 是清理后的当前占用快照。
        assert_eq!(result.usage.total_bytes, 4);
        assert!(roots.skins.join("alice.png").exists());
    }

    #[test]
    fn missing_roots_are_safe_and_not_created() {
        let temp = TempDir::new("missing");
        let roots = roots_in(temp.path());

        let usage = scan_categories(&roots, later());
        assert_eq!(usage.total_bytes, 0);
        assert_eq!(usage.total_files, 0);
        assert!(!usage.categories.iter().any(|c| c.busy));

        let result = clear_categories(&roots, &CacheCategoryId::ALL, later());
        assert_eq!(result.freed_bytes, 0);
        assert_eq!(result.removed_files, 0);
        assert!(result.failures.is_empty());
        assert!(!roots.skins.exists());
        assert!(!roots.yggdrasil_icons.exists());
    }

    #[test]
    fn recently_written_cache_marks_category_busy_and_retry_recovers() {
        let temp = TempDir::new("busy");
        let roots = roots_in(temp.path());
        let png = roots.skins.join("alice.png");
        write(&png, &[1u8; 4]);
        write(&roots.yggdrasil_icons.join("littleskin.json"), &[2u8; 3]);

        let now = SystemTime::now();
        let usage = scan_categories(&roots, now);
        assert!(usage_for(&usage, CacheCategoryId::Skins).busy);
        assert!(usage_for(&usage, CacheCategoryId::YggdrasilIcons).busy);

        let blocked = clear_categories(&roots, &CacheCategoryId::ALL, now);
        assert_eq!(blocked.freed_bytes, 0);
        assert_eq!(blocked.removed_files, 0);
        assert_eq!(blocked.failures.len(), 2);
        assert!(blocked.failures.iter().all(|f| f.retryable));
        assert!(png.exists(), "busy category must not delete any file");
        assert!(roots.yggdrasil_icons.join("littleskin.json").exists());

        // 过一会儿（模拟等待写入完成）重试同一类别即可成功。
        let retried = clear_categories(&roots, &CacheCategoryId::ALL, later());
        assert!(retried.failures.is_empty());
        assert_eq!(retried.freed_bytes, 7);
        assert_eq!(retried.removed_files, 2);
        assert!(!png.exists());
    }

    #[test]
    fn active_temp_marker_blocks_category_but_is_never_deleted() {
        let temp = TempDir::new("temp-marker");
        let roots = roots_in(temp.path());
        write(&roots.yggdrasil_icons.join("littleskin.json"), &[1u8; 5]);
        let temp_file = roots.yggdrasil_icons.join(".littleskin.json.part.tmp");
        write(&temp_file, b"in-progress");

        let now = SystemTime::now();
        assert!(
            usage_for(
                &scan_categories(&roots, now),
                CacheCategoryId::YggdrasilIcons
            )
            .busy
        );

        let blocked = clear_categories(&roots, &[CacheCategoryId::YggdrasilIcons], now);
        assert_eq!(blocked.freed_bytes, 0);
        assert_eq!(blocked.failures.len(), 1);
        assert!(blocked.failures[0].retryable);
        assert!(temp_file.exists());
        assert!(roots.yggdrasil_icons.join("littleskin.json").exists());

        // 临时文件变旧后不再阻塞清理，但也不会被删除。
        let retried = clear_categories(&roots, &[CacheCategoryId::YggdrasilIcons], later());
        assert!(retried.failures.is_empty());
        assert_eq!(retried.removed_files, 1);
        assert!(!roots.yggdrasil_icons.join("littleskin.json").exists());
        assert!(temp_file.exists());
    }

    #[test]
    fn hidden_non_temp_files_are_ignored_without_blocking_cleanup() {
        let temp = TempDir::new("hidden");
        let roots = roots_in(temp.path());
        // 系统隐藏文件（如 macOS 的 .DS_Store）不是写入中的临时文件：
        // 不统计、不删除，也不应把整个类别判定为忙碌。
        let hidden = roots.skins.join(".DS_Store");
        write(&hidden, b"metadata");
        write(&roots.skins.join(".hidden.png"), b"hidden png");

        let usage = scan_categories(&roots, SystemTime::now());
        let skins = usage_for(&usage, CacheCategoryId::Skins);
        assert_eq!(skins.bytes, 0);
        assert_eq!(skins.files, 0);
        assert!(!skins.busy);

        let result = clear_categories(&roots, &CacheCategoryId::ALL, SystemTime::now());
        assert!(result.failures.is_empty());
        assert_eq!(result.freed_bytes, 0);
        assert_eq!(result.removed_files, 0);
        assert!(hidden.exists());
        assert!(roots.skins.join(".hidden.png").exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_never_followed_or_deleted() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new("symlink");
        let roots = roots_in(temp.path());
        let outside = TempDir::new("outside");
        let precious_png = outside.path().join("precious.png");
        let precious_file = outside.path().join("keep.txt");
        write(&precious_png, &[9u8; 20]);
        write(&precious_file, b"do not touch");
        fs::create_dir_all(&roots.skins).unwrap();
        write(&roots.skins.join("alice.png"), &[1u8; 3]);
        // 链接到目录、链接到白名单扩展名文件：都不得跟随、不得删除。
        symlink(outside.path(), roots.skins.join("linked-dir")).unwrap();
        symlink(&precious_png, roots.skins.join("linked.png")).unwrap();

        let usage = scan_categories(&roots, later());
        let skins = usage_for(&usage, CacheCategoryId::Skins);
        assert_eq!(skins.bytes, 3, "只有真实缓存文件被统计");
        assert_eq!(skins.files, 1);
        assert_eq!(skins.skipped_symlinks, 2);
        assert_eq!(usage.skipped_symlinks, 2);

        let result = clear_categories(&roots, &CacheCategoryId::ALL, later());
        assert!(result.failures.is_empty());
        assert_eq!(result.removed_files, 1);
        assert_eq!(result.freed_bytes, 3);
        assert!(!roots.skins.join("alice.png").exists());
        assert!(roots.skins.join("linked-dir").symlink_metadata().is_ok());
        assert!(roots.skins.join("linked.png").symlink_metadata().is_ok());
        assert!(precious_png.exists());
        assert!(precious_file.exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_root_is_reported_and_never_cleaned() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new("linked-root");
        let outside = TempDir::new("outside-root");
        write(&outside.path().join("precious.png"), &[7u8; 16]);
        let roots = Roots {
            config: temp.path().to_path_buf(),
            skins: temp.path().join(".cache").join("skins"),
            yggdrasil_icons: temp.path().join("yggdrasil_icons"),
        };
        fs::create_dir_all(temp.path().join(".cache")).unwrap();
        symlink(outside.path(), &roots.skins).unwrap();

        let usage = scan_categories(&roots, later());
        let skins = usage_for(&usage, CacheCategoryId::Skins);
        assert_eq!(skins.bytes, 0);
        assert_eq!(skins.files, 0);
        assert_eq!(skins.skipped_symlinks, 1);

        let result = clear_categories(&roots, &CacheCategoryId::ALL, later());
        assert_eq!(result.freed_bytes, 0);
        assert_eq!(result.removed_files, 0);
        assert_eq!(result.failures.len(), 1);
        assert_eq!(result.failures[0].id, CacheCategoryId::Skins);
        assert!(!result.failures[0].retryable);
        assert!(
            !result.failures[0].message.contains("linked-root"),
            "错误信息不得包含绝对路径: {}",
            result.failures[0].message
        );
        assert!(outside.path().join("precious.png").exists());
        assert!(roots.skins.symlink_metadata().is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_ancestor_is_rejected_for_scan_and_clear() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new("linked-ancestor");
        let outside = TempDir::new("outside-ancestor");
        write(
            &outside.path().join("skins").join("precious.png"),
            &[7u8; 16],
        );
        let config = temp.path().to_path_buf();
        let roots = Roots {
            skins: config.join(".cache").join("skins"),
            yggdrasil_icons: config.join("yggdrasil_icons"),
            config: config.clone(),
        };
        fs::create_dir_all(&roots.skins).unwrap();
        fs::create_dir_all(&roots.yggdrasil_icons).unwrap();
        write(&roots.yggdrasil_icons.join("ok.json"), b"12");
        // 把中间祖先 `.cache` 换成指向外部的符号链接；其内部 skins/ 含有真文件。
        fs::remove_dir_all(config.join(".cache")).unwrap();
        symlink(outside.path(), config.join(".cache")).unwrap();

        let usage = scan_categories(&roots, later());
        let skins = usage_for(&usage, CacheCategoryId::Skins);
        assert_eq!(skins.bytes, 0, "不得通过符号链接祖先读到外部文件");
        assert_eq!(skins.files, 0);
        assert!(skins.skipped_symlinks >= 1);
        // 另一类别不受影响，正常统计。
        assert_eq!(usage_for(&usage, CacheCategoryId::YggdrasilIcons).bytes, 2);

        let result = clear_categories(&roots, &CacheCategoryId::ALL, later());
        assert_eq!(result.freed_bytes, 2, "只清理未受影响的图标缓存");
        assert!(outside.path().join("skins").join("precious.png").exists());
        let skin_failure = result
            .failures
            .iter()
            .find(|f| f.id == CacheCategoryId::Skins)
            .expect("皮肤类别应返回失败项");
        assert!(!skin_failure.retryable);
        assert!(!skin_failure.message.contains("linked-ancestor"));
    }

    #[cfg(unix)]
    #[test]
    fn hardlinked_cache_files_are_ignored_and_never_deleted() {
        let temp = TempDir::new("hardlink");
        let roots = roots_in(temp.path());
        let outside = TempDir::new("outside-hardlink");
        let precious = outside.path().join("precious.bin");
        write(&precious, &[5u8; 12]);
        fs::create_dir_all(&roots.skins).unwrap();
        // 缓存根目录下放一个指向外部文件的硬链接（白名单名称 + 普通文件）。
        let hard = roots.skins.join("hard.png");
        fs::hard_link(&precious, &hard).unwrap();
        write(&roots.skins.join("normal.png"), &[1u8; 3]);

        let usage = scan_categories(&roots, later());
        let skins = usage_for(&usage, CacheCategoryId::Skins);
        assert_eq!(skins.bytes, 3, "硬链接文件不得计入可清理占用");
        assert_eq!(skins.files, 1);

        let result = clear_categories(&roots, &CacheCategoryId::ALL, later());
        assert!(result.failures.is_empty());
        assert_eq!(result.freed_bytes, 3);
        assert_eq!(result.removed_files, 1);
        assert!(hard.exists(), "硬链接目录项本身也不能被删除");
        assert!(precious.exists());
        assert!(!roots.skins.join("normal.png").exists());
    }

    #[test]
    fn serialized_contract_uses_camel_case_and_stable_ids() {
        let temp = TempDir::new("json");
        let roots = roots_in(temp.path());
        write(&roots.skins.join("alice.png"), b"1234");
        let value = serde_json::to_value(scan_categories(&roots, later())).unwrap();

        assert!(value.get("totalBytes").is_some());
        assert!(value.get("totalFiles").is_some());
        assert!(value.get("skippedSymlinks").is_some());
        assert!(value.get("scannedAtMs").is_some());
        let categories = value["categories"].as_array().unwrap();
        assert_eq!(categories.len(), 2);
        assert_eq!(categories[0]["id"], "skins");
        assert_eq!(categories[1]["id"], "yggdrasil_icons");
        for key in [
            "id",
            "label",
            "description",
            "bytes",
            "files",
            "shared",
            "busy",
            "skippedSymlinks",
        ] {
            assert!(
                categories[0].get(key).is_some(),
                "missing category field {key}"
            );
        }
        assert_eq!(categories[0]["shared"], false);

        let result = clear_categories(&roots, &CacheCategoryId::ALL, later());
        let value = serde_json::to_value(result).unwrap();
        assert!(value.get("freedBytes").is_some());
        assert!(value.get("removedFiles").is_some());
        assert!(value.get("failures").is_some());
        assert!(value.get("usage").is_some());
    }
}
