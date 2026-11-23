//! OpenJDK 供应商下载与安装。
//!
//! 设计目标：用「一个供应商枚举 + 三类解析策略」覆盖全部受支持供应商，避免为每家写一套
//! 独立流程：
//! - JSON API 型：Eclipse Temurin、Azul Zulu、BellSoft Liberica
//! - GitHub Releases 型：IBM Semeru、Alibaba Dragonwell、Tencent Kona
//! - URL 模板型：Microsoft Build of OpenJDK
//!
//! 仅支持 Windows 与 Linux（项目不出 macOS 构建）。Red Hat 的二进制归档需登录开发者账号、
//! 无可拼接的稳定地址，故不支持；华为云镜像内容停留在 2021 年，亦不纳入。

pub mod install;
pub mod platform;
pub mod providers;

pub use install::{
    cancel_download, delete_managed_jdk, download_and_install, JDK_FINISHED_EVENT, JDK_PROGRESS_EVENT,
};
pub use platform::{current_arch, current_os, JdkArch, JdkOs};
pub use providers::resolve_package;

/// 受支持的 JDK 供应商
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum JdkVendor {
    Temurin,
    Zulu,
    Liberica,
    Microsoft,
    Semeru,
    Dragonwell,
    Kona,
}

impl JdkVendor {
    /// 稳定的机器标识（同时也是落盘目录前缀）
    pub fn id(self) -> &'static str {
        match self {
            Self::Temurin => "temurin",
            Self::Zulu => "zulu",
            Self::Liberica => "liberica",
            Self::Microsoft => "microsoft",
            Self::Semeru => "semeru",
            Self::Dragonwell => "dragonwell",
            Self::Kona => "kona",
        }
    }

    /// 展示名
    pub fn label(self) -> &'static str {
        match self {
            Self::Temurin => "Eclipse Temurin",
            Self::Zulu => "Azul Zulu",
            Self::Liberica => "BellSoft Liberica",
            Self::Microsoft => "Microsoft Build of OpenJDK",
            Self::Semeru => "IBM Semeru",
            Self::Dragonwell => "Alibaba Dragonwell",
            Self::Kona => "Tencent Kona",
        }
    }
}

/// 归档格式
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JdkArchiveKind {
    Zip,
    TarGz,
}

/// 解析完成后得到的可下载包
#[derive(Clone, Debug)]
pub struct JdkPackage {
    /// 下载地址
    pub url: String,
    /// 目标文件名
    pub file_name: String,
    /// 版本展示串
    pub version_label: String,
    /// 归档格式
    pub archive: JdkArchiveKind,
    /// 可选的 SHA-1（供应商提供时用于下载后校验）
    pub sha1: Option<String>,
}
