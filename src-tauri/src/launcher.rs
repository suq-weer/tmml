//! Minecraft 实例启动会话（守护进程）。
//!
//! `launch_minecraft` 校验实例后立即返回 sessionId，真正的启动流程放到独立 OS 线程：
//! 预检 Java → 解压 natives（日志写入 Island）→ 生成最终命令并打印 → 在 PTY 中拉起
//! Minecraft → 把真实终端输出（保留颜色/转义）经有界、限速的批量转发为
//! `mc-session-log-batch` 事件；系统日志仍逐条发送 `mc-session-log`。进程退出前会
//! 冲刷最后一批游戏日志，再发出 `mc-session-state`（exited/error）。前端据此把 Island
//! 置为「已停止」。

pub mod command;
pub mod authlib;
mod crash;
pub mod log_batch;
pub mod logfmt;
pub mod natives;
pub mod redact;

use std::{
    collections::{HashMap, VecDeque},
    io::Read,
    panic::{self, AssertUnwindSafe},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, LazyLock, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{bail, Context, Result};
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, PtySize};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::{
    appfile::dirs,
    auth_yggdrasil,
    config::MainConfig,
    downloader::deserializer::VersionContent,
    instance::{self, InstanceConfig},
    java,
    profile::{self, AuthType, GameProfile, LaunchAuth},
    runtime,
};

use self::{
    command::{build_final_command, LaunchAuthRef, LaunchCommand, LaunchContext, LaunchPaths},
    log_batch::{GameLogPublisher, GameLogQueue, SessionLogBatchPayload},
    natives::{extract_natives, resolve_native_tasks},
    redact::Redactor,
};

pub const SESSION_STATE_EVENT: &str = "mc-session-state";
pub const SESSION_LOG_EVENT: &str = "mc-session-log";
/// 游戏日志批量事件：`{sessionId, lines: string[], dropped: number}`。
pub const SESSION_LOG_BATCH_EVENT: &str = "mc-session-log-batch";

pub const LAUNCHER_NAME: &str = "tmml";

// | 事件载荷 |

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatePayload {
    pub session_id: u64,
    /// launching | running | exited | error
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_reason: Option<ExitReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnosis: Option<crash::CrashDiagnosis>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum ExitReason {
    Normal,
    Stopped,
    Crashed,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionLogPayload {
    pub session_id: u64,
    /// 原始文本（可能包含 ANSI 转义，前端负责渲染）
    pub text: String,
    /// system | game
    pub kind: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct LaunchReply {
    pub session_id: u64,
}

fn emit_state(
    app: &AppHandle,
    session_id: u64,
    status: &str,
    pid: Option<u32>,
    exit_code: Option<i32>,
    message: Option<String>,
) {
    let payload = SessionStatePayload {
        session_id,
        status: status.to_string(),
        pid,
        exit_code,
        exit_reason: None,
        diagnosis: None,
        message,
    };
    publish_state(app, payload);
}

fn publish_state(app: &AppHandle, payload: SessionStatePayload) {
    if let Err(e) = app.emit(SESSION_STATE_EVENT, &payload) {
        tracing::warn!("发送会话状态事件失败: {}", e);
    }
}

fn emit_log(app: &AppHandle, session_id: u64, text: String, kind: &str) {
    let payload = SessionLogPayload {
        session_id,
        text,
        kind: kind.to_string(),
    };
    if let Err(e) = app.emit(SESSION_LOG_EVENT, &payload) {
        tracing::warn!("发送会话日志事件失败: {}", e);
    }
}

// | 会话注册表 |

struct SessionHandle {
    instance_id: String,
    cancel: Arc<AtomicBool>,
    pid: Option<u32>,
    reaped: bool,
    killer: Arc<Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>>,
}

static SESSIONS: LazyLock<Mutex<HashMap<u64, SessionHandle>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

pub fn has_active_instance(instance_id: &str) -> bool {
    SESSIONS
        .lock()
        .map(|reg| reg.values().any(|s| s.instance_id == instance_id))
        .unwrap_or(true)
}

pub(crate) fn running_pid(session_id: u64) -> Option<u32> {
    SESSIONS.lock().ok()?.get(&session_id)?.pid
}

fn drop_session(session_id: u64) {
    if let Ok(mut reg) = SESSIONS.lock() {
        reg.remove(&session_id);
    }
}

/// 应用退出时的兜底：终止所有仍存活的会话，避免 Minecraft 变孤儿进程
pub fn kill_all_sessions() {
    let reg = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    for handle in reg.values() {
        handle.cancel.store(true, Ordering::Relaxed);
        if let Ok(mut killer) = handle.killer.lock() {
            if let Some(k) = killer.as_mut() {
                let _ = k.kill();
            }
        }
    }
}

// | 启动参数 |

struct SessionBundle {
    session_id: u64,
    cancel: Arc<AtomicBool>,
    instance_name: String,
    content: VersionContent,
    dir_name: String,
    config: InstanceConfig,
    profile: GameProfile,
    java_bin: String,
    /// 是否启用 Java 兼容性检查（来自全局配置）
    java_check: bool,
    game_dir: PathBuf,
    natives_dir: PathBuf,
    libraries_root: PathBuf,
    assets_root: PathBuf,
    log_config_path: PathBuf,
    client_jar: PathBuf,
}

// | tauri 命令 |

/// 启动指定实例：快速校验后立即返回 sessionId，后台线程推进后续流程
/// `instance_id` 为实例标识（＝实例目录名），同一版本的不同实例互不影响
#[tauri::command]
pub async fn launch_minecraft(app: AppHandle, instance_id: String) -> Result<LaunchReply, String> {
    let info = instance::get(&instance_id)
        .map_err(|e| format!("读取实例失败: {}", e))?
        .ok_or_else(|| format!("实例 {} 不存在，请先在实例列表完成下载", instance_id))?;

    let dir_name = dir_name_of(&info);
    if dir_name.is_empty() {
        return Err("实例目录名无效".to_string());
    }
    let version_id = info.version_id.clone();

    let dot_minecraft =
        dirs::dot_minecraft().map_err(|e| format!("定位 .minecraft 失败: {}", e))?;
    let game_dir = dot_minecraft.join("versions").join(&dir_name);
    let client_jar = game_dir.join(format!("{}.jar", version_id));
    if !client_jar.exists() {
        return Err(format!(
            "缺少客户端 {}.jar，请先完成该实例的下载",
            version_id
        ));
    }

    let json_path = game_dir.join(format!("{}.json", version_id));
    let raw = std::fs::read(&json_path)
        .map_err(|_| format!("缺少版本描述文件 <version>.json，请重新下载该实例"))?;
    let content: VersionContent =
        serde_json::from_slice(&raw).map_err(|e| format!("解析 <version>.json 失败: {}", e))?;

    let profile = profile::get_current().await.ok_or_else(|| {
        "尚未选择游戏档案，请先在「游戏档案管理」创建并选择一个游戏档案".to_string()
    })?;

    let config = info.config.clone();
    let java_bin = config
        .java_path
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "java".to_string());
    let java_check = MainConfig::get().await.java_compatibility_check;

    let natives_dir = game_dir.join("natives");
    let libraries_root = dot_minecraft.join("libraries");
    let assets_root = dot_minecraft.join("assets");
    let log_config_path = assets_root
        .join("log_configs")
        .join(&content.logging.client.file.id);

    let _guard = instance::LIFECYCLE_LOCK.lock().map_err(|e| e.to_string())?;
    // 预检期间有异步读取；删除可能已完成，注册会话前重新确认实例还在。
    if instance::get(&instance_id)
        .map_err(|e| e.to_string())?
        .is_none()
        || !client_jar.exists()
    {
        return Err("实例已被删除，请刷新实例列表".to_string());
    }
    let session_id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut reg = SESSIONS
            .lock()
            .map_err(|e| format!("会话表锁被污染: {}", e))?;
        if reg.values().any(|session| session.instance_id == instance_id) {
            return Err("此实例已有启动会话，请稍候再试".to_string());
        }
        reg.insert(
            session_id,
            SessionHandle {
                instance_id: instance_id.clone(),
                cancel: cancel.clone(),
                pid: None,
                reaped: false,
                killer: Arc::new(Mutex::new(None)),
            },
        );
    }

    let bundle = SessionBundle {
        session_id,
        cancel,
        instance_name: info.name.clone(),
        content,
        dir_name,
        config,
        profile,
        java_bin,
        java_check,
        game_dir,
        natives_dir,
        libraries_root,
        assets_root,
        log_config_path,
        client_jar,
    };

    if let Err(e) = thread::Builder::new()
        .name(format!("mc-session-{}", session_id))
        .spawn(move || run_session(app, bundle))
    {
        drop_session(session_id);
        return Err(format!("创建启动线程失败: {}", e));
    }

    tracing::info!(session_id, version_id, "已创建 Minecraft 启动会话");
    Ok(LaunchReply { session_id })
}

/// 终止指定会话（置取消位 + 杀掉进程），会话会在退出事件中把状态置为「已停止」
#[tauri::command]
pub fn stop_minecraft_session(session_id: u64) -> Result<(), String> {
    let reg = SESSIONS
        .lock()
        .map_err(|e| format!("会话表锁被污染: {}", e))?;
    if let Some(handle) = reg.get(&session_id).filter(|s| !s.reaped) {
        let mut killer = handle.killer.lock().map_err(|_| "无法访问进程终止句柄")?;
        if let Some(k) = killer.as_mut() {
            k.kill().map_err(|e| format!("终止 Minecraft 失败: {e}"))?;
        }
        handle.cancel.store(true, Ordering::Relaxed);
    }
    Ok(())
}

fn dir_name_of(info: &instance::InstanceInfo) -> String {
    info.path
        .strip_prefix("versions/")
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty() && !s.contains('/') && !s.contains('\\'))
        .unwrap_or_else(|| info.version_id.clone())
}

// | 启动认证 |

/// 准备好的启动认证参数。不派生 `Debug`：访问令牌、XUID、应用 ID 只用于构造命令，
/// 展示与日志一律经过 [`Redactor`] 脱敏。
struct PreparedAuth {
    player_name: String,
    /// 无符号紧凑 32 位 hex（`Uuid::simple()`），供 `--uuid` 使用
    uuid: String,
    access_token: String,
    /// `legacy`（离线）/ `msa`（微软正版）/ `mojang`（皮肤站，authlib-injector 会改成 msa）
    user_type: &'static str,
    xuid: String,
    /// 微软 Entra 应用（客户端）ID，与 XUID 不是同一个值
    client_id: String,
    user_properties: &'static str,
    kind: &'static str,
    /// 皮肤站：`-javaagent:<jar>=<api root>`、`-Dauthlibinjector.yggdrasil.prefetched=<b64>`
    extra_jvm_args: Vec<String>,
    /// 皮肤站 API Root（已校验 HTTPS、无 userinfo/query/fragment），其它登录方式为 None
    ygg_api_url: Option<String>,
    /// 需要从所有输出中脱敏的值
    sensitive_values: Vec<String>,
    /// 离线档案启用了仅在启动器展示的自定义皮肤
    offline_custom_skin: bool,
    /// 本次启动已配置并通过校验的 authlib-injector
    injector_ready: bool,
}

/// 日志里的系统消息统一走这里，保证任何一条输出都先脱敏。
fn log_system(app: &AppHandle, sid: u64, redactor: &Redactor, text: impl Into<String>) {
    emit_log(app, sid, redactor.redact(&text.into()), "system");
}

fn require_credential(raw: String, message: &'static str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("{message}");
    }
    if trimmed.chars().any(char::is_control) {
        bail!("登录凭证包含非法字符，请重新登录");
    }
    Ok(trimmed.to_owned())
}

fn normalized_player_uuid(raw: &str) -> Result<String> {
    let parsed = uuid::Uuid::parse_str(raw.trim())
        .context("游戏档案的玩家 UUID 无效，请重新创建或登录该档案")?;
    Ok(parsed.simple().to_string())
}

fn normalized_player_name(profile: &GameProfile) -> Result<String> {
    let primary = profile.name.trim();
    let name = if primary.is_empty() {
        profile.username.as_deref().unwrap_or("").trim()
    } else {
        primary
    };
    if name.is_empty() {
        bail!("游戏档案缺少玩家名，请重新创建或登录该档案");
    }
    if name.chars().any(char::is_control) {
        bail!("游戏档案的玩家名包含非法字符");
    }
    Ok(name.to_owned())
}

/// 根据档案与 `profile::launch_auth` 的结果生成标准启动参数。
///
/// 注意：这里不访问网络，便于单元测试覆盖三种登录方式的参数；皮肤站所需的
/// authlib-injector 与元数据预获取在 [`prepare_launch_auth`] 中完成。
fn build_auth_core(profile: &GameProfile, launch: LaunchAuth) -> Result<PreparedAuth> {
    let player_name = normalized_player_name(profile)?;
    let uuid = normalized_player_uuid(&profile.uuid)?;
    let mut sensitive_values: Vec<String> = Vec::new();

    let (access_token, user_type, xuid, client_id, ygg_api_url, kind) = match &profile.auth_type {
        AuthType::Offline => {
            // 离线启动固定使用占位令牌 "0"、userType legacy，不携带 XUID / 应用 ID。
            ("0".to_string(), "legacy", String::new(), String::new(), None, "离线")
        }
        AuthType::Microsoft => {
            let token =
                require_credential(launch.access_token, "微软登录未返回访问令牌，请重新登录")?;
            // Minecraft accepts an empty XUID; the Minecraft XSTS relying party can omit xid.
            let xuid = launch.xuid.unwrap_or_default();
            let client_id = require_credential(
                launch.client_id.unwrap_or_default(),
                "微软登录未返回应用 ID，请重新登录",
            )?;
            sensitive_values.push(token.clone());
            sensitive_values.push(xuid.clone());
            sensitive_values.push(client_id.clone());
            (token, "msa", xuid, client_id, None, "微软正版")
        }
        AuthType::AuthlibInjector => {
            let token =
                require_credential(launch.access_token, "皮肤站登录未返回访问令牌，请重新登录")?;
            let api_url = authlib::validate_ygg_api_url(launch.ygg_api_url.as_deref().unwrap_or(""))?;
            sensitive_values.push(token.clone());
            (token, "mojang", String::new(), String::new(), Some(api_url), "皮肤站外置登录")
        }
    };

    Ok(PreparedAuth {
        player_name,
        uuid,
        access_token,
        user_type,
        xuid,
        client_id,
        user_properties: "{}",
        kind,
        extra_jvm_args: Vec::new(),
        ygg_api_url,
        sensitive_values,
        offline_custom_skin: profile.auth_type == AuthType::Offline && profile.custom_skin,
        injector_ready: false,
    })
}

/// 校验凭证并准备启动所需的全部认证材料：
/// - 离线/微软：只做令牌校验与标准化；
/// - 皮肤站：校验 API Root、确保 authlib-injector 固定构件通过完整性校验并缓存、
///   预获取皮肤站元数据并校验后生成 `-javaagent` 与 `-D...prefetched` 参数。
async fn prepare_launch_auth(profile: &GameProfile) -> Result<PreparedAuth> {
    let launch = profile::launch_auth(profile)
        .await
        .context("获取登录凭证失败")?;
    let mut auth = build_auth_core(profile, launch)?;

    if profile.auth_type == AuthType::AuthlibInjector {
        let api_url = auth
            .ygg_api_url
            .clone()
            .context("皮肤站档案缺少验证服务器地址，请重新登录")?;
        let jar = authlib::ensure_available()
            .await
            .context("准备 authlib-injector 失败")?;
        let prefetched = auth_yggdrasil::prefetch_metadata(&api_url)
            .await
            .context("获取皮肤站元数据失败，请确认皮肤站可访问后重试")?;
        authlib::validate_prefetched_metadata(&prefetched)
            .context("皮肤站元数据校验失败")?;
        let agent = authlib::javaagent_arg(&jar, &api_url)?;
        auth.extra_jvm_args = vec![
            agent,
            format!("-Dauthlibinjector.yggdrasil.prefetched={prefetched}"),
        ];
        // prefetched 不是凭据，但不应该原样出现在日志里（体积大且可能被误复制）。
        auth.sensitive_values.push(prefetched);
        auth.injector_ready = true;
    }

    Ok(auth)
}

// | 会话主流程 |

fn run_session(app: AppHandle, bundle: SessionBundle) {
    let session_id = bundle.session_id;
    let result = panic::catch_unwind(AssertUnwindSafe(|| run_session_inner(&app, &bundle)));
    if result.is_err() {
        tracing::error!(session_id, "启动会话线程发生 panic");
        emit_state(
            &app,
            session_id,
            "error",
            None,
            None,
            Some("启动守护线程异常终止".to_string()),
        );
    }
    drop_session(session_id);
}

fn run_session_inner(app: &AppHandle, b: &SessionBundle) {
    let sid = b.session_id;
    let started = Instant::now();
    let initial_redactor = Redactor::default();

    emit_state(app, sid, "launching", None, None, None);
    log_system(
        app,
        sid,
        &initial_redactor,
        format!("[启动] {} · {}", b.instance_name, b.content.id),
    );
    log_system(
        app,
        sid,
        &initial_redactor,
        format!("[目录] {}", b.game_dir.display()),
    );

    if b.cancel.load(Ordering::Relaxed) {
        log_system(app, sid, &initial_redactor, "[系统] 启动已取消");
        emit_state(
            app,
            sid,
            "exited",
            None,
            None,
            Some("已停止（启动被取消）".to_string()),
        );
        return;
    }

    // 1. Java 预检
    let java_started = Instant::now();
    if let Err(e) =
        preflight_java(app, b, &mut |text| log_system(app, sid, &initial_redactor, text))
    {
        log_system(app, sid, &initial_redactor, format!("[错误] {}", e));
        emit_state(app, sid, "error", None, None, Some(e));
        return;
    }

    // 2. natives 定位与解压（日志写入 Island）
    let natives_started = Instant::now();
    let java_ms = natives_started.duration_since(java_started).as_millis();
    let tasks = resolve_native_tasks(&b.content, &b.libraries_root);
    if !tasks.is_empty() {
        if b.natives_dir.exists() {
            log_system(
                app,
                sid,
                &initial_redactor,
                format!("[原生库] 已就绪：{}", b.natives_dir.display()),
            );
        } else {
            let missing: Vec<String> = tasks
                .iter()
                .filter(|t| !t.jar_path.exists())
                .map(|t| t.source.clone())
                .collect();
            if !missing.is_empty() {
                let msg = format!(
                    "缺少 {} 个原生依赖 jar（可能是在架构选择修复前下载的），请重新下载该实例后再启动：\n  - {}",
                    missing.len(),
                    missing.join("\n  - ")
                );
                log_system(app, sid, &initial_redactor, format!("[错误] {}", msg));
                emit_state(app, sid, "error", None, None, Some(msg));
                return;
            }
            log_system(
                app,
                sid,
                &initial_redactor,
                format!(
                    "[原生库] 共 {} 个依赖待解压 → {}",
                    tasks.len(),
                    b.natives_dir.display()
                ),
            );
            match extract_natives(&tasks, &b.natives_dir) {
                Ok((_, lines)) => {
                    for line in lines {
                        log_system(app, sid, &initial_redactor, line);
                    }
                }
                Err(e) => {
                    let msg = format!("解压原生依赖失败: {}", e);
                    log_system(app, sid, &initial_redactor, format!("[错误] {}", msg));
                    emit_state(app, sid, "error", None, None, Some(msg));
                    return;
                }
            }
        }
    } else {
        log_system(
            app,
            sid,
            &initial_redactor,
            "[原生库] 该版本没有需要解压的原生依赖",
        );
    }

    if b.cancel.load(Ordering::Relaxed) {
        log_system(app, sid, &initial_redactor, "[系统] 启动已取消");
        emit_state(
            app,
            sid,
            "exited",
            None,
            None,
            Some("已停止（启动被取消）".to_string()),
        );
        return;
    }

    // 3. 登录认证：刷新/确认凭证；皮肤站额外准备 authlib-injector 与元数据预获取
    let auth_started = Instant::now();
    let natives_ms = auth_started.duration_since(natives_started).as_millis();
    log_system(
        app,
        sid,
        &initial_redactor,
        "[认证] 正在校验登录状态并准备启动参数…",
    );
    let auth = match tauri::async_runtime::block_on(prepare_launch_auth(&b.profile)) {
        Ok(auth) => auth,
        Err(e) => {
            let msg = format!("[错误] 准备启动认证失败：{:#}", e);
            let msg = initial_redactor.redact(&msg);
            log_system(app, sid, &initial_redactor, msg.clone());
            emit_state(app, sid, "error", None, None, Some(msg));
            return;
        }
    };
    let auth_ms = auth_started.elapsed().as_millis();
    // 从这里开始的所有输出（系统日志、游戏输出、错误/退出状态）都要按已知敏感值脱敏。
    let redactor = Redactor::new(&auth.sensitive_values);
    log_system(
        app,
        sid,
        &redactor,
        format!(
            "[认证] {} · 玩家 {} · UUID {}",
            auth.kind, auth.player_name, auth.uuid
        ),
    );
    if auth.offline_custom_skin {
        log_system(
            app,
            sid,
            &redactor,
            "[提示] 该离线档案的自定义皮肤仅在启动器内展示；原版 Minecraft 不会读取本地皮肤文件，游戏内将显示默认皮肤。",
        );
    }
    if auth.injector_ready {
        log_system(
            app,
            sid,
            &redactor,
            format!(
                "[认证注入] authlib-injector {} 已通过完整性校验并配置 javaagent；皮肤站元数据已预获取。",
                authlib::AUTHLIB_VERSION
            ),
        );
    }

    if b.cancel.load(Ordering::Relaxed) {
        log_system(app, sid, &redactor, "[系统] 启动已取消");
        emit_state(
            app,
            sid,
            "exited",
            None,
            None,
            Some("已停止（启动被取消）".to_string()),
        );
        return;
    }

    // 4. 生成最终启动命令
    let command_started = Instant::now();
    let paths = LaunchPaths {
        game_dir: b.game_dir.clone(),
        natives_dir: b.natives_dir.clone(),
        libraries_root: b.libraries_root.clone(),
        assets_root: b.assets_root.clone(),
        log_config_path: b.log_config_path.clone(),
        client_jar: b.client_jar.clone(),
    };
    let auth_ref = LaunchAuthRef {
        player_name: &auth.player_name,
        uuid: &auth.uuid,
        access_token: &auth.access_token,
        user_type: auth.user_type,
        xuid: &auth.xuid,
        client_id: &auth.client_id,
        user_properties: auth.user_properties,
        extra_jvm_args: auth.extra_jvm_args.clone(),
    };
    let ctx = LaunchContext {
        content: &b.content,
        paths: &paths,
        config: &b.config,
        auth: &auth_ref,
        java_bin: &b.java_bin,
        launcher_name: LAUNCHER_NAME,
        launcher_version: env!("CARGO_PKG_VERSION"),
    };
    let command = match build_final_command(&ctx) {
        Ok(cmd) => cmd,
        Err(e) => {
            let msg = redactor.redact(&format!("生成启动命令失败: {}", e));
            log_system(app, sid, &redactor, format!("[错误] {}", msg));
            emit_state(app, sid, "error", None, None, Some(msg));
            return;
        }
    };
    for warning in &command.warnings {
        log_system(app, sid, &redactor, format!("[提示] {}", warning));
    }
    // command.display 已逐参数脱敏；再走一遍 redactor 作为纵深防御。
    log_system(app, sid, &redactor, format!("[命令] {}", command.display));
    let command_ms = command_started.elapsed().as_millis();
    emit_log(
        app,
        sid,
        format!("[耗时] 启动准备：Java 预检 {java_ms} ms，原生库 {natives_ms} ms，认证 {auth_ms} ms，生成并记录命令 {command_ms} ms"),
        "system",
    );

    // 5. PTY 拉起 Minecraft 并持续转发游戏日志（同样经过脱敏）
    spawn_and_run(app, b, command, redactor, started);
}

/// 启动前的 Java 兼容性检查。
///
/// 通过时返回 `Ok`；运行时版本低于实例最低要求、或位数不满足时返回 `Err`（阻止启动），
/// 同时弹出一条可操作的提示。兼容性检查开关关闭时只记录日志、不拦截。
/// 探测不到版本号时不拦截，避免误伤。
fn preflight_java<F>(app: &AppHandle, b: &SessionBundle, syslog: &mut F) -> Result<(), String>
where
    F: FnMut(String),
{
    let requirement =
        java::required_java(&b.content.id, Some(b.content.java_version.major_version));

    if b.content.java_version.major_version == 0 {
        syslog(format!(
            "[提示] 版本描述文件未提供 javaVersion，改按内置版本表判定：Java {}",
            requirement.major
        ));
    }

    if !b.java_check {
        syslog(format!(
            "[Java] 兼容性检查已关闭（{} 建议 Java {} 或更高）",
            b.content.id, requirement.major
        ));
        return Ok(());
    }

    let probe = java::probe_java_sync(&b.java_bin).map_err(|e| {
        format!(
            "无法运行 Java（{}）：{}。请在「设置 → Java 管理」中选择或下载一个可用的运行时。",
            b.java_bin, e
        )
    })?;

    let Some(local) = probe.major else {
        syslog(format!(
            "[警告] 无法解析 {} 的版本号，跳过兼容性检查继续启动",
            b.java_bin
        ));
        return Ok(());
    };

    syslog(format!(
        "[Java] {}（主版本 {}，{} 位；{} 最低要求 Java {}）",
        b.java_bin,
        local,
        probe
            .bits
            .map(|bits| bits.to_string())
            .unwrap_or_else(|| "未知".to_string()),
        b.content.id,
        requirement.major
    ));

    if local < requirement.major {
        let message = format!(
            "「{}」需要 Java {} 或更高版本，当前使用的是 {}（Java {}）。请在「设置 → Java 管理」中选择或下载合适的运行时。",
            b.content.id, requirement.major, b.java_bin, local
        );
        emit_toast(app, "error", "Java 版本不兼容", message.clone());
        return Err(message);
    }

    if requirement.require_64bit && probe.bits == Some(32) {
        let message = format!(
            "「{}」需要 64 位 Java 运行时，当前使用的是 {}（32 位）。请在「设置 → Java 管理」中选择 64 位运行时。",
            b.content.id, b.java_bin
        );
        emit_toast(app, "error", "Java 位数不兼容", message.clone());
        return Err(message);
    }

    Ok(())
}

/// 运行时版本过低在日志中的特征：Minecraft 以过低 Java 启动时会抛出类文件版本异常
const RUNTIME_TOO_OLD_MARKERS: &[&str] = &[
    "UnsupportedClassVersionError",
    "class file version",
    "Unsupported major.minor version",
    "has been compiled by a more recent version",
];

fn looks_like_runtime_too_old(line: &str) -> bool {
    RUNTIME_TOO_OLD_MARKERS
        .iter()
        .any(|marker| line.contains(marker))
}

/// 通过全局 `toast` 事件推送一条气泡提示
fn emit_toast(app: &AppHandle, level: &str, title: &str, message: String) {
    let payload = crate::ToastPayload {
        level: level.to_string(),
        title: title.to_string(),
        message: Some(message),
        kind: None,
        version_id: None,
        install_id: None,
        loader_kind: None,
        with_fabric_api: None,
        content_kind: None,
        is_modpack: None,
    };
    if let Err(e) = app.emit(crate::TOAST_EVENT, &payload) {
        tracing::warn!("发送 toast 事件失败: {}", e);
    }
}

fn spawn_and_run(
    app: &AppHandle,
    b: &SessionBundle,
    command: LaunchCommand,
    redactor: Redactor,
    launch_started: Instant,
) {
    let sid = b.session_id;
    let syslog = |text: String| emit_log(app, sid, redactor.redact(&text), "system");

    let process_started = Instant::now();
    let pty_system = native_pty_system();
    let pair = match pty_system.openpty(PtySize {
        rows: 40,
        cols: 160,
        pixel_width: 0,
        pixel_height: 0,
    }) {
        Ok(pair) => pair,
        Err(e) => {
            let msg = redactor.redact(&format!("创建伪终端失败: {}", e));
            syslog(format!("[错误] {}", msg));
            emit_state(app, sid, "error", None, None, Some(msg));
            return;
        }
    };
    let (master, slave) = (pair.master, pair.slave);

    let mut cb = CommandBuilder::new(&command.argv[0]);
    if command.argv.len() > 1 {
        cb.args(&command.argv[1..]);
    }
    cb.cwd(&b.game_dir);

    let crash_baseline = crash::CrashBaseline::capture(&b.game_dir);
    if b.cancel.load(Ordering::Relaxed) {
        emit_state(app, sid, "exited", None, None, Some("已停止（启动被取消）".into()));
        return;
    }
    let mut child = match slave.spawn_command(cb) {
        Ok(child) => child,
        Err(e) => {
            let msg = redactor.redact(&format!("启动 Minecraft 进程失败: {}", e));
            syslog(format!("[错误] {}", msg));
            emit_state(app, sid, "error", None, None, Some(msg));
            return;
        }
    };
    let spawned = Instant::now();
    // slave 已由子进程持有，关闭我们这一侧，保证子进程退出后 master 读到 EOF
    drop(slave);

    // 登记 kill 句柄（供「停止/退出兜底」通过注册表使用）
    let pid = child.process_id();
    let mut killer = child.clone_killer();
    {
        if let Ok(mut reg) = SESSIONS.lock() {
            if let Some(handle) = reg.get_mut(&sid) {
                if b.cancel.load(Ordering::Relaxed) {
                    let _ = killer.kill();
                }
                handle.pid = pid;
                *handle.killer.lock().unwrap_or_else(|e| e.into_inner()) = Some(killer);
            }
        }
    }

    emit_state(app, sid, "running", pid, None, None);
    syslog(format!(
        "[进程] Minecraft 已启动{}",
        pid.map(|p| format!("（PID {}）", p)).unwrap_or_default()
    ));
    emit_log(
        app,
        sid,
        format!(
            "[耗时] 创建终端和进程 {} ms，启动流程至进程创建合计 {} ms",
            spawned.duration_since(process_started).as_millis(),
            spawned.duration_since(launch_started).as_millis(),
        ),
        "system",
    );

    // 记录最后一次启动的实例（供主界面“继续启动”）
    let record = runtime::LastLaunchedInstance {
        version_id: b.content.id.clone(),
        name: b.instance_name.clone(),
        dir: b.dir_name.clone(),
    };
    tauri::async_runtime::spawn(async move {
        if let Err(e) = runtime::record_last_launched(record).await {
            tracing::warn!("记录上次启动失败: {}", e);
        }
    });

    // 读取 master 输出放在独立线程，避免“先等 EOF 再回收进程”导致的死等：
    // Windows ConPTY 上主进程退出后 master 未必立刻给 EOF，若单线程顺序
    // 「读到 EOF -> wait」可能永远到不了退出状态上报。这里改为后台持续
    // 转发日志，主流程直接 wait() 进程退出。
    let runtime_too_old = Arc::new(AtomicBool::new(false));
    let reader_app = app.clone();
    let reader_flag = runtime_too_old.clone();
    let reader_redactor = redactor.clone();
    let tail = Arc::new(Mutex::new(DiagnosticTail::default()));
    let reader_tail = tail.clone();
    // 游戏日志走有界、限速的批量事件；系统日志仍然逐条走 `mc-session-log`。
    let batch_app = app.clone();
    let mut game_log = GameLogPublisher::start(sid, move |payload: SessionLogBatchPayload| {
        if let Err(e) = batch_app.emit(SESSION_LOG_BATCH_EVENT, &payload) {
            tracing::warn!("发送会话日志批量事件失败: {}", e);
        }
    });
    let reader_game_log = game_log.queue();
    let (reader_done, drained) = mpsc::channel();
    let _ = thread::Builder::new()
        .name(format!("mc-session-reader-{}", sid))
        .spawn(move || {
            run_pty_reader(
                reader_app,
                sid,
                master,
                reader_flag,
                reader_redactor,
                spawned,
                reader_tail,
                reader_game_log,
            );
            let _ = reader_done.send(());
        });

    // 回收进程（期间后台线程仍在转发游戏日志；用户停止/进程退出都会让 wait 返回）
    let wait_result = child.wait();
    let stopped = {
        let mut reg = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(handle) = reg.get_mut(&sid) {
            handle.pid = None;
            handle.reaped = true;
            let mut killer = handle.killer.lock().unwrap_or_else(|e| e.into_inner());
            if wait_result.is_err() {
                if let Some(killer) = killer.as_mut() {
                    let _ = killer.kill();
                }
            }
            *killer = None;
        }
        b.cancel.load(Ordering::Relaxed)
    };
    let status = match wait_result {
        Ok(status) => status,
        Err(e) => {
            let message = redactor.redact(&format!("无法确认 Minecraft 的退出状态: {e}"));
            // 先把已入队的游戏日志冲刷完，再发送系统日志与错误状态事件。
            game_log.finish();
            syslog(format!("[进程] {message}"));
            emit_state(app, sid, "error", pid, None, Some(message));
            return;
        }
    };
    let exit_reason = classify_exit(stopped, status.success());
    // portable-pty 0.8 的 exit_code() 对 SIG* 合成 1；信号终止不要显示成真实退出码。
    let code = actual_exit_code(&status);
    // 让读取线程把退出前剩余的行送进最终批次；ConPTY 未必给 EOF，因此只等一个短窗口。
    let drain_budget = if exit_reason == ExitReason::Crashed { 300 } else { 80 };
    let _ = drained.recv_timeout(Duration::from_millis(drain_budget));
    let incompatible = exit_reason == ExitReason::Crashed && runtime_too_old.load(Ordering::Relaxed);
    let diagnosis = (exit_reason == ExitReason::Crashed).then(|| {
        // 只在锁内复制有界尾部，报告读取和解析不持有 PTY 锁。
        let lines = tail.lock().map(|tail| tail.lines.clone()).unwrap_or_default();
        let status_text = status.to_string();
        crash::collect(
            &b.game_dir,
            &crash_baseline,
            code,
            status_text.strip_prefix("Terminated by "),
            false,
            lines,
        )
    });
    let message = match exit_reason {
        ExitReason::Stopped => "已停止（由用户终止）".to_string(),
        ExitReason::Normal => "Minecraft 已正常退出".to_string(),
        ExitReason::Crashed if incompatible => {
            let requirement =
                java::required_java(&b.content.id, Some(b.content.java_version.major_version));
            format!("可能是 Java 运行时版本过低：此实例需要 Java {} 或更高版本。请在「设置 → Java 管理」中检查运行时。", requirement.major)
        }
        ExitReason::Crashed => "Minecraft 异常退出".to_string(),
    };
    // 退出事件之前冲刷最后一批游戏日志；join 只等待发布线程，不等待可能卡住的 PTY 读取线程。
    game_log.finish();
    syslog(format!("[进程] {}", message));
    if incompatible {
        emit_toast(app, "error", "Java 版本不兼容", message.clone());
    }
    publish_state(app, SessionStatePayload {
        session_id: sid,
        status: "exited".to_string(),
        pid,
        exit_code: code,
        exit_reason: Some(exit_reason),
        diagnosis,
        message: Some(message),
    });
}

fn classify_exit(stopped: bool, success: bool) -> ExitReason {
    match (stopped, success) {
        (true, _) => ExitReason::Stopped,
        (false, true) => ExitReason::Normal,
        (false, false) => ExitReason::Crashed,
    }
}

fn actual_exit_code(status: &portable_pty::ExitStatus) -> Option<i32> {
    (!status.to_string().starts_with("Terminated by ")).then(|| status.exit_code() as i32)
}

const DIAGNOSTIC_TAIL_BYTES: usize = 128 * 1024;

#[derive(Default)]
struct DiagnosticTail {
    lines: VecDeque<String>,
    bytes: usize,
}

impl DiagnosticTail {
    fn push(&mut self, line: &str) {
        let mut start = line.len().saturating_sub(DIAGNOSTIC_TAIL_BYTES - 1);
        while !line.is_char_boundary(start) {
            start += 1;
        }
        let line = &line[start..];
        self.bytes += line.len() + 1;
        while self.bytes > DIAGNOSTIC_TAIL_BYTES || self.lines.len() >= 512 {
            if let Some(removed) = self.lines.pop_front() {
                self.bytes -= removed.len() + 1;
            }
        }
        self.lines.push_back(line.to_string());
    }
}

/// 后台读取 PTY master 并转发游戏日志，直到 EOF/出错（尽力而为）。
/// 不参与退出状态判定——退出状态由主流程 `child.wait()` 决定。
///
/// 转发过程中顺带识别「运行时版本过低」特征，命中即置位 `runtime_too_old`，
/// 供退出分支据此给出专门的诊断提示。
fn run_pty_reader(
    app: AppHandle,
    sid: u64,
    master: Box<dyn portable_pty::MasterPty + Send>,
    runtime_too_old: Arc<AtomicBool>,
    redactor: Redactor,
    spawned: Instant,
    tail: Arc<Mutex<DiagnosticTail>>,
    game_log: Arc<GameLogQueue>,
) {
    let mut stream = match master.try_clone_reader() {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(session_id = sid, "读取伪终端失败: {}", e);
            return;
        }
    };
    let mut on_line = |line: String| {
        // 游戏 stdout/stderr 同样可能包含启动参数、访问令牌或 authlib-injector 调试输出，
        // 转发到前端前必须逐行脱敏（不改变 ANSI/日志结构，仅替换敏感值）。
        let line = redactor.redact(&line);
        if looks_like_runtime_too_old(&line) && !runtime_too_old.swap(true, Ordering::Relaxed) {
            tracing::warn!(session_id = sid, "检测到 Java 运行时版本不兼容的报错");
        }
        if let Ok(mut tail) = tail.lock() {
            tail.push(&line);
        }
        // 展示行在发布器内按单行上限截断；崩溃诊断尾部保留完整脱敏行。
        game_log.push(line);
    };
    let mut assembler = OutAssembler::default();
    let mut chunk = [0u8; 4096];
    let mut first_read = true;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break, // EOF：子进程侧已关闭
            Ok(n) => {
                if first_read {
                    first_read = false;
                    emit_log(
                        &app,
                        sid,
                        format!(
                            "[耗时] 进程创建后 {} ms 收到首批终端输出",
                            spawned.elapsed().as_millis()
                        ),
                        "system",
                    );
                }
                assembler.push(&chunk[..n], &mut on_line);
            }
            Err(_) => break,
        }
    }
    assembler.finish(&mut on_line);
    drop(stream);
    drop(master);
}

/// 组装 Minecraft 控制台输出。
///
/// 现代原版通过 log4j `LegacyXMLLayout` 输出 XML 事件流，一个事件可能跨多行，
/// 因此先把 `<log4j:Event>…</log4j:Event>` 整段组装出来，解析为可读终端行再转发；
/// 事件之外的字节（JVM 提示等）按普通行输出，避免把 XML 切得支离破碎。
#[derive(Default)]
struct OutAssembler {
    pending: Vec<u8>,
}

impl OutAssembler {
    fn push(&mut self, chunk: &[u8], emit: &mut dyn FnMut(String)) {
        const MAX_PENDING_BYTES: usize = 256 * 1024;
        if self.pending.len().saturating_add(chunk.len()) > MAX_PENDING_BYTES {
            self.pending.clear();
            emit("[启动器] 已跳过过长的终端日志事件".into());
            if chunk.len() > MAX_PENDING_BYTES {
                return;
            }
        }
        self.pending.extend_from_slice(chunk);
        self.drain(emit);
    }

    /// EOF 时调用：把残留（含未闭合的事件）尽力按行输出，避免丢日志
    fn finish(&mut self, emit: &mut dyn FnMut(String)) {
        self.drain(emit);
        if !self.pending.is_empty() {
            emit_plain_lines(&self.pending, emit);
            self.pending.clear();
        }
    }

    fn drain(&mut self, emit: &mut dyn FnMut(String)) {
        let mut consumed = 0usize;
        loop {
            let Some(s) = logfmt::find_event_start(&self.pending[consumed..]) else {
                // 缓冲里没有事件起始：全部按普通行输出
                emit_plain_lines(&self.pending[consumed..], emit);
                self.pending.clear();
                return;
            };
            let abs_s = consumed + s;
            if s > 0 {
                emit_plain_lines(&self.pending[consumed..abs_s], emit);
            }
            // 从事件起始开始找结束标签；找不到说明事件跨 chunk，留待下次再组装
            let Some(after) = logfmt::find_event_end_after(&self.pending[abs_s..]) else {
                if abs_s > 0 {
                    self.pending.drain(..abs_s);
                }
                return;
            };
            let abs_e = abs_s + after;
            let block = &self.pending[abs_s..abs_e];
            if let Ok(text) = std::str::from_utf8(block) {
                if let Some(ev) = logfmt::parse_event_block(text) {
                    for line in logfmt::event_to_lines(&ev) {
                        emit(line);
                    }
                } else {
                    // 解析失败原样输出，尽量不丢内容
                    emit_plain_lines(block, emit);
                }
            }
            consumed = abs_e;
            if consumed >= self.pending.len() {
                self.pending.clear();
                return;
            }
        }
    }
}

/// 按行输出普通文本（剥掉行尾 \r；不完整行也即时输出）
fn emit_plain_lines(bytes: &[u8], emit: &mut dyn FnMut(String)) {
    let mut start = 0usize;
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'\n' {
            let mut line = bytes[start..idx].to_vec();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if !line.is_empty() {
                emit(String::from_utf8_lossy(&line).into_owned());
            }
            start = idx + 1;
        }
        idx += 1;
    }
    if start < bytes.len() {
        let mut line = bytes[start..].to_vec();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if !line.is_empty() {
            emit(String::from_utf8_lossy(&line).into_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        actual_exit_code, build_auth_core, classify_exit, looks_like_runtime_too_old,
        prepare_launch_auth, AuthType, DiagnosticTail, ExitReason, GameProfile, LaunchAuth,
        OutAssembler, DIAGNOSTIC_TAIL_BYTES,
    };
    use crate::launcher::redact::Redactor;

    #[test]
    fn exit_classification_distinguishes_stop_and_real_failure() {
        use portable_pty::ExitStatus;
        assert_eq!(classify_exit(false, true), ExitReason::Normal);
        assert_eq!(classify_exit(true, false), ExitReason::Stopped);
        assert_eq!(classify_exit(false, false), ExitReason::Crashed);
        assert_eq!(actual_exit_code(&ExitStatus::with_exit_code(0)), Some(0));
        assert_eq!(actual_exit_code(&ExitStatus::with_exit_code(1)), Some(1));
        assert_eq!(actual_exit_code(&ExitStatus::with_signal("Killed")), None);
    }

    #[test]
    fn diagnostic_tail_bounds_line_count_and_keeps_utf8_suffix() {
        let mut tail = DiagnosticTail::default();
        for _ in 0..600 {
            tail.push("early");
        }
        assert_eq!(tail.lines.len(), 512);
        tail.push(&format!("{}末尾", "日".repeat(DIAGNOSTIC_TAIL_BYTES)));
        assert!(tail.bytes <= DIAGNOSTIC_TAIL_BYTES);
        assert_eq!(tail.lines.len(), 1);
        assert!(tail.lines[0].ends_with("末尾"));
    }

    #[test]
    fn assembler_recovers_after_an_oversized_unclosed_event() {
        let mut assembler = OutAssembler::default();
        let mut lines = Vec::new();
        let mut emit = |line| lines.push(line);
        assembler.push(b"<log4j:Event logger=\"example\">", &mut emit);
        for _ in 0..65 {
            assembler.push(&[b'x'; 4096], &mut emit);
        }
        assembler.push(b"next line\n", &mut emit);
        assert!(assembler.pending.is_empty());
        assert!(lines.iter().any(|line| line.contains("过长")));
        assert_eq!(lines.last().map(String::as_str), Some("next line"));
    }

    fn test_profile(auth_type: AuthType, uuid: &str, custom_skin: bool) -> GameProfile {
        GameProfile {
            id: "0b6f1d9a-4a1e-4d6f-9d1e-111111111111".to_string(),
            name: "Steve".to_string(),
            auth_type,
            username: Some("Steve".to_string()),
            uuid: uuid.to_string(),
            provider_id: None,
            skin_url: None,
            skin_model: None,
            custom_skin,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn offline_auth_uses_legacy_uuid_without_dashes_and_zero_token() {
        // 旧离线档案可能保存带横线的记录 UUID；启动时仍需转为无横线形式。
        let profile = test_profile(AuthType::Offline, "b50ad385-829d-3141-a216-7e7d7539ba7f", true);
        let auth = build_auth_core(
            &profile,
            LaunchAuth {
                access_token: "ignored".to_string(),
                xuid: None,
                client_id: None,
                ygg_api_url: None,
            },
        )
        .expect("离线认证应成功");
        assert_eq!(auth.player_name, "Steve");
        assert_eq!(auth.uuid, "b50ad385829d3141a2167e7d7539ba7f");
        assert_eq!(auth.access_token, "0"); // 固定占位令牌 "0"
        assert_eq!(auth.user_type, "legacy");
        assert_eq!(auth.xuid, "");
        assert_eq!(auth.client_id, "");
        assert_eq!(auth.user_properties, "{}");
        assert!(auth.offline_custom_skin, "离线自定义皮肤应触发游戏内不生效提示");
        assert!(auth.extra_jvm_args.is_empty());
        assert!(!auth.injector_ready);
        // "0" 是占位符，不会进入按值替换列表，避免破坏日志里的普通数字
        assert!(auth.sensitive_values.is_empty());
    }

    #[test]
    fn offline_auth_without_custom_skin_skips_skin_notice() {
        let profile = test_profile(AuthType::Offline, "b50ad385829d3141a2167e7d7539ba7f", false);
        let auth = build_auth_core(
            &profile,
            LaunchAuth {
                access_token: "0".to_string(),
                xuid: None,
                client_id: None,
                ygg_api_url: None,
            },
        )
        .unwrap();
        assert!(!auth.offline_custom_skin);
    }

    #[test]
    fn microsoft_auth_maps_token_xuid_and_entra_client_id_separately() {
        let profile = test_profile(
            AuthType::Microsoft,
            "8f3d5c0a-1b2e-4f67-89ab-cdef01234567",
            false,
        );
        let auth = build_auth_core(
            &profile,
            LaunchAuth {
                access_token: "mc-access-token-123456".to_string(),
                xuid: Some("2535412345678901".to_string()),
                client_id: Some("67882ea7-e6bf-478a-801b-eba00e704672".to_string()),
                ygg_api_url: None,
            },
        )
        .expect("微软认证参数应齐全");
        assert_eq!(auth.uuid, "8f3d5c0a1b2e4f6789abcdef01234567");
        assert_eq!(auth.access_token, "mc-access-token-123456");
        assert_eq!(auth.user_type, "msa");
        assert_eq!(auth.xuid, "2535412345678901");
        assert_eq!(auth.client_id, "67882ea7-e6bf-478a-801b-eba00e704672");
        assert_ne!(auth.xuid, auth.client_id);
        assert_eq!(auth.user_properties, "{}");
        assert!(!auth.injector_ready);
        assert!(!auth.offline_custom_skin);
        let redactor = Redactor::new(&auth.sensitive_values);
        for secret in [
            "mc-access-token-123456",
            "2535412345678901",
            "67882ea7-e6bf-478a-801b-eba00e704672",
        ] {
            assert!(!redactor.redact(secret).contains(secret));
        }
    }

    #[test]
    fn microsoft_auth_rejects_missing_credentials() {
        let profile = test_profile(
            AuthType::Microsoft,
            "8f3d5c0a1b2e4f6789abcdef01234567",
            false,
        );
        let base = |token: &str, xuid: Option<&str>, client: Option<&str>| LaunchAuth {
            access_token: token.to_string(),
            xuid: xuid.map(str::to_string),
            client_id: client.map(str::to_string),
            ygg_api_url: None,
        };
        assert!(build_auth_core(&profile, base("mc-token-123", Some("2535412345678901"), Some("app-id-1234"))).is_ok());
        assert!(build_auth_core(&profile, base("", Some("2535412345678901"), Some("app-id-1234"))).is_err());
        assert!(build_auth_core(&profile, base("mc-token-123", Some("2535412345678901"), None)).is_err());
    }

    #[test]
    fn yggdrasil_auth_uses_mojang_user_type_and_validates_api_url() {
        let mut profile = test_profile(
            AuthType::AuthlibInjector,
            "01234567-89ab-cdef-0123-456789abcdef",
            false,
        );
        profile.provider_id = Some("builtin".to_string());
        let launch = LaunchAuth {
            access_token: "ygg-access-token-abc".to_string(),
            xuid: None,
            client_id: None,
            ygg_api_url: Some("https://littleskin.cn/api/yggdrasil/".to_string()),
        };
        let auth = build_auth_core(&profile, launch).expect("皮肤站认证应成功");
        assert_eq!(auth.user_type, "mojang");
        assert_eq!(auth.xuid, "");
        assert_eq!(auth.client_id, "");
        assert_eq!(auth.access_token, "ygg-access-token-abc");
        assert_eq!(auth.uuid, "0123456789abcdef0123456789abcdef");
        assert_eq!(
            auth.ygg_api_url.as_deref(),
            Some("https://littleskin.cn/api/yggdrasil/")
        );
        // 仅 prepare_launch_auth 阶段才会写入 javaagent / prefetched
        assert!(auth.extra_jvm_args.is_empty());
        assert!(!auth.injector_ready);

        for bad_url in [
            "",
            "http://littleskin.cn/api/yggdrasil/",
            "https://user:pass@littleskin.cn/api/yggdrasil/",
            "https://littleskin.cn/api/yggdrasil/?x=1",
            "https://littleskin.cn/api/yggdrasil/#frag",
        ] {
            let launch = LaunchAuth {
                access_token: "ygg-access-token-abc".to_string(),
                xuid: None,
                client_id: None,
                ygg_api_url: Some(bad_url.to_string()),
            };
            assert!(
                build_auth_core(&profile, launch).is_err(),
                "应拒绝不安全的皮肤站地址: {bad_url}"
            );
        }

        let launch = LaunchAuth {
            access_token: "".to_string(),
            xuid: None,
            client_id: None,
            ygg_api_url: Some("https://littleskin.cn/api/yggdrasil/".to_string()),
        };
        assert!(build_auth_core(&profile, launch).is_err());
    }

    #[test]
    fn microsoft_auth_allows_missing_optional_xuid() {
        let profile = test_profile(AuthType::Microsoft, "b50ad385829d3141a2167e7d7539ba7f", false);
        let launch = LaunchAuth {
            access_token: "minecraft-token".into(),
            xuid: None,
            client_id: Some("entra-client-id".into()),
            ygg_api_url: None,
        };
        let auth = build_auth_core(&profile, launch).unwrap();
        assert_eq!(auth.user_type, "msa");
        assert!(auth.xuid.is_empty());
    }

    #[test]
    fn invalid_profile_uuid_is_rejected() {
        let profile = test_profile(AuthType::Offline, "not-a-uuid", false);
        let launch = LaunchAuth {
            access_token: "0".to_string(),
            xuid: None,
            client_id: None,
            ygg_api_url: None,
        };
        let error = build_auth_core(&profile, launch).err().expect("无效 UUID 应报错");
        assert!(error.to_string().contains("UUID"), "{error}");
    }

    #[test]
    fn prepare_offline_auth_is_network_free_and_marks_custom_skin() {
        let profile = test_profile(AuthType::Offline, "b50ad385829d3141a2167e7d7539ba7f", true);
        let auth = tauri::async_runtime::block_on(prepare_launch_auth(&profile))
            .expect("离线认证不需要网络");
        assert_eq!(auth.access_token, "0");
        assert_eq!(auth.user_type, "legacy");
        assert!(auth.extra_jvm_args.is_empty());
        assert!(!auth.injector_ready);
        assert!(auth.offline_custom_skin);
        assert!(auth.sensitive_values.is_empty());
    }

    #[test]
    fn detects_runtime_too_old_markers() {
        assert!(looks_like_runtime_too_old(
            "java.lang.UnsupportedClassVersionError: net/minecraft/client/main/Main has been compiled by a more recent version"
        ));
        assert!(looks_like_runtime_too_old(
            "[main/ERROR]: class file version 65.0 is not supported"
        ));
        assert!(looks_like_runtime_too_old(
            "java.lang.UnsupportedClassVersionError: Unsupported major.minor version 65.0"
        ));
        assert!(!looks_like_runtime_too_old(
            "[Render thread/INFO]: Stopping!"
        ));
        assert!(!looks_like_runtime_too_old("java.io.FileNotFoundException"));
    }

    const SAMPLE: &str = concat!(
        "<log4j:Event logger=\"net.minecraft.client.Minecraft\" ",
        "timestamp=\"1788355881585\" level=\"INFO\" thread=\"Render thread\">\n",
        "<log4j:Message><![CDATA[Stopping!]]></log4j:Message>\n",
        "</log4j:Event>\n",
    );

    #[test]
    fn assembler_groups_event_across_chunks() {
        let mut assembler = OutAssembler::default();
        let mut lines: Vec<String> = Vec::new();
        {
            let mut emit = |line: String| lines.push(line);
            // 刻意把事件从中间切开，分两次喂入
            let mid = 40;
            assembler.push(SAMPLE[..mid].as_bytes(), &mut emit);
            assembler.push(SAMPLE[mid..].as_bytes(), &mut emit);
            assembler.finish(&mut emit);
        }
        // 若按“行”错误切分会产生多条 XML 碎片；正确结果应是单行可读日志
        assert_eq!(lines.len(), 1, "整段事件应解析成一行：{lines:?}");
        assert!(lines[0].contains("[Render thread/INFO]: Stopping!"));
    }

    #[test]
    fn assembler_handles_end_tag_split() {
        let mut assembler = OutAssembler::default();
        let mut lines: Vec<String> = Vec::new();
        {
            let mut emit = |line: String| lines.push(line);
            // 把结束标签 </log4j:Event> 拦腰切开
            let marker = "</log4j:Event>";
            let pos = SAMPLE.find(marker).expect("包含结束标签") + 4;
            assembler.push(SAMPLE[..pos].as_bytes(), &mut emit);
            assembler.push(SAMPLE[pos..].as_bytes(), &mut emit);
            assembler.finish(&mut emit);
        }
        assert_eq!(lines.len(), 1, "结束标签被切开也应组装为一行：{lines:?}");
        assert!(lines[0].contains("[Render thread/INFO]: Stopping!"));
    }

    #[test]
    fn assembler_emits_plain_lines() {
        let mut assembler = OutAssembler::default();
        let mut lines: Vec<String> = Vec::new();
        {
            let mut emit = |line: String| lines.push(line);
            assembler.push(
                b"Picked up JAVA_TOOL_OPTIONS\nsecond line\n".as_slice(),
                &mut emit,
            );
            assembler.finish(&mut emit);
        }
        assert_eq!(
            lines,
            vec![
                "Picked up JAVA_TOOL_OPTIONS".to_string(),
                "second line".to_string()
            ]
        );
    }
}
