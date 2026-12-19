//! 构建期内置的第三方服务凭据。
//!
//! CurseForge Core API 只校验 `x-api-key`。密钥直接随构建内置，默认无需配置；
//! 环境变量 `TMML_CURSEFORGE_API_KEY` 优先，便于本地替换而不重新编译。
//! 密钥只会在官方 `https://api.curseforge.com` 请求中发送（见 `downloader::sources`）。

/// 内置 CurseForge 官方 API 密钥。
const EMBEDDED_CURSEFORGE_API_KEY: &str =
    "$2a$10$XhjtJLg42xoV99rg2l3RZuGVzlu4.oiI.1FxvTf.d5DP2YKQj/oC.";

/// Microsoft Entra 应用（公共客户端）ID，用于 Microsoft / Xbox 设备码登录。
///
/// 客户端 ID 是公开标识而非密钥；设备码登录属于公共客户端流程，不需要客户端密钥。
/// 见 `auth_microsoft`。
pub const MICROSOFT_CLIENT_ID: &str = "1d0ff193-113d-4913-a585-6b0938fafe4d";

/// 返回当前生效的 CurseForge API 密钥：环境变量优先，否则使用内置值。
pub fn curseforge_api_key() -> Option<String> {
    std::env::var("TMML_CURSEFORGE_API_KEY")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            let embedded = EMBEDDED_CURSEFORGE_API_KEY.trim();
            (!embedded.is_empty()).then(|| embedded.to_owned())
        })
}
