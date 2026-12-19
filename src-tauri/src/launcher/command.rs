//! Minecraft 启动命令生成器。
//!
//! 先由 `<version>.json`（arguments.jvm / arguments.game 的规则与令牌）生成一段
//! 带参数的完整命令，再套用实例配置里的命令前缀 / 后缀、自定义 JVM/游戏参数、
//! 分辨率与 javaPath，输出最终用于启动 Minecraft 的命令。

use std::{collections::HashMap, path::PathBuf};

use anyhow::{bail, Result};

use crate::{
    downloader::deserializer::{self, ArgumentValue, StringOrArgument},
    instance::InstanceConfig,
    platform::{features_default, path_separator, rules_allow, FeatureState},
};

use super::redact::mask_argv;

/// 本次启动涉及的文件系统路径（绝对路径）
#[derive(Debug, Clone)]
pub struct LaunchPaths {
    /// 实例目录（游戏目录），即 versions/<dir>
    pub game_dir: PathBuf,
    /// versions/<dir>/natives
    pub natives_dir: PathBuf,
    /// .minecraft/libraries
    pub libraries_root: PathBuf,
    /// .minecraft/assets
    pub assets_root: PathBuf,
    /// log4j 配置 assets/log_configs/<id>
    pub log_config_path: PathBuf,
    /// versions/<dir>/<version>.jar
    pub client_jar: PathBuf,
}

/// 启动命令需要的认证参数（由 `profile::launch_auth` 与档案解析得出）。
///
/// 刻意不派生 `Debug`/`Clone`：访问令牌、XUID、Entra 应用 ID 等不应意外出现在
/// 调试输出里；命令展示统一通过 [`redacted_display`] 生成。
pub struct LaunchAuthRef<'a> {
    /// 游戏内玩家名（`--username`）
    pub player_name: &'a str,
    /// 无符号（紧凑 32 位 hex）玩家 UUID（`--uuid`）
    pub uuid: &'a str,
    /// 访问令牌（`--accessToken` / `${auth_session}`）
    pub access_token: &'a str,
    /// `--userType`：离线 `legacy`、微软 `msa`、皮肤站 `mojang`
    pub user_type: &'a str,
    /// 微软 XUID（`--xuid`）；其它登录方式为空串
    pub xuid: &'a str,
    /// 微软 Entra 应用（客户端）ID（`--clientId`）；注意不是 XUID
    pub client_id: &'a str,
    /// 用户属性 JSON（`--userProperties`），当前固定 `{}`
    pub user_properties: &'a str,
    /// 追加到主类参数之前的 JVM 参数（authlib-injector 的 javaagent / prefetched）
    pub extra_jvm_args: Vec<String>,
}

impl LaunchAuthRef<'_> {
    /// 需要从日志与命令展示中隐藏的值（真实令牌、XUID、应用 ID 等）。
    /// 占位值（`0`、`{}`）、空串由 [`Redactor`] 自动忽略。
    fn secret_values(&self) -> Vec<String> {
        let mut values = vec![
            self.access_token.to_owned(),
            self.xuid.to_owned(),
            self.client_id.to_owned(),
            self.user_properties.to_owned(),
        ];
        // prefetched 元数据不是凭据，但体积很大且不应刷屏/被复制出错，按敏感参数处理。
        for arg in &self.extra_jvm_args {
            if let Some((_, value)) = arg.split_once("prefetched=") {
                values.push(value.to_owned());
            }
        }
        values
    }
}

pub struct LaunchContext<'a> {
    pub content: &'a deserializer::VersionContent,
    pub paths: &'a LaunchPaths,
    pub config: &'a InstanceConfig,
    pub auth: &'a LaunchAuthRef<'a>,
    /// java 可执行程序（可为绝对路径，或仅 "java"）
    pub java_bin: &'a str,
    pub launcher_name: &'a str,
    pub launcher_version: &'a str,
}

/// 生成结果：可直接 spawn 的 argv 与便于阅读/复制的完整命令
#[derive(Debug)]
pub struct LaunchCommand {
    pub argv: Vec<String>,
    pub display: String,
    /// 生成过程中的提示（缺失但非致命的文件等）
    pub warnings: Vec<String>,
}

/// 构造最终启动命令。
pub fn build_final_command(ctx: &LaunchContext<'_>) -> Result<LaunchCommand> {
    let mut warnings = Vec::new();

    let classpath = build_classpath(ctx)?;
    let missing: Vec<String> = classpath
        .iter()
        .filter(|p| !p.exists())
        .map(|p| p.display().to_string())
        .collect();
    if !missing.is_empty() {
        bail!(
            "缺少 {} 个依赖文件，请先在实例列表完成该版本的下载或重新下载：\n  - {}",
            missing.len(),
            missing.join("\n  - ")
        );
    }

    let mut tokens = HashMap::new();
    tokens.insert("classpath".to_string(), join_paths(&classpath));
    tokens.insert(
        "classpath_separator".to_string(),
        path_separator().to_string(),
    );
    tokens.insert(
        "natives_directory".to_string(),
        ctx.paths.natives_dir.display().to_string(),
    );
    tokens.insert("launcher_name".to_string(), ctx.launcher_name.to_string());
    tokens.insert(
        "launcher_version".to_string(),
        ctx.launcher_version.to_string(),
    );
    tokens.insert(
        "game_directory".to_string(),
        ctx.paths.game_dir.display().to_string(),
    );
    tokens.insert(
        "assets_root".to_string(),
        ctx.paths.assets_root.display().to_string(),
    );
    tokens.insert(
        "assets_index_name".to_string(),
        ctx.content.assets_index.id.clone(),
    );
    tokens.insert(
        "library_directory".to_string(),
        ctx.paths.libraries_root.display().to_string(),
    );
    tokens.insert(
        "client_jar".to_string(),
        ctx.paths.client_jar.display().to_string(),
    );
    tokens.insert("version_name".to_string(), ctx.content.id.clone());
    tokens.insert("version_type".to_string(), ctx.content.version_type.clone());
    insert_auth_tokens(&mut tokens, ctx.auth);
    if let (Some(w), Some(h)) = (ctx.config.width, ctx.config.height) {
        tokens.insert("resolution_width".to_string(), w.to_string());
        tokens.insert("resolution_height".to_string(), h.to_string());
    }

    let custom_resolution = ctx.config.width.is_some() && ctx.config.height.is_some();
    let features = FeatureState::with_custom_resolution(custom_resolution);

    let mut jvm = expand_arguments(&ctx.content.arguments.jvm, &tokens, &features);
    let game = expand_arguments(&ctx.content.arguments.game, &tokens, &features);

    // 用户自定义 JVM 参数（追加在版本自带参数之后，位于 -cp 之后，Java 不关心顺序）
    jvm.extend(ctx.config.jvm_args.iter().cloned());

    // log4j 配置参数：-Dlog4j.configurationFile=<path>
    let log_arg = ctx
        .content
        .logging
        .client
        .argument
        .replace("${path}", &ctx.paths.log_config_path.display().to_string());
    if !log_arg.trim().is_empty() {
        if !ctx.paths.log_config_path.exists() {
            warnings.push(format!(
                "日志配置文件不存在（{}），将跳过 -Dlog4j.configurationFile",
                ctx.paths.log_config_path.display()
            ));
        } else {
            jvm.push(log_arg);
        }
    }

    // authlib-injector（-javaagent / prefetched 系统属性）：必须位于主类参数之前
    jvm.extend(ctx.auth.extra_jvm_args.iter().cloned());

    // 组装最终命令：前缀 + java + JVM 参数 + 主类 + 游戏参数 + 后缀
    let mut argv = ctx.config.launch_command_prefix.clone();
    argv.push(ctx.java_bin.to_string());
    argv.extend(jvm);
    argv.push(ctx.content.main_class.clone());
    argv.extend(game);
    argv.extend(ctx.config.launch_command_suffix.iter().cloned());

    // 展示/复制用的命令必须脱敏：访问令牌、XUID、Entra 应用 ID、用户属性、
    // authlib-injector prefetched 元数据都不能进入日志。
    let display = redacted_display(&argv, ctx.auth);

    Ok(LaunchCommand {
        argv,
        display,
        warnings,
    })
}

/// 按登录方式写入标准 Minecraft 认证令牌占位符。
///
/// - 离线：`accessToken=0`、`userType=legacy`，`xuid`/`clientid` 留空；
/// - 微软正版：`userType=msa`、`xuid` 来自 XUID、`clientid` 来自 Entra 应用 ID；
/// - 皮肤站外置登录：`userType=mojang`（authlib-injector 会在游戏内改成 `msa`）、
///   `accessToken`/`auth_session` 均为 Yggdrasil 令牌，`xuid`/`clientid` 留空。
///
/// `clientid` 与 `auth_xuid` 在 1.21.4 的 `Main` 中是可选参数（默认空串），
/// 因此离线/皮肤站留空是安全的；旧版本 JSON 不引用它们时会忽略。
fn insert_auth_tokens(tokens: &mut HashMap<String, String>, auth: &LaunchAuthRef<'_>) {
    tokens.insert("auth_player_name".to_string(), auth.player_name.to_string());
    tokens.insert("auth_uuid".to_string(), auth.uuid.to_string());
    tokens.insert("auth_access_token".to_string(), auth.access_token.to_string());
    tokens.insert("auth_session".to_string(), auth.access_token.to_string());
    tokens.insert("clientid".to_string(), auth.client_id.to_string());
    tokens.insert("auth_xuid".to_string(), auth.xuid.to_string());
    tokens.insert("user_type".to_string(), auth.user_type.to_string());
    tokens.insert("user_properties".to_string(), auth.user_properties.to_string());
}

/// 生成可安全展示的命令字符串：敏感选项的下一个参数、`--xxx=value` 形式、
/// 以及任何拼接了已知敏感值的参数都会被遮蔽。
pub fn redacted_display(argv: &[String], auth: &LaunchAuthRef<'_>) -> String {
    let masked = mask_argv(argv, &auth.secret_values());
    shell_join(&masked)
}

/// 收集类路径：所有被 rules 放行的依赖库 + 客户端 jar
fn build_classpath(ctx: &LaunchContext<'_>) -> Result<Vec<PathBuf>> {
    let mut cp = Vec::new();
    for lib in &ctx.content.libraries {
        if !rules_allow(lib.rules.as_deref(), &features_default(), true) {
            continue;
        }
        cp.push(ctx.paths.libraries_root.join(&lib.downloads.artifact.path));
    }
    cp.push(ctx.paths.client_jar.clone());
    Ok(cp)
}

fn join_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(path_separator())
}

/// 依次解析 arguments（普通字符串或带 rules 的条目），按平台与 features 门控
fn expand_arguments(
    units: &[StringOrArgument],
    tokens: &HashMap<String, String>,
    features: &FeatureState,
) -> Vec<String> {
    let mut out = Vec::new();
    for unit in units {
        match unit {
            StringOrArgument::String(s) => {
                if !s.trim().is_empty() {
                    out.push(expand(s, tokens));
                }
            }
            StringOrArgument::Argument(arg) => {
                if !rules_allow(Some(&arg.rules), features, false) {
                    continue;
                }
                match &arg.value {
                    ArgumentValue::String(s) => {
                        if !s.trim().is_empty() {
                            out.push(expand(s, tokens));
                        }
                    }
                    ArgumentValue::Vec(vals) => {
                        for v in vals {
                            if !v.trim().is_empty() {
                                out.push(expand(v, tokens));
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

/// 令牌替换：识别 ${key}，已登记的替换为值，未登记的替换为空串（避免残留非法参数）
fn expand(template: &str, tokens: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) => {
                let key = &after[..end];
                if let Some(v) = tokens.get(key) {
                    out.push_str(v);
                }
                rest = &after[end + 1..];
            }
            None => {
                // 未闭合的 ${，按字面保留
                out.push_str("${");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// 将 argv 组装成便于展示/复制的终端命令字符串
fn shell_join(argv: &[String]) -> String {
    argv.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ")
}

fn quote(arg: &str) -> String {
    if arg.is_empty() {
        return "''".to_string();
    }
    #[cfg(windows)]
    {
        if arg.chars().any(|c| c.is_whitespace() || c == '"') {
            format!("\"{}\"", arg.replace('"', "\\\""))
        } else {
            arg.to_string()
        }
    }
    #[cfg(not(windows))]
    {
        if arg
            .chars()
            .all(|c| c.is_alphanumeric() || "-_./:=+@%^,~".contains(c))
        {
            arg.to_string()
        } else {
            format!("'{}'", arg.replace('\'', "'\\''"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::downloader::deserializer::{
        Arguments, AssetsIndex, Downloads, JavaVersion, Logging, LoggingClient, LoggingClientFile,
    };
    use std::fs;

    #[test]
    fn expand_replaces_known_and_clears_unknown() {
        let mut tokens = HashMap::new();
        tokens.insert("natives_directory".to_string(), "/n".to_string());
        tokens.insert("launcher_name".to_string(), "tmml".to_string());
        let out = expand(
            "-Djava.library.path=${natives_directory} ${launcher_name} ${unknown_token}",
            &tokens,
        );
        assert_eq!(out, "-Djava.library.path=/n tmml ");
    }

    #[test]
    fn expand_keeps_unclosed_brace_literal() {
        let tokens = HashMap::new();
        assert_eq!(expand("${oops", &tokens), "${oops");
    }

    #[cfg(not(windows))]
    #[test]
    fn shell_join_quotes_spaces_on_posix() {
        let joined = shell_join(&[
            "java".to_string(),
            "-Xmx 2G".to_string(),
            "net.minecraft".to_string(),
        ]);
        assert!(joined.starts_with("java "));
        assert!(joined.contains("'-Xmx 2G'"));
    }

    /// `shell_join` 在 POSIX 上会给含 `*` 的脱敏占位符加引号，测试时统一去掉引号再比对。
    fn unquote_display(display: &str) -> String {
        display
            .chars()
            .filter(|c| *c != '\'' && *c != '"')
            .collect()
    }

    fn tokens_for(auth: &LaunchAuthRef<'_>) -> HashMap<String, String> {
        let mut tokens = HashMap::new();
        insert_auth_tokens(&mut tokens, auth);
        tokens
    }

    fn empty_auth<'a>(user_type: &'a str) -> LaunchAuthRef<'a> {
        LaunchAuthRef {
            player_name: "Steve",
            uuid: "b50ad385829d3141a2167e7d7539ba7f",
            access_token: "0",
            user_type,
            xuid: "",
            client_id: "",
            user_properties: "{}",
            extra_jvm_args: Vec::new(),
        }
    }

    #[test]
    fn offline_tokens_use_legacy_and_zero_token() {
        let auth = empty_auth("legacy");
        let tokens = tokens_for(&auth);
        assert_eq!(tokens["auth_player_name"], "Steve");
        assert_eq!(tokens["auth_uuid"], "b50ad385829d3141a2167e7d7539ba7f");
        assert_eq!(tokens["auth_access_token"], "0");
        assert_eq!(tokens["auth_session"], "0");
        assert_eq!(tokens["user_type"], "legacy");
        assert_eq!(tokens["user_properties"], "{}");
        assert_eq!(tokens["auth_xuid"], "");
        assert_eq!(tokens["clientid"], "");
    }

    #[test]
    fn microsoft_tokens_keep_xuid_and_entra_client_id_distinct() {
        let auth = LaunchAuthRef {
            player_name: "Alex",
            uuid: "8f3d5c0a1b2e4f6789abcdef01234567",
            access_token: "microsoft-access-token-xyz",
            user_type: "msa",
            xuid: "2535412345678901",
            client_id: "67882ea7-e6bf-478a-801b-eba00e704672",
            user_properties: "{}",
            extra_jvm_args: Vec::new(),
        };
        let tokens = tokens_for(&auth);
        assert_eq!(tokens["user_type"], "msa");
        assert_eq!(tokens["auth_access_token"], "microsoft-access-token-xyz");
        assert_eq!(tokens["auth_uuid"], "8f3d5c0a1b2e4f6789abcdef01234567");
        assert_eq!(tokens["auth_xuid"], "2535412345678901");
        assert_eq!(tokens["clientid"], "67882ea7-e6bf-478a-801b-eba00e704672");
        assert_ne!(tokens["auth_xuid"], tokens["clientid"]);
    }

    #[test]
    fn yggdrasil_tokens_use_mojang_user_type_and_session_alias() {
        let auth = LaunchAuthRef {
            player_name: "YggPlayer",
            uuid: "0123456789abcdef0123456789abcdef",
            access_token: "ygg-access-token-abc",
            user_type: "mojang",
            xuid: "",
            client_id: "",
            user_properties: "{}",
            extra_jvm_args: vec![
                "-javaagent:/cache/authlib-injector-1.2.8.jar=https://skin.example/api/yggdrasil/"
                    .to_string(),
                "-Dauthlibinjector.yggdrasil.prefetched=eyJtZXRhIjp7fX0=".to_string(),
            ],
        };
        let tokens = tokens_for(&auth);
        assert_eq!(tokens["user_type"], "mojang");
        assert_eq!(tokens["auth_access_token"], "ygg-access-token-abc");
        assert_eq!(tokens["auth_session"], "ygg-access-token-abc");
        assert_eq!(tokens["auth_xuid"], "");
        assert_eq!(tokens["clientid"], "");
        assert_eq!(tokens["auth_player_name"], "YggPlayer");
    }

    #[test]
    fn redacted_display_masks_tokens_xuid_client_id_and_prefetched() {
        let token = "eyJhbGciOiJSUzI1NiJ9.payload.signature";
        let xuid = "2535412345678901";
        let client_id = "67882ea7-e6bf-478a-801b-eba00e704672";
        let prefetched = "eyJtZXRhIjp7InNlcnZlck5hbWUiOiJEZW1vIn19";
        let auth = LaunchAuthRef {
            player_name: "Alex",
            uuid: "8f3d5c0a1b2e4f6789abcdef01234567",
            access_token: token,
            user_type: "msa",
            xuid,
            client_id,
            user_properties: "{}",
            extra_jvm_args: vec![
                "-javaagent:/cache/authlib-injector-1.2.8.jar=https://skin.example/api/yggdrasil/"
                    .to_string(),
                format!("-Dauthlibinjector.yggdrasil.prefetched={prefetched}"),
            ],
        };
        let argv: Vec<String> = vec![
            "java".into(),
            "-javaagent:/cache/authlib-injector-1.2.8.jar=https://skin.example/api/yggdrasil/"
                .into(),
            format!("-Dauthlibinjector.yggdrasil.prefetched={prefetched}"),
            format!("-Dcustom.embedded={token}"),
            "net.minecraft.client.main.Main".into(),
            "--username".into(),
            "Alex".into(),
            "--accessToken".into(),
            token.into(),
            "--xuid".into(),
            xuid.into(),
            "--clientId".into(),
            client_id.into(),
            "--userProperties".into(),
            "{}".into(),
            "--userType".into(),
            "msa".into(),
            format!("--accessToken={token}"),
        ];
        let display = redacted_display(&argv, &auth);
        let plain = unquote_display(&display);
        assert!(!display.contains(token), "{display}");
        assert!(!display.contains(xuid), "{display}");
        assert!(!display.contains(client_id), "{display}");
        assert!(!display.contains(prefetched), "{display}");
        assert!(plain.contains("--accessToken ***"), "{display}");
        assert!(plain.contains("--xuid ***"), "{display}");
        assert!(plain.contains("--clientId ***"), "{display}");
        assert!(plain.contains("--userProperties ***"), "{display}");
        assert!(plain.contains("--userType msa"), "{display}");
        assert!(
            display.contains("-javaagent:/cache/authlib-injector-1.2.8.jar=https://skin.example/api/yggdrasil/"),
            "合法 HTTPS javaagent 端点可保留用于排障：{display}"
        );
        // 拼接进普通参数的令牌同样被按值替换
        assert!(!display.contains("custom.embedded=eyJ"), "{display}");
    }

    #[test]
    fn redacted_display_masks_offline_placeholder_token() {
        let auth = empty_auth("legacy");
        let argv: Vec<String> = vec![
            "java".into(),
            "Main".into(),
            "--accessToken".into(),
            "0".into(),
            "--userType".into(),
            "legacy".into(),
        ];
        let display = redacted_display(&argv, &auth);
        let plain = unquote_display(&display);
        assert!(plain.contains("--accessToken ***"), "{display}");
        assert!(!plain.contains("--accessToken 0"), "{display}");
        assert!(plain.contains("--userType legacy"), "{display}");
    }

    fn sample_content() -> crate::downloader::deserializer::VersionContent {
        use crate::downloader::deserializer::VersionContent;
        VersionContent {
            arguments: Arguments {
                game: vec![
                    StringOrArgument::String("--username".into()),
                    StringOrArgument::String("${auth_player_name}".into()),
                    StringOrArgument::String("--version".into()),
                    StringOrArgument::String("${version_name}".into()),
                    StringOrArgument::String("--uuid".into()),
                    StringOrArgument::String("${auth_uuid}".into()),
                    StringOrArgument::String("--accessToken".into()),
                    StringOrArgument::String("${auth_access_token}".into()),
                    StringOrArgument::String("--clientId".into()),
                    StringOrArgument::String("${clientid}".into()),
                    StringOrArgument::String("--xuid".into()),
                    StringOrArgument::String("${auth_xuid}".into()),
                    StringOrArgument::String("--userType".into()),
                    StringOrArgument::String("${user_type}".into()),
                    StringOrArgument::String("--userProperties".into()),
                    StringOrArgument::String("${user_properties}".into()),
                ],
                jvm: vec![
                    StringOrArgument::String("-Xmx1G".into()),
                    StringOrArgument::String("-cp".into()),
                    StringOrArgument::String("${classpath}".into()),
                ],
            },
            assets_index: AssetsIndex {
                id: "17".into(),
                sha1: String::new(),
                size: 0,
                total_size: 0,
                url: String::new(),
            },
            assets: "17".into(),
            compliance_level: 0,
            downloads: Downloads {
                client: None,
                client_mappings: None,
                server: None,
                server_mappings: None,
            },
            id: "1.21.4".into(),
            java_version: JavaVersion {
                component: "java-runtime-delta".into(),
                major_version: 21,
            },
            libraries: Vec::new(),
            logging: Logging {
                client: LoggingClient {
                    argument: "-Dlog4j.configurationFile=${path}".into(),
                    file: LoggingClientFile {
                        id: "client-1.12.xml".into(),
                        sha1: String::new(),
                        size: 0,
                        url: String::new(),
                    },
                    file_type: "log4j2-xml".into(),
                },
            },
            main_class: "net.minecraft.client.main.Main".into(),
            minimum_launcher_version: 21,
            release_time: String::new(),
            time: String::new(),
            version_type: "release".into(),
        }
    }

    fn sample_paths(root: &std::path::Path) -> LaunchPaths {
        let game_dir = root.join("game");
        let natives_dir = game_dir.join("natives");
        let libraries_root = root.join("libraries");
        let assets_root = root.join("assets");
        fs::create_dir_all(&natives_dir).unwrap();
        fs::create_dir_all(&libraries_root).unwrap();
        fs::create_dir_all(&assets_root).unwrap();
        let client_jar = game_dir.join("1.21.4.jar");
        fs::write(&client_jar, b"fake-client").unwrap();
        LaunchPaths {
            game_dir,
            natives_dir,
            libraries_root,
            assets_root: assets_root.clone(),
            log_config_path: assets_root.join("log_configs").join("client-1.12.xml"),
            client_jar,
        }
    }

    fn arg_value<'a>(argv: &'a [String], flag: &str) -> Option<&'a str> {
        argv.windows(2)
            .find(|pair| pair[0] == flag)
            .map(|pair| pair[1].as_str())
    }

    #[test]
    fn builds_full_command_with_microsoft_parameters() {
        let temp = tempfile::tempdir().unwrap();
        let content = sample_content();
        let paths = sample_paths(temp.path());
        let config = InstanceConfig::default();
        let token = "mc-access-token-1234567890";
        let xuid = "2535412345678901";
        let client_id = "67882ea7-e6bf-478a-801b-eba00e704672";
        let auth = LaunchAuthRef {
            player_name: "Alex",
            uuid: "8f3d5c0a1b2e4f6789abcdef01234567",
            access_token: token,
            user_type: "msa",
            xuid,
            client_id,
            user_properties: "{}",
            extra_jvm_args: Vec::new(),
        };
        let ctx = LaunchContext {
            content: &content,
            paths: &paths,
            config: &config,
            auth: &auth,
            java_bin: "java",
            launcher_name: "tmml",
            launcher_version: "0.1.0",
        };
        let command = build_final_command(&ctx).expect("命令应生成成功");
        assert_eq!(arg_value(&command.argv, "--userType"), Some("msa"));
        assert_eq!(arg_value(&command.argv, "--accessToken"), Some(token));
        assert_eq!(arg_value(&command.argv, "--uuid"), Some("8f3d5c0a1b2e4f6789abcdef01234567"));
        assert_eq!(arg_value(&command.argv, "--username"), Some("Alex"));
        assert_eq!(arg_value(&command.argv, "--xuid"), Some(xuid));
        assert_eq!(arg_value(&command.argv, "--clientId"), Some(client_id));
        assert_eq!(arg_value(&command.argv, "--userProperties"), Some("{}"));
        assert!(!command.display.contains(token), "{}", command.display);
        assert!(!command.display.contains(xuid), "{}", command.display);
        assert!(!command.display.contains(client_id), "{}", command.display);
        assert!(unquote_display(&command.display).contains("--accessToken ***"), "{}", command.display);
        // 主类位于 JVM 参数之后、游戏参数之前
        let main_pos = command
            .argv
            .iter()
            .position(|a| a == "net.minecraft.client.main.Main")
            .unwrap();
        let cp_pos = command.argv.iter().position(|a| a == "-cp").unwrap();
        assert!(cp_pos < main_pos);
    }

    #[test]
    fn builds_full_command_with_yggdrasil_injector_before_main_class() {
        let temp = tempfile::tempdir().unwrap();
        let content = sample_content();
        let paths = sample_paths(temp.path());
        let config = InstanceConfig::default();
        let token = "ygg-access-token-abcdef";
        let prefetched = "eyJtZXRhIjp7InNlcnZlck5hbWUiOiJEZW1vIn19";
        let agent = "-javaagent:/cache/authlib-injector-1.2.8.jar=https://skin.example/api/yggdrasil/";
        let prefetched_arg = format!("-Dauthlibinjector.yggdrasil.prefetched={prefetched}");
        let auth = LaunchAuthRef {
            player_name: "YggPlayer",
            uuid: "0123456789abcdef0123456789abcdef",
            access_token: token,
            user_type: "mojang",
            xuid: "",
            client_id: "",
            user_properties: "{}",
            extra_jvm_args: vec![agent.to_string(), prefetched_arg.clone()],
        };
        let ctx = LaunchContext {
            content: &content,
            paths: &paths,
            config: &config,
            auth: &auth,
            java_bin: "java",
            launcher_name: "tmml",
            launcher_version: "0.1.0",
        };
        let command = build_final_command(&ctx).expect("命令应生成成功");
        let main_pos = command
            .argv
            .iter()
            .position(|a| a == "net.minecraft.client.main.Main")
            .unwrap();
        let agent_pos = command.argv.iter().position(|a| a == agent).unwrap();
        let prefetch_pos = command.argv.iter().position(|a| a == &prefetched_arg).unwrap();
        assert!(agent_pos < main_pos, "javaagent 必须在主类之前");
        assert!(prefetch_pos < main_pos, "prefetched 必须在主类之前");
        assert_eq!(arg_value(&command.argv, "--userType"), Some("mojang"));
        assert_eq!(arg_value(&command.argv, "--accessToken"), Some(token));
        assert_eq!(arg_value(&command.argv, "--uuid"), Some("0123456789abcdef0123456789abcdef"));
        assert_eq!(arg_value(&command.argv, "--clientId"), Some(""));
        assert_eq!(arg_value(&command.argv, "--xuid"), Some(""));
        assert!(!command.display.contains(token), "{}", command.display);
        assert!(!command.display.contains(prefetched), "{}", command.display);
        let plain = unquote_display(&command.display);
        assert!(plain.contains("-Dauthlibinjector.yggdrasil.prefetched=***"), "{}", command.display);
        assert!(plain.contains("--accessToken ***"), "{}", command.display);
    }

    #[test]
    fn builds_full_command_with_offline_parameters() {
        let temp = tempfile::tempdir().unwrap();
        let content = sample_content();
        let paths = sample_paths(temp.path());
        let config = InstanceConfig::default();
        let auth = empty_auth("legacy");
        let ctx = LaunchContext {
            content: &content,
            paths: &paths,
            config: &config,
            auth: &auth,
            java_bin: "java",
            launcher_name: "tmml",
            launcher_version: "0.1.0",
        };
        let command = build_final_command(&ctx).expect("命令应生成成功");
        assert_eq!(arg_value(&command.argv, "--userType"), Some("legacy"));
        assert_eq!(arg_value(&command.argv, "--accessToken"), Some("0"));
        assert_eq!(arg_value(&command.argv, "--uuid"), Some("b50ad385829d3141a2167e7d7539ba7f"));
        assert_eq!(arg_value(&command.argv, "--xuid"), Some(""));
        assert_eq!(arg_value(&command.argv, "--clientId"), Some(""));
        assert!(!command.argv.iter().any(|a| a.starts_with("-javaagent:")));
        assert!(unquote_display(&command.display).contains("--accessToken ***"), "{}", command.display);
    }
}
