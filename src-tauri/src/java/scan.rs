//! 本机 Java 运行时扫描（纯只读）。
//!
//! 候选来源分为四类：`JAVA_HOME`、`PATH`、平台常见安装目录、以及启动器自建目录
//! （`dirs::jdk_root()`）。每个候选执行一次 `java -XshowSettings:properties -version`
//! 取主版本与位数，并从 `<home>/release` 读取版本串与供应商；按规范化路径去重。
//!
//! 不修改、不删除任何系统 Java。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use futures_util::stream::{self, StreamExt};

use crate::appfile::dirs;

use super::probe_java;

/// 同时探测的候选数量上限，避免一次性拉起过多 `java` 进程
const PROBE_CONCURRENCY: usize = 6;
/// 每个根目录下最多探测的子目录数
const MAX_CHILDREN: usize = 64;

/// 本机一个可用的 Java 运行时
#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JavaInstallation {
    /// java 可执行文件绝对路径
    pub path: String,
    /// `bin` 的父目录（即该可执行文件所属的运行时根目录）
    pub home: String,
    /// 主版本号；探测失败为 None
    pub major: Option<u64>,
    /// 完整版本串（来自 `release` 文件）
    pub version: Option<String>,
    /// 供应商（来自 `release` 文件的 IMPLEMENTOR/JAVA_VENDOR）
    pub vendor: Option<String>,
    /// 运行时类型：`jdk`（含 javac）或 `jre`
    pub runtime: Option<String>,
    /// 位数（32 / 64）
    pub bits: Option<u32>,
    /// 是否位于启动器自建目录（仅此类的允许删除）
    pub managed: bool,
}

fn java_exe_name() -> &'static str {
    if cfg!(windows) {
        "java.exe"
    } else {
        "java"
    }
}

fn javac_name() -> &'static str {
    if cfg!(windows) {
        "javac.exe"
    } else {
        "javac"
    }
}

// | 候选枚举 |

fn push_candidate(list: &mut Vec<PathBuf>, path: PathBuf) {
    if path.is_file() {
        list.push(path);
    }
}

/// 把一个目录视作运行时根目录，尝试其 `bin/java` 与旧式 `<root>/jre/bin/java`
fn push_home(list: &mut Vec<PathBuf>, home: &Path) {
    push_candidate(list, home.join("bin").join(java_exe_name()));
    push_candidate(list, home.join("jre").join("bin").join(java_exe_name()));
}

/// 遍历目录下的直接子目录，各自按运行时根目录处理
fn push_home_children(list: &mut Vec<PathBuf>, root: &Path, max: usize) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut count = 0usize;
    for entry in entries.flatten() {
        if count >= max {
            break;
        }
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        push_home(list, &path);
        count += 1;
    }
}

#[cfg(windows)]
fn collect_platform_roots(list: &mut Vec<PathBuf>) {
    let mut bases: Vec<PathBuf> = Vec::new();
    for key in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(value) = std::env::var_os(key) {
            bases.push(PathBuf::from(value));
        }
    }
    if let Some(value) = std::env::var_os("LOCALAPPDATA") {
        bases.push(PathBuf::from(value).join("Programs"));
    }

    // 各发行商在 Program Files 下的目录名（其下通常再有一层版本目录）
    const VENDORS: &[&str] = &[
        "Java",
        "Eclipse Adoptium",
        "Eclipse Foundation",
        "Microsoft",
        "Zulu",
        "BellSoft",
        "Amazon Corretto",
        "IBM",
        "Semeru",
        "RedHat",
        "Tencent",
        "AdoptOpenJDK",
        "OpenJDK",
        "JDK",
    ];
    for base in &bases {
        for vendor in VENDORS {
            let dir = base.join(vendor);
            push_home(list, &dir);
            push_home_children(list, &dir, MAX_CHILDREN);
        }
    }

    if let Some(home) = std::env::var_os("USERPROFILE") {
        push_home_children(list, &PathBuf::from(home).join(".jdks"), MAX_CHILDREN);
    }
}

#[cfg(not(windows))]
fn collect_platform_roots(list: &mut Vec<PathBuf>) {
    for root in ["/usr/lib/jvm", "/usr/java", "/opt/java", "/opt/jdk"] {
        let root = Path::new(root);
        push_home(list, root);
        push_home_children(list, root, MAX_CHILDREN);
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        push_home_children(list, &home.join(".sdkman/candidates/java"), MAX_CHILDREN);
        push_home_children(list, &home.join(".jdks"), MAX_CHILDREN);
    }
}

/// 启动器自建目录：`<jdk_root>/<vendor>-<major>/...`，解压结构可能嵌套，故递归寻找到含 `bin/java` 的层级
fn collect_managed(list: &mut Vec<PathBuf>, root: &Path, depth: usize) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if entry.file_name().to_string_lossy() == ".tmp" {
            continue;
        }
        let bin = path.join("bin").join(java_exe_name());
        if bin.is_file() {
            list.push(bin);
        } else {
            collect_managed(list, &path, depth + 1);
        }
    }
}

fn collect_candidates() -> Vec<PathBuf> {
    let mut list = Vec::new();

    if let Some(java_home) = std::env::var_os("JAVA_HOME") {
        push_home(&mut list, Path::new(&java_home));
    }

    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            push_candidate(&mut list, dir.join(java_exe_name()));
        }
    }

    collect_platform_roots(&mut list);

    if let Ok(root) = dirs::jdk_root() {
        collect_managed(&mut list, &root, 0);
    }

    list
}

// | 单个候选检查 |

struct ReleaseInfo {
    version: Option<String>,
    vendor: Option<String>,
}

fn parse_release_file(text: &str) -> ReleaseInfo {
    let mut version = None;
    let mut vendor = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("JAVA_VERSION=") {
            version = Some(rest.trim().trim_matches('"').to_string());
        } else if vendor.is_none() {
            for key in ["IMPLEMENTOR=", "JAVA_VENDOR="] {
                if let Some(rest) = line.strip_prefix(key) {
                    let value = rest.trim().trim_matches('"').to_string();
                    if !value.is_empty() {
                        vendor = Some(value);
                    }
                }
            }
        }
    }
    ReleaseInfo { version, vendor }
}

async fn read_release(home: &Path) -> Option<ReleaseInfo> {
    let text = tokio::fs::read_to_string(home.join("release")).await.ok()?;
    Some(parse_release_file(&text))
}

fn is_managed(path: &Path, managed_root: Option<&Path>) -> bool {
    let Some(root) = managed_root else {
        return false;
    };
    if path.starts_with(root) {
        return true;
    }
    match std::fs::canonicalize(path) {
        Ok(canonical) => canonical.starts_with(root),
        Err(_) => false,
    }
}

async fn inspect(path: PathBuf, managed_root: Option<&Path>) -> JavaInstallation {
    let display = path.display().to_string();
    let probe = probe_java(&display).await.unwrap_or_default();
    // bin 的父目录即运行时根目录：<home>/bin/java 与 <home>/jre/bin/java 都能得到正确 home
    let home = path
        .parent()
        .and_then(|bin| bin.parent())
        .map(Path::to_path_buf);

    let (version, vendor) = match &home {
        Some(home) => match read_release(home).await {
            Some(info) => (info.version, info.vendor),
            None => (None, None),
        },
        None => (None, None),
    };

    let runtime = match &home {
        Some(home) => {
            if tokio::fs::try_exists(home.join("bin").join(javac_name()))
                .await
                .unwrap_or(false)
            {
                Some("jdk".to_string())
            } else {
                Some("jre".to_string())
            }
        }
        None => None,
    };

    JavaInstallation {
        path: display,
        home: home
            .as_ref()
            .map(|h| h.display().to_string())
            .unwrap_or_default(),
        major: probe.major,
        version,
        vendor,
        runtime,
        bits: probe.bits,
        managed: is_managed(&path, managed_root),
    }
}

/// 扫描本机全部 Java 运行时（只读）。结果按主版本降序、路径升序排列。
pub async fn list_local_javas() -> Vec<JavaInstallation> {
    let managed_root = dirs::jdk_root().ok();

    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut unique: Vec<PathBuf> = Vec::new();
    for path in collect_candidates() {
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.insert(key) {
            unique.push(path);
        }
    }

    let mut list: Vec<JavaInstallation> = stream::iter(unique)
        .map(|path| {
            let managed_root = managed_root.clone();
            async move { inspect(path, managed_root.as_deref()).await }
        })
        .buffer_unordered(PROBE_CONCURRENCY)
        .collect()
        .await;

    list.sort_by(|a, b| b.major.cmp(&a.major).then_with(|| a.path.cmp(&b.path)));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_release_file() {
        let text = "IMPLEMENTOR=\"Eclipse Adoptium\"\nJAVA_VERSION=\"21.0.2\"\nMODULES=\"java.base\"\n";
        let info = parse_release_file(text);
        assert_eq!(info.version.as_deref(), Some("21.0.2"));
        assert_eq!(info.vendor.as_deref(), Some("Eclipse Adoptium"));
    }

    #[test]
    fn falls_back_to_java_vendor() {
        let info = parse_release_file("JAVA_VERSION=\"1.8.0_392\"\nJAVA_VENDOR=\"Oracle Corporation\"\n");
        assert_eq!(info.vendor.as_deref(), Some("Oracle Corporation"));
    }

    #[test]
    fn missing_release_fields_are_none() {
        let info = parse_release_file("OS_NAME=\"Linux\"\n");
        assert!(info.version.is_none());
        assert!(info.vendor.is_none());
    }
}
