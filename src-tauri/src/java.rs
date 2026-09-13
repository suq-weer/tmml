//! 本地 Java 运行时探测。
//!
//! 用于在 NeoForge 安装前给出明确的「Java 版本过低」提示，而不是把 JVM 原始堆栈
//! 抛给用户。探测失败（Java 不存在/输出无法解析）一律返回 `None`，不阻断安装流程。

use std::process::Stdio;

use anyhow::Result;
use tokio::process::Command;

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

/// 探测本地 Java 主版本号；无法启动或解析失败时返回 `Ok(None)`。
pub async fn probe_java_major(java_bin: &str) -> Result<Option<u64>> {
    let output = Command::new(java_bin)
        .arg("-XshowSettings:properties")
        .arg("-version")
        .stdin(Stdio::null())
        .output()
        .await;

    let output = match output {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!("探测 Java 版本失败（{}）: {}", java_bin, e);
            return Ok(None);
        }
    };

    // `java -version` 输出到 stderr，`-XshowSettings` 属性通常也在 stderr，合并解析更稳
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok(parse_java_major(&text))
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
}
