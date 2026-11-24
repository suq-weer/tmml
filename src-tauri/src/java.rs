//! 本地 Java 运行时探测、兼容性阈值与扫描。
//!
//! 三个职责：
//! 1. 从 `java -XshowSettings:properties -version` 输出解析主版本与位数（[`JavaProbe`]）；
//! 2. 计算某个 Minecraft 版本要求的最低运行时（[`required_java`]，含 64 位要求）；
//! 3. 只读扫描本机已安装的运行时（[`scan`] 子模块 / [`list_local_javas`]）。
//!
//! 探测失败（Java 不存在/输出无法解析）一律返回 `None`，不阻断调用方流程。

pub mod scan;

use std::process::Stdio;

use anyhow::Result;
use tokio::process::Command;

pub use scan::{list_local_javas, JavaInstallation};

// | 探测 |

/// 一次探测得到的运行时信息
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JavaProbe {
    /// 主版本号（Java 1.8 -> 8）
    pub major: Option<u64>,
    /// 位数（32 / 64）；无法判定为 None
    pub bits: Option<u32>,
}

/// 从 Java 版本输出中解析主版本号。
///
/// 兼容多种形态：
/// - `java.specification.version = 21`
/// - `java.specification.version = 1.8`（旧式）
/// - `openjdk version "17.0.9" 2023-10-17`
/// - `java version "1.8.0_392"`
pub fn parse_java_major(text: &str) -> Option<u64> {
    // 1) `-XshowSettings:properties` 的 `key = value` 行最可靠
    for line in text.lines() {
        let line = line.trim();
        for key in ["java.specification.version", "java.version"] {
            if let Some(rest) = line.strip_prefix(key) {
                let value = rest
                    .trim_start_matches(['=', ' ', '\t'])
                    .split_whitespace()
                    .next()
                    .unwrap_or("");
                if let Some(v) = normalize_major(value) {
                    return Some(v);
                }
            }
        }
    }
    // 2) 回退到 `... version "X" ...` 横幅形态
    if let Some(idx) = text.find("version") {
        let rest = &text[idx..];
        if let Some(start) = rest.find('"') {
            if let Some(end) = rest[start + 1..].find('"') {
                let value = &rest[start + 1..start + 1 + end];
                if let Some(v) = normalize_major(value) {
                    return Some(v);
                }
            }
        }
    }
    None
}

/// 把 `21` / `21.0.1` / `1.8.0_392` 归一化为主版本号
fn normalize_major(raw: &str) -> Option<u64> {
    let raw = raw.trim().trim_matches('"');
    if raw.is_empty() {
        return None;
    }
    let mut parts = raw.split(['.', '_', '-', '+']);
    let first = parts.next().and_then(|s| s.parse::<u64>().ok())?;
    if first == 1 {
        // 旧式 `1.8.0` -> 8
        parts.next().and_then(|s| s.parse::<u64>().ok())
    } else {
        Some(first)
    }
}

/// 从架构名推断位数（`os.arch` 兜底用）
pub fn bits_from_arch(arch: &str) -> Option<u32> {
    match arch.trim().to_ascii_lowercase().as_str() {
        "amd64" | "x86_64" | "x64" | "aarch64" | "arm64" | "ppc64le" | "s390x" | "riscv64" => {
            Some(64)
        }
        "x86" | "i386" | "i486" | "i586" | "i686" | "arm" => Some(32),
        _ => None,
    }
}

/// 从 Java 探测输出中解析位数：优先 `sun.arch.data.model`，回退 `os.arch`
pub fn parse_java_bits(text: &str) -> Option<u32> {
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("sun.arch.data.model") {
            let value = rest.trim_start_matches(['=', ' ', '\t']).trim();
            if let Ok(bits) = value.parse::<u32>() {
                if bits == 32 || bits == 64 {
                    return Some(bits);
                }
            }
        }
    }
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("os.arch") {
            let value = rest.trim_start_matches(['=', ' ', '\t']).trim();
            if let Some(bits) = bits_from_arch(value) {
                return Some(bits);
            }
        }
    }
    None
}

/// 合并 stdout/stderr 后统一解析（`-version` 走 stderr，`-XshowSettings` 属性亦在 stderr）
fn parse_probe_output(stdout: &[u8], stderr: &[u8]) -> JavaProbe {
    let mut text = String::from_utf8_lossy(stdout).to_string();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(stderr));
    JavaProbe {
        major: parse_java_major(&text),
        bits: parse_java_bits(&text),
    }
}

/// 探测本地 Java 的主版本与位数；无法启动时返回默认值（两项均为 None）。
pub async fn probe_java(java_bin: &str) -> Result<JavaProbe> {
    let output = Command::new(java_bin)
        .arg("-XshowSettings:properties")
        .arg("-version")
        .stdin(Stdio::null())
        .output()
        .await;

    let output = match output {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!("探测 Java 失败（{}）: {}", java_bin, e);
            return Ok(JavaProbe::default());
        }
    };

    Ok(parse_probe_output(&output.stdout, &output.stderr))
}

/// 仅取主版本号（加载器安装等既有调用方使用）
pub async fn probe_java_major(java_bin: &str) -> Result<Option<u64>> {
    Ok(probe_java(java_bin).await?.major)
}

/// 同步探测（供启动会话线程等非 async 上下文使用）。
///
/// 与 [`probe_java`] 解析逻辑完全一致；Java 无法启动时返回 `Err`，由调用方决定如何提示。
pub fn probe_java_sync(java_bin: &str) -> Result<JavaProbe> {
    let output = std::process::Command::new(java_bin)
        .arg("-XshowSettings:properties")
        .arg("-version")
        .stdin(Stdio::null())
        .output()?;
    Ok(parse_probe_output(&output.stdout, &output.stderr))
}

// | 兼容性阈值 |

/// 某版本所需的运行时要求
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JavaRequirement {
    /// 最低主版本
    pub major: u64,
    /// 是否额外要求 64 位运行时
    pub require_64bit: bool,
}

/// 内置兜底边界表：`(最低主版本, 是否要求 64 位, 起始发布序号)`。
///
/// 仅在 version.json 缺少 `javaVersion.majorVersion` 时使用。边界与 Minecraft 的
/// Java 版本变更点一致：
/// - 1.17（边界快照 `21w19a`）起最低 Java 16
/// - 1.18（边界快照 `1.18-pre2`）起最低 Java 17
/// - 1.20.5（边界快照 `24w14a`）起最低 Java 21，且要求 64 位
/// - 26.1（边界快照 `26.1-snapshot-1`）起最低 Java 25
const BOUNDARIES: &[(u64, bool, (u32, u32, u32))] = &[
    (8, false, (0, 0, 0)),
    (16, false, (1, 17, 0)),
    (17, false, (1, 18, 0)),
    (21, true, (1, 20, 5)),
    (25, true, (26, 1, 0)),
];

/// 计算某个 Minecraft 实例要求的最低运行时。
///
/// **优先**使用 version.json 的 `javaVersion.majorVersion`（其值本身即在上述边界处变化），
/// 当该字段缺失或为 0 时回退内置版本表；是否要求 64 位由内置边界表决定（与 JSON 无关）。
pub fn required_java(version_id: &str, json_major: Option<u64>) -> JavaRequirement {
    let (fallback_major, require_64bit) = boundary_for(version_id);
    let major = match json_major {
        Some(m) if m > 0 => m,
        _ => fallback_major,
    };
    JavaRequirement {
        major,
        require_64bit,
    }
}

/// 按版本 id 在边界表中定位；无法判定时取最宽松值，避免误拦
fn boundary_for(version_id: &str) -> (u64, bool) {
    let Some(ordinal) = version_ordinal(version_id) else {
        return (8, false);
    };
    let mut picked = (8u64, false);
    for (major, require_64bit, boundary) in BOUNDARIES {
        if *boundary <= ordinal {
            picked = (*major, *require_64bit);
        }
    }
    picked
}

/// 把版本 id 归一化为可比较的发布序号 `(major, minor, patch)`。
///
/// - 发布号 `1.20.5` / `1.21` / `26.1` 直接取数字段；
/// - 预发布/候选/快照后缀（`1.18-pre2`、`1.21-rc1`、`26.1-snapshot-1`）归并到目标发布号，
///   因此 `1.18-pre2` 与 `1.18` 同档；
/// - 周快照（`24w14a`）按所处时代近似映射到对应档位（见 [`snapshot_tier`]）。
fn version_ordinal(version_id: &str) -> Option<(u32, u32, u32)> {
    let id = version_id.trim();
    if id.is_empty() {
        return None;
    }
    if let Some((year, week)) = parse_weekly_snapshot(id) {
        return Some(snapshot_tier(year, week));
    }
    let base = id.split('-').next().unwrap_or(id);
    let mut parts = base.split('.');
    let major: u32 = parts.next()?.trim().parse().ok()?;
    let minor: u32 = parts.next().unwrap_or("0").trim().parse().ok()?;
    let patch: u32 = parts.next().unwrap_or("0").trim().parse().ok()?;
    Some((major, minor, patch))
}

/// 解析 Mojang 周快照 id（`21w19a` -> `(2021, 19)`）
fn parse_weekly_snapshot(id: &str) -> Option<(u32, u32)> {
    let (year, rest) = id.split_once('w')?;
    if year.len() != 2 || !year.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let suffix = &rest[digits.len()..];
    if suffix.len() != 1 || !suffix.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    Some((2000 + year.parse::<u32>().ok()?, digits.parse().ok()?))
}

/// 周快照落到所在时代的发布档位（保守近似；JSON 可用时不会走到这里）。
///
/// 档位切分点按「该 Java 版本要求开始的周次」近似：
/// `21w19a` 起 1.17 档（Java 16）、`21w37a` 起 1.18 档（Java 17，首个 1.18 快照）、
/// `24w14a` 起 1.20.5 档（Java 21 且要求 64 位）、`26w01a` 起新式版本号档（Java 25）。
fn snapshot_tier(year: u32, week: u32) -> (u32, u32, u32) {
    let key = (year, week);
    if key < (2021, 19) {
        (1, 16, 5)
    } else if key < (2021, 37) {
        (1, 17, 0)
    } else if key < (2024, 14) {
        (1, 18, 0)
    } else if key >= (2026, 1) {
        (26, 1, 0)
    } else {
        (1, 20, 5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modern_specification() {
        let text = "    java.specification.version = 21\n    java.version = 21.0.1\n";
        assert_eq!(parse_java_major(text), Some(21));
    }

    #[test]
    fn parses_legacy_1_8_specification() {
        let text = "    java.specification.version = 1.8\n    java.version = 1.8.0_392\n";
        assert_eq!(parse_java_major(text), Some(8));
    }

    #[test]
    fn parses_modern_banner() {
        let text = "openjdk version \"17.0.9\" 2023-10-17\nOpenJDK Runtime Environment";
        assert_eq!(parse_java_major(text), Some(17));
    }

    #[test]
    fn parses_legacy_banner() {
        let text = "java version \"1.8.0_392\"\nJava(TM) SE Runtime Environment";
        assert_eq!(parse_java_major(text), Some(8));
    }

    #[test]
    fn returns_none_on_garbage() {
        assert_eq!(parse_java_major("command not found"), None);
        assert_eq!(parse_java_major(""), None);
    }

    #[test]
    fn normalize_forms() {
        assert_eq!(normalize_major("21"), Some(21));
        assert_eq!(normalize_major("21.0.1"), Some(21));
        assert_eq!(normalize_major("1.8.0_392"), Some(8));
        assert_eq!(normalize_major("1.7"), Some(7));
        assert_eq!(normalize_major("abc"), None);
    }

    #[test]
    fn parses_bits_from_data_model() {
        let text = "    sun.arch.data.model = 64\n    os.arch = amd64\n";
        assert_eq!(parse_java_bits(text), Some(64));
        let text32 = "    sun.arch.data.model = 32\n";
        assert_eq!(parse_java_bits(text32), Some(32));
    }

    #[test]
    fn parses_bits_falls_back_to_os_arch() {
        assert_eq!(parse_java_bits("    os.arch = aarch64\n"), Some(64));
        assert_eq!(parse_java_bits("    os.arch = i686\n"), Some(32));
        assert_eq!(parse_java_bits("no arch here"), None);
    }

    #[test]
    fn requirement_boundaries_by_release() {
        assert_eq!(
            required_java("1.16.5", None),
            JavaRequirement {
                major: 8,
                require_64bit: false
            }
        );
        assert_eq!(
            required_java("1.17", None),
            JavaRequirement {
                major: 16,
                require_64bit: false
            }
        );
        assert_eq!(
            required_java("1.17.1", None),
            JavaRequirement {
                major: 16,
                require_64bit: false
            }
        );
        assert_eq!(
            required_java("1.18-pre2", None),
            JavaRequirement {
                major: 17,
                require_64bit: false
            }
        );
        assert_eq!(
            required_java("1.19.4", None),
            JavaRequirement {
                major: 17,
                require_64bit: false
            }
        );
        assert_eq!(
            required_java("1.20.4", None),
            JavaRequirement {
                major: 17,
                require_64bit: false
            }
        );
        assert_eq!(
            required_java("1.20.5", None),
            JavaRequirement {
                major: 21,
                require_64bit: true
            }
        );
        assert_eq!(
            required_java("1.21.1", None),
            JavaRequirement {
                major: 21,
                require_64bit: true
            }
        );
        assert_eq!(
            required_java("26.1", None),
            JavaRequirement {
                major: 25,
                require_64bit: true
            }
        );
        assert_eq!(
            required_java("26.1-snapshot-1", None),
            JavaRequirement {
                major: 25,
                require_64bit: true
            }
        );
    }

    #[test]
    fn requirement_boundaries_by_snapshot() {
        assert_eq!(
            required_java("21w18a", None),
            JavaRequirement {
                major: 8,
                require_64bit: false
            }
        );
        assert_eq!(
            required_java("21w19a", None),
            JavaRequirement {
                major: 16,
                require_64bit: false
            }
        );
        assert_eq!(
            required_java("21w30a", None),
            JavaRequirement {
                major: 16,
                require_64bit: false
            }
        );
        assert_eq!(
            required_java("21w37a", None),
            JavaRequirement {
                major: 17,
                require_64bit: false
            }
        );
        assert_eq!(
            required_java("23w40a", None),
            JavaRequirement {
                major: 17,
                require_64bit: false
            }
        );
        assert_eq!(
            required_java("24w14a", None),
            JavaRequirement {
                major: 21,
                require_64bit: true
            }
        );
        assert_eq!(
            required_java("25w10a", None),
            JavaRequirement {
                major: 21,
                require_64bit: true
            }
        );
        assert_eq!(
            required_java("26w05a", None),
            JavaRequirement {
                major: 25,
                require_64bit: true
            }
        );
    }

    #[test]
    fn json_major_takes_precedence() {
        // JSON 有值 -> 以 JSON 为准
        assert_eq!(required_java("1.20.4", Some(21)).major, 21);
        // JSON 为 0 / 缺失 -> 回退内置表
        assert_eq!(required_java("1.20.4", Some(0)).major, 17);
        assert_eq!(required_java("1.20.4", None).major, 17);
    }

    #[test]
    fn unknown_version_is_permissive() {
        assert_eq!(
            required_java("", None),
            JavaRequirement {
                major: 8,
                require_64bit: false
            }
        );
        assert_eq!(required_java("not-a-version", None).major, 8);
    }
}
