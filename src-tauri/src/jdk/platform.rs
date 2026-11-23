//! JDK 供应商侧的 OS / 架构 token 映射。
//!
//! `crate::platform` 的 `os_name()` / `arch_suffix()` 服务于 Minecraft 的 rules 语义
//! （macOS 为 `osx`、架构为 `amd64`/`arm64`），与各 JDK 供应商的命名并不一致，
//! 因此这里独立映射，避免互相污染既有语义。

use anyhow::{bail, Result};

use super::JdkArchiveKind;

/// 受支持的平台（仅 Windows 与 Linux）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JdkOs {
    Windows,
    Linux,
}

impl JdkOs {
    /// 多数供应商使用的 os token（Temurin / Zulu / Liberica / Semeru 等）
    pub fn token(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
        }
    }

    /// 该平台默认的归档格式
    pub fn archive_kind(self) -> JdkArchiveKind {
        match self {
            Self::Windows => JdkArchiveKind::Zip,
            Self::Linux => JdkArchiveKind::TarGz,
        }
    }

    /// 归档扩展名（用于从候选资产中挑选）
    pub fn archive_suffix(self) -> &'static str {
        match self {
            Self::Windows => ".zip",
            Self::Linux => ".tar.gz",
        }
    }
}

/// 当前运行平台；不支持时报错
pub fn current_os() -> Result<JdkOs> {
    match std::env::consts::OS {
        "windows" => Ok(JdkOs::Windows),
        "linux" => Ok(JdkOs::Linux),
        other => bail!("当前平台（{}）暂不支持下载 JDK，仅支持 Windows 与 Linux", other),
    }
}

/// 受支持的架构
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JdkArch {
    X64,
    Aarch64,
}

impl JdkArch {
    /// 多数供应商使用的架构 token
    pub fn token(self) -> &'static str {
        match self {
            Self::X64 => "x64",
            Self::Aarch64 => "aarch64",
        }
    }

    /// Azul Metadata API 使用的架构取值
    pub fn azul_token(self) -> &'static str {
        match self {
            Self::X64 => "x86_64",
            Self::Aarch64 => "aarch64",
        }
    }

    /// BellSoft API 的 arch 取值（64 位由 `bitness=64` 表达）
    pub fn liberica_token(self) -> &'static str {
        match self {
            Self::X64 => "x86",
            Self::Aarch64 => "arm",
        }
    }

    /// 归档文件名中可能出现的架构关键字
    pub fn file_keywords(self) -> &'static [&'static str] {
        match self {
            Self::X64 => &["x64", "x86_64", "amd64"],
            Self::Aarch64 => &["aarch64", "arm64"],
        }
    }
}

/// 当前架构；不支持时报错
pub fn current_arch() -> Result<JdkArch> {
    match std::env::consts::ARCH {
        "x86_64" | "amd64" => Ok(JdkArch::X64),
        "aarch64" | "arm64" => Ok(JdkArch::Aarch64),
        other => bail!("当前架构（{}）暂不支持下载 JDK", other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_platform_is_supported() {
        // 本项目的构建目标仅 Windows / Linux
        assert!(current_os().is_ok());
        assert!(current_arch().is_ok());
    }

    #[test]
    fn archive_suffix_matches_kind() {
        assert_eq!(JdkOs::Windows.archive_suffix(), ".zip");
        assert_eq!(JdkOs::Linux.archive_suffix(), ".tar.gz");
        assert_eq!(JdkOs::Linux.archive_kind(), JdkArchiveKind::TarGz);
    }

    #[test]
    fn arch_keywords_cover_common_naming() {
        assert!(JdkArch::X64.file_keywords().contains(&"amd64"));
        assert!(JdkArch::Aarch64.file_keywords().contains(&"arm64"));
    }
}
