//! Microsoft 正版账号登录（OAuth 2.0 设备代码流程 + Xbox Live / XSTS / Minecraft 服务交换）。
//!
//! 流程：
//! 1. [`begin`] 向 Microsoft 设备代码端点申请用户码，把 `device_code` 留在后端，
//!    只把 [`DeviceCode`]（用户码、验证地址、有效期）交给前端展示；
//! 2. [`wait`] 按服务端给出的 `interval` 轮询令牌端点，直到用户在浏览器完成授权、
//!    流程过期或被 [`cancel`]；
//! 3. 拿到 Microsoft 令牌后依次交换 Xbox Live、XSTS、Minecraft 访问令牌，校验游戏所有权并
//!    读取 Minecraft 档案（名称、UUID、皮肤），返回 [`MicrosoftLogin`]；
//! 4. [`refresh`] 用保存的 Microsoft 刷新令牌重新走 3，实现免重新登录。
//!
//! 秘密（`device_code`、Microsoft / Minecraft 访问令牌、刷新令牌）只存在于后端内存和
//! [`MicrosoftLogin`] 返回值中：不写入日志，也不出现在任何错误文案中；[`DeviceCode`] 不包含
//! `device_code`，[`MicrosoftLogin`] 的 `Debug` 输出会脱敏令牌字段。命令层不得把
//! [`MicrosoftLogin`] 的令牌字段直接下发前端。
//!
//! ## 取消契约
//!
//! - [`cancel`] 是幂等的：对未知、已结束、已取消的 `flow_id` 调用都不会报错。
//! - 若 `cancel` 先于 [`begin`] 在后端登记流程到达，它只是空操作；`begin` 仍会正常返回
//!   [`DeviceCode`]，只是此后不应再调用 [`wait`]（不调用则不会发起任何轮询，流程会自然过期）。
//!   调用方若已离开向导，可在 `begin` 返回后再调用一次 `cancel(flow_id)`（幂等）收尾。
//! - `cancel` 之后再调用 [`wait`] 会立刻失败，错误文案为「登录已取消」。
//! - 同一个 `flow_id` 再次 [`begin`] 会取消并替换旧流程：旧 `wait` 以「登录已取消」结束，
//!   且其清理逻辑不会误删新流程。

use std::{
    collections::HashMap,
    fmt,
    future::Future,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, LazyLock, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Context, Result};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokio::sync::watch;
use uuid::Uuid;

use crate::secrets::MICROSOFT_CLIENT_ID;

/// OAuth 作用域：Xbox Live 登录 + 允许签发刷新令牌。
const SCOPE: &str = "XboxLive.signin offline_access";
const XBL_SITE_NAME: &str = "user.auth.xboxlive.com";
const XBL_RELYING_PARTY: &str = "http://auth.xboxlive.com";
const XSTS_RELYING_PARTY: &str = "rp://api.minecraftservices.com/";
const XSTS_SANDBOX: &str = "RETAIL";

/// 单次 HTTP 请求的总超时（连接另设更短的超时）。
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// 轮询间隔下限：防止服务端异常返回 `interval: 0` 时忙等。
const MIN_POLL_INTERVAL_MS: u64 = 50;
/// 服务端未返回 `interval` 时的默认轮询间隔（秒）。
const DEFAULT_POLL_INTERVAL_SECS: u64 = 5;
/// OAuth 设备代码流程规定收到 `slow_down` 时轮询间隔至少增加 5 秒。
const SLOW_DOWN_STEP_MS: u64 = 5_000;

/// 流程过期后在内存中额外保留的时间，便于迟到的 `cancel` / `wait` 得到一致结果。
const FLOW_RETENTION_AFTER_EXPIRY: Duration = Duration::from_secs(300);

/// 错误详情截断长度（字符数），避免把超长响应文本拼进错误提示。
const MAX_ERROR_DETAIL_CHARS: usize = 240;

static HTTP_CLIENT: LazyLock<Client> = LazyLock::new(|| {
    Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(HTTP_TIMEOUT)
        .user_agent(format!(
            "too-many-minecraft-launcher/{}",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .expect("构建 Microsoft 登录 HTTP 客户端失败")
});

// | 对外数据结构 |

/// 设备代码登录向导所需信息（只含公开字段，绝不包含 `device_code`）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCode {
    /// 用户在浏览器中输入的短码，形如 `ABCD-EFGH`
    pub user_code: String,
    /// 用户完成授权的页面地址
    pub verification_uri: String,
    /// 用户码有效期（秒）
    pub expires_in: u64,
    /// Microsoft 返回的指引文案（可选，展示给用户）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// 一次成功登录的结果。
///
/// `access_token` 为 Minecraft 服务访问令牌（用于游戏启动 / 皮肤接口），`refresh_token`
/// 为 Microsoft 刷新令牌（用于 [`refresh`]）。两者都是秘密，`Debug` 输出已脱敏；
/// 命令层不得直接将其下发前端，应仅保存到安全存储并向前端返回公开字段。
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MicrosoftLogin {
    /// 标准带连字符的小写 Minecraft UUID
    pub uuid: String,
    /// Minecraft 角色名
    pub name: String,
    /// Xbox 用户 ID（XUID）
    pub xuid: String,
    /// Minecraft 访问令牌（秘密）
    pub access_token: String,
    /// Microsoft 刷新令牌（秘密）
    pub refresh_token: String,
    /// 当前生效皮肤的纹理地址
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_url: Option<String>,
    /// 当前生效皮肤模型：`steve`（classic）或 `alex`（slim）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_model: Option<String>,
    /// Minecraft 访问令牌过期时间（Unix 时间戳，秒）；服务端未返回有效期时为 `None`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

impl fmt::Debug for MicrosoftLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 手动实现以避免令牌进入日志 / panic 信息
        f.debug_struct("MicrosoftLogin")
            .field("uuid", &self.uuid)
            .field("name", &self.name)
            .field("xuid", &self.xuid)
            .field("access_token", &"<redacted>")
            .field("refresh_token", &"<redacted>")
            .field("skin_url", &self.skin_url)
            .field("skin_model", &self.skin_model)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

// | 服务端点 |

/// 各服务的基地址。生产环境为官方端点，测试时替换为本地 mock 服务。
#[derive(Clone, Debug)]
struct Endpoints {
    login: String,
    xbl: String,
    xsts: String,
    mc: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            login: "https://login.microsoftonline.com/consumers/oauth2/v2.0".to_owned(),
            xbl: "https://user.auth.xboxlive.com".to_owned(),
            xsts: "https://xsts.auth.xboxlive.com".to_owned(),
            mc: "https://api.minecraftservices.com".to_owned(),
        }
    }
}

impl Endpoints {
    fn device_code_url(&self) -> String {
        format!("{}/devicecode", self.login)
    }

    fn token_url(&self) -> String {
        format!("{}/token", self.login)
    }

    fn xbl_auth_url(&self) -> String {
        format!("{}/user/authenticate", self.xbl)
    }

    fn xsts_auth_url(&self) -> String {
        format!("{}/xsts/authorize", self.xsts)
    }

    fn mc_login_url(&self) -> String {
        format!("{}/authentication/login_with_xbox", self.mc)
    }

    fn mc_entitlements_url(&self) -> String {
        format!("{}/entitlements/mcstore", self.mc)
    }

    fn mc_profile_url(&self) -> String {
        format!("{}/minecraft/profile", self.mc)
    }

    #[cfg(test)]
    fn for_test(base: &str) -> Self {
        Self {
            login: format!("{base}/login"),
            xbl: format!("{base}/xbl"),
            xsts: format!("{base}/xsts"),
            mc: format!("{base}/mc"),
        }
    }
}

#[derive(Clone)]
struct HttpContext {
    endpoints: Endpoints,
    client: Client,
}

// | 流程状态与取消 |

struct Flow {
    /// 保存在后端的设备代码，仅用于轮询，绝不下发前端
    device_code: String,
    http: HttpContext,
    expires_at: Instant,
    interval_ms: AtomicU64,
    /// 取消信号：`true` 后所有等待与请求都会尽快返回「登录已取消」
    cancel_tx: watch::Sender<bool>,
    cancel_rx: watch::Receiver<bool>,
    /// 是否已有 `wait` 认领该流程
    claimed: AtomicBool,
}

impl Flow {
    fn signal_cancel(&self) {
        // send 失败说明接收端已全部释放（流程结束），忽略即可
        let _ = self.cancel_tx.send(true);
    }

    fn poll_interval(&self) -> Duration {
        Duration::from_millis(
            self.interval_ms
                .load(Ordering::Relaxed)
                .max(MIN_POLL_INTERVAL_MS),
        )
    }

    fn slow_down(&self) {
        let current = self.interval_ms.load(Ordering::Relaxed);
        self.interval_ms
            .store(current.saturating_add(SLOW_DOWN_STEP_MS), Ordering::Relaxed);
    }
}

static FLOWS: LazyLock<Mutex<HashMap<String, Arc<Flow>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn flows() -> MutexGuard<'static, HashMap<String, Arc<Flow>>> {
    FLOWS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 清理过期较久的流程，避免未等待的流程长期占用内存。
fn prune_expired_flows(map: &mut HashMap<String, Arc<Flow>>) {
    let now = Instant::now();
    map.retain(|_, flow| flow.expires_at + FLOW_RETENTION_AFTER_EXPIRY > now);
}

/// `wait` 结束时移除自己登记的流程；仅当映射里仍是同一个流程时才删除，
/// 防止旧流程的清理误删同一 `flow_id` 下刚重新开始的新流程。
struct FlowGuard {
    flow_id: String,
    flow: Arc<Flow>,
}

impl Drop for FlowGuard {
    fn drop(&mut self) {
        let mut map = flows();
        if map
            .get(&self.flow_id)
            .is_some_and(|current| Arc::ptr_eq(current, &self.flow))
        {
            map.remove(&self.flow_id);
        }
    }
}

// | 公开接口 |

/// 本登录流程使用的 Microsoft Entra 应用（公共客户端）ID。
///
/// 与 [`crate::secrets::MICROSOFT_CLIENT_ID`] 为同一常量；供启动认证等其它模块复用，
/// 避免多处硬编码。客户端 ID 是公开标识，不是秘密。
pub fn client_id() -> &'static str {
    MICROSOFT_CLIENT_ID
}

/// 开始 Microsoft 设备代码登录。`flow_id` 由调用方生成，用于关联 [`wait`] 与 [`cancel`]。
///
/// 返回的 [`DeviceCode`] 仅包含展示给用户的公开字段；`device_code` 保存在后端。
pub async fn begin(flow_id: String) -> Result<DeviceCode> {
    begin_with(flow_id, Endpoints::default(), HTTP_CLIENT.clone()).await
}

/// 等待用户在浏览器完成授权，并返回完整的登录结果（含令牌，仅供后端保存）。
///
/// 一直等待到成功、流程过期、被取消或出错；每个 `flow_id` 同时只允许一个等待者。
pub async fn wait(flow_id: &str) -> Result<MicrosoftLogin> {
    let flow = {
        let map = flows();
        map.get(flow_id).cloned()
    }
    .ok_or_else(|| anyhow!("Microsoft 登录流程不存在或已结束，请重新开始登录"))?;
    if flow.claimed.swap(true, Ordering::SeqCst) {
        bail!("该 Microsoft 登录流程已在等待结果中");
    }
    // 守卫在 wait 返回、出错或 future 被丢弃时都会清理流程登记
    let _guard = FlowGuard {
        flow_id: flow_id.to_owned(),
        flow: flow.clone(),
    };
    wait_flow(&flow).await
}

/// 取消指定流程（幂等）。未知或已结束的 `flow_id` 会被静默忽略，不报错。
///
/// 取消后 `wait` 会尽快以「登录已取消」结束（尚未开始轮询也会立即失败）。
/// 详见模块文档「取消契约」。
pub fn cancel(flow_id: &str) {
    let flow = flows().get(flow_id).cloned();
    if let Some(flow) = flow {
        flow.signal_cancel();
    }
}

/// 使用保存的 Microsoft 刷新令牌重新完成 Xbox / Minecraft 交换，更新访问令牌与档案信息。
///
/// 刷新令牌会被 Microsoft 轮换时优先返回新值；若响应未返回新刷新令牌则沿用传入值。
pub async fn refresh(refresh_token: &str) -> Result<MicrosoftLogin> {
    refresh_with(refresh_token, Endpoints::default(), HTTP_CLIENT.clone()).await
}

// | 流程实现 |

async fn begin_with(flow_id: String, endpoints: Endpoints, client: Client) -> Result<DeviceCode> {
    if flow_id.trim().is_empty() {
        bail!("登录流程 ID 不能为空");
    }
    let response = client
        .post(endpoints.device_code_url())
        .header(reqwest::header::CONTENT_TYPE, FORM_CONTENT_TYPE)
        .body(encode_form(&[
            ("client_id", MICROSOFT_CLIENT_ID),
            ("scope", SCOPE),
        ]))
        .send()
        .await
        .map_err(|error| request_error(error, "请求 Microsoft 设备代码"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| request_error(error, "读取 Microsoft 设备代码响应"))?;
    if !status.is_success() {
        let error = parse_oauth_error(&text);
        bail!(
            "获取 Microsoft 登录代码失败：{}",
            describe_oauth_error(&error, status)
        );
    }
    let parsed: DeviceCodeResponse =
        serde_json::from_str(&text).context("解析 Microsoft 设备代码响应失败")?;
    if parsed.device_code.trim().is_empty() || parsed.user_code.trim().is_empty() {
        bail!("Microsoft 设备代码响应缺少必要字段");
    }
    if parsed.verification_uri.trim().is_empty() {
        bail!("Microsoft 设备代码响应缺少验证地址");
    }

    let interval_secs = parsed.interval.unwrap_or(DEFAULT_POLL_INTERVAL_SECS);
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let flow = Arc::new(Flow {
        device_code: parsed.device_code,
        http: HttpContext { endpoints, client },
        expires_at: Instant::now() + Duration::from_secs(parsed.expires_in),
        interval_ms: AtomicU64::new(interval_secs.saturating_mul(1_000)),
        cancel_tx,
        cancel_rx,
        claimed: AtomicBool::new(false),
    });
    {
        let mut map = flows();
        prune_expired_flows(&mut map);
        if let Some(previous) = map.insert(flow_id.clone(), flow) {
            // 同一 flow_id 重新开始：取消旧流程；旧 wait 的守卫按指针校验，不会移除新流程
            previous.signal_cancel();
        }
    }
    tracing::debug!(
        flow_id = %flow_id,
        expires_in = parsed.expires_in,
        "已创建 Microsoft 设备码登录流程"
    );
    Ok(DeviceCode {
        user_code: parsed.user_code,
        verification_uri: parsed.verification_uri,
        expires_in: parsed.expires_in,
        message: parsed.message,
    })
}

/// 等待取消信号或通道关闭。通道关闭视为已取消（流程已被丢弃）。
async fn wait_cancelled(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|cancelled| *cancelled).await;
}

/// 在等待网络请求时也响应取消，避免取消后还要等 HTTP 超时。
async fn cancellable<T>(
    rx: &mut watch::Receiver<bool>,
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    if *rx.borrow() {
        bail!("登录已取消");
    }
    tokio::select! {
        biased;
        _ = wait_cancelled(rx) => bail!("登录已取消"),
        result = future => result,
    }
}

async fn wait_flow(flow: &Flow) -> Result<MicrosoftLogin> {
    let mut cancel_rx = flow.cancel_rx.clone();
    loop {
        if *cancel_rx.borrow() {
            bail!("登录已取消");
        }
        let now = Instant::now();
        if now >= flow.expires_at {
            bail!("Microsoft 登录已过期，请重新开始登录");
        }
        // 最后一次轮询严格早于设备码过期时间：等待间隔不超过剩余有效期
        let remaining = flow.expires_at.saturating_duration_since(now);
        let sleep_for = flow.poll_interval().min(remaining);
        tokio::select! {
            biased;
            _ = wait_cancelled(&mut cancel_rx) => bail!("登录已取消"),
            _ = tokio::time::sleep(sleep_for) => {}
        }
        if *cancel_rx.borrow() {
            bail!("登录已取消");
        }
        if Instant::now() >= flow.expires_at {
            bail!("Microsoft 登录已过期，请重新开始登录");
        }

        match cancellable(&mut cancel_rx, poll_device_token(flow)).await? {
            TokenPoll::Pending => {}
            TokenPoll::SlowDown => flow.slow_down(),
            TokenPoll::Tokens(tokens) => {
                let refresh_token = tokens
                    .refresh_token
                    .filter(|token| !token.trim().is_empty())
                    .ok_or_else(|| anyhow!("Microsoft 未返回刷新令牌，请重新登录"))?;
                return complete_login(
                    &flow.http,
                    &tokens.access_token,
                    refresh_token,
                    &mut cancel_rx,
                )
                .await;
            }
        }
    }
}

async fn refresh_with(
    refresh_token: &str,
    endpoints: Endpoints,
    client: Client,
) -> Result<MicrosoftLogin> {
    let refresh_token = refresh_token.trim();
    if refresh_token.is_empty() {
        bail!("缺少 Microsoft 刷新令牌，请重新登录");
    }
    let http = HttpContext { endpoints, client };
    let response = http
        .client
        .post(http.endpoints.token_url())
        .header(reqwest::header::CONTENT_TYPE, FORM_CONTENT_TYPE)
        .body(encode_form(&[
            ("client_id", MICROSOFT_CLIENT_ID),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", SCOPE),
        ]))
        .send()
        .await
        .map_err(|error| request_error(error, "刷新 Microsoft 登录令牌"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| request_error(error, "读取 Microsoft 刷新令牌响应"))?;
    if !status.is_success() {
        let error = parse_oauth_error(&text);
        match error.error.as_str() {
            "invalid_grant" | "interaction_required" | "consent_required" | "login_required" => {
                bail!("Microsoft 登录已过期或已被撤销，请重新登录");
            }
            _ => bail!(
                "刷新 Microsoft 登录令牌失败：{}",
                describe_oauth_error(&error, status)
            ),
        }
    }
    let tokens: TokenResponse =
        serde_json::from_str(&text).context("解析 Microsoft 刷新令牌响应失败")?;
    if tokens.access_token.trim().is_empty() {
        bail!("Microsoft 刷新令牌响应缺少访问令牌，请重新登录");
    }
    // 轮换后的刷新令牌优先；响应未返回时沿用旧值
    let next_refresh = tokens
        .refresh_token
        .filter(|token| !token.trim().is_empty())
        .unwrap_or_else(|| refresh_token.to_owned());
    // 刷新流程不绑定 flow_id，使用永不触发的取消通道复用同一套交换逻辑
    let (_cancel_tx, mut cancel_rx) = watch::channel(false);
    complete_login(&http, &tokens.access_token, next_refresh, &mut cancel_rx).await
}

// | Microsoft OAuth 设备代码端点 |

#[derive(Deserialize)]
struct DeviceCodeResponse {
    device_code: String,
    user_code: String,
    #[serde(alias = "verification_url")]
    verification_uri: String,
    expires_in: u64,
    #[serde(default)]
    interval: Option<u64>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    expires_in: Option<u64>,
}

enum TokenPoll {
    /// 用户尚未完成授权，继续轮询
    Pending,
    /// 轮询过快，增加间隔后继续
    SlowDown,
    /// 已拿到 Microsoft 令牌
    Tokens(TokenResponse),
}

async fn poll_device_token(flow: &Flow) -> Result<TokenPoll> {
    let response = flow
        .http
        .client
        .post(flow.http.endpoints.token_url())
        .header(reqwest::header::CONTENT_TYPE, FORM_CONTENT_TYPE)
        .body(encode_form(&[
            ("client_id", MICROSOFT_CLIENT_ID),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", flow.device_code.as_str()),
        ]))
        .send()
        .await
        .map_err(|error| request_error(error, "轮询 Microsoft 登录结果"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| request_error(error, "读取 Microsoft 登录响应"))?;
    if status.is_success() {
        let tokens: TokenResponse =
            serde_json::from_str(&text).context("解析 Microsoft 登录令牌响应失败")?;
        if tokens.access_token.trim().is_empty() {
            bail!("Microsoft 登录令牌响应缺少访问令牌");
        }
        return Ok(TokenPoll::Tokens(tokens));
    }
    let error = parse_oauth_error(&text);
    match error.error.as_str() {
        "authorization_pending" => Ok(TokenPoll::Pending),
        "slow_down" => Ok(TokenPoll::SlowDown),
        "expired_token" => bail!("Microsoft 登录已过期，请重新开始登录"),
        "authorization_declined" | "access_denied" => bail!("用户拒绝了 Microsoft 登录授权"),
        "bad_verification_code" => bail!("Microsoft 登录代码无效或已过期，请重新开始登录"),
        _ if is_expired_oauth_error(&error) => bail!("Microsoft 登录已过期，请重新开始登录"),
        _ => bail!(
            "Microsoft 登录失败：{}",
            describe_oauth_error(&error, status)
        ),
    }
}

// | Xbox Live / XSTS / Minecraft 服务交换 |

#[derive(Deserialize)]
struct XboxAuthResponse {
    #[serde(rename = "Token")]
    token: String,
    #[serde(rename = "DisplayClaims", default)]
    display_claims: Option<XboxDisplayClaims>,
}

#[derive(Deserialize, Default)]
struct XboxDisplayClaims {
    #[serde(default)]
    xui: Vec<XboxUserInfo>,
}

#[derive(Deserialize, Default)]
struct XboxUserInfo {
    #[serde(default)]
    uhs: Option<String>,
    #[serde(default)]
    xid: Option<String>,
}

/// Xbox 认证 / XSTS 授权返回的身份信息。
struct XboxIdentity {
    token: String,
    uhs: String,
    xuid: Option<String>,
}

impl XboxAuthResponse {
    fn into_identity(self, step: &str) -> Result<XboxIdentity> {
        let token = self.token.trim().to_owned();
        if token.is_empty() {
            bail!("{step}未返回令牌");
        }
        let first = self
            .display_claims
            .and_then(|claims| claims.xui.into_iter().next())
            .unwrap_or_default();
        let uhs = first.uhs.unwrap_or_default().trim().to_owned();
        if uhs.is_empty() {
            bail!("{step}响应缺少用户哈希");
        }
        let xuid = first
            .xid
            .map(|xuid| xuid.trim().to_owned())
            .filter(|xuid| !xuid.is_empty());
        Ok(XboxIdentity { token, uhs, xuid })
    }
}

#[derive(Deserialize)]
struct XstsError {
    #[serde(rename = "XErr")]
    xerr: Option<i64>,
}

async fn authenticate_xbox_live(http: &HttpContext, ms_access_token: &str) -> Result<XboxIdentity> {
    let body = serde_json::json!({
        "Properties": {
            "AuthMethod": "RPS",
            "SiteName": XBL_SITE_NAME,
            "RpsTicket": format!("d={ms_access_token}"),
        },
        "RelyingParty": XBL_RELYING_PARTY,
        "TokenType": "JWT",
    });
    let response = http
        .client
        .post(http.endpoints.xbl_auth_url())
        .header("x-xbl-contract-version", "1")
        .header("Accept", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|error| request_error(error, "进行 Xbox Live 认证"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| request_error(error, "读取 Xbox Live 认证响应"))?;
    if !status.is_success() {
        bail!(
            "Xbox Live 认证失败：{}",
            describe_api_failure(&text, status)
        );
    }
    let parsed: XboxAuthResponse =
        serde_json::from_str(&text).context("解析 Xbox Live 认证响应失败")?;
    parsed.into_identity("Xbox Live 认证")
}

async fn authorize_xsts(http: &HttpContext, xbl_token: &str) -> Result<XboxIdentity> {
    let body = serde_json::json!({
        "Properties": {
            "SandboxId": XSTS_SANDBOX,
            "UserTokens": [xbl_token],
        },
        "RelyingParty": XSTS_RELYING_PARTY,
        "TokenType": "JWT",
    });
    let response = http
        .client
        .post(http.endpoints.xsts_auth_url())
        .header("x-xbl-contract-version", "1")
        .header("Accept", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|error| request_error(error, "进行 Xbox XSTS 授权"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| request_error(error, "读取 Xbox XSTS 授权响应"))?;
    if !status.is_success() {
        if let Some(code) = serde_json::from_str::<XstsError>(&text)
            .ok()
            .and_then(|error| error.xerr)
        {
            bail!("{}", xsts_error_message(code));
        }
        bail!(
            "Xbox XSTS 授权失败：{}",
            describe_api_failure(&text, status)
        );
    }
    let parsed: XboxAuthResponse =
        serde_json::from_str(&text).context("解析 Xbox XSTS 授权响应失败")?;
    parsed.into_identity("Xbox XSTS 授权")
}

fn xsts_error_message(code: i64) -> String {
    match code {
        2148916233 => "该 Microsoft 账号尚未创建 Xbox 账号，请先前往 https://www.xbox.com 或 https://www.minecraft.net 登录创建后再试".to_owned(),
        2148916235 => "该 Microsoft 账号所在国家或地区不支持 Xbox Live，无法登录".to_owned(),
        2148916236 | 2148916237 => "该 Microsoft 账号需要先在 Xbox 页面完成成人年龄验证后才能登录".to_owned(),
        2148916238 => "该 Microsoft 账号为未成年人账号，需要由家长将其加入 Microsoft 家庭组后才能登录".to_owned(),
        other => format!("Xbox XSTS 授权失败（错误码 {other}），请检查该 Microsoft 账号的 Xbox 状态后重试"),
    }
}

#[derive(Deserialize)]
struct McLoginResponse {
    access_token: String,
    #[serde(default)]
    expires_in: Option<u64>,
}

#[derive(Deserialize)]
struct McEntitlements {
    #[serde(default)]
    items: Vec<serde_json::Value>,
}

#[derive(Deserialize, Debug, Clone)]
struct McProfile {
    id: String,
    name: String,
    #[serde(default)]
    skins: Vec<McSkin>,
}

#[derive(Deserialize, Debug, Clone)]
struct McSkin {
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    variant: Option<String>,
}

struct ProfileSummary {
    uuid: String,
    name: String,
    skin_url: Option<String>,
    skin_model: Option<String>,
}

async fn complete_login(
    http: &HttpContext,
    ms_access_token: &str,
    refresh_token: String,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<MicrosoftLogin> {
    let xbl = cancellable(cancel_rx, authenticate_xbox_live(http, ms_access_token)).await?;
    let xsts = cancellable(cancel_rx, authorize_xsts(http, &xbl.token)).await?;
    let mc_tokens = cancellable(cancel_rx, login_with_xbox(http, &xsts.uhs, &xsts.token)).await?;
    let has_entitlement = cancellable(
        cancel_rx,
        check_game_entitlement(http, &mc_tokens.access_token),
    )
    .await?;
    // 档案接口是所有权/可用性的最终依据：`mcstore` 为空时仍尝试读取档案，
    // 以兼容 Game Pass 等未在 mcstore 列出条目的账号；只有档案 404 才判定不可用。
    let profile = match cancellable(
        cancel_rx,
        fetch_minecraft_profile(http, &mc_tokens.access_token),
    )
    .await?
    {
        Some(profile) => profile,
        None if !has_entitlement => {
            bail!("该 Microsoft 账号未拥有 Minecraft: Java Edition，请确认已购买游戏或 Game Pass 已生效")
        }
        None => {
            bail!("该 Microsoft 账号没有可用的 Minecraft 档案，请确认已购买游戏并已创建角色名")
        }
    };
    let summary = summarize_profile(&profile)?;
    let xuid = xsts.xuid.or(xbl.xuid).unwrap_or_default();
    let expires_at = mc_tokens
        .expires_in
        .map(|seconds| OffsetDateTime::now_utc().unix_timestamp() + seconds as i64);
    Ok(MicrosoftLogin {
        uuid: summary.uuid,
        name: summary.name,
        xuid,
        access_token: mc_tokens.access_token,
        refresh_token,
        skin_url: summary.skin_url,
        skin_model: summary.skin_model,
        expires_at,
    })
}

struct MinecraftTokens {
    access_token: String,
    expires_in: Option<u64>,
}

async fn login_with_xbox(
    http: &HttpContext,
    xsts_uhs: &str,
    xsts_token: &str,
) -> Result<MinecraftTokens> {
    let body = serde_json::json!({
        "identityToken": format!("XBL3.0 x={xsts_uhs};{xsts_token}"),
    });
    let response = http
        .client
        .post(http.endpoints.mc_login_url())
        .header("Accept", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|error| request_error(error, "登录 Minecraft 服务"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| request_error(error, "读取 Minecraft 登录响应"))?;
    if !status.is_success() {
        bail!(
            "Minecraft 登录失败：{}",
            describe_api_failure(&text, status)
        );
    }
    let parsed: McLoginResponse =
        serde_json::from_str(&text).context("解析 Minecraft 登录响应失败")?;
    if parsed.access_token.trim().is_empty() {
        bail!("Minecraft 登录响应缺少访问令牌");
    }
    Ok(MinecraftTokens {
        access_token: parsed.access_token,
        expires_in: parsed.expires_in,
    })
}

/// 查询 Minecraft 游戏所有权条目。
///
/// 返回 `true` 表示 `mcstore` 列出了所有权条目；`false` 表示未列出（`items` 为空或 403）。
/// 空列表不作为最终拒绝依据，由随后的档案接口决定账号是否真正可用。
async fn check_game_entitlement(http: &HttpContext, mc_access_token: &str) -> Result<bool> {
    let response = http
        .client
        .get(http.endpoints.mc_entitlements_url())
        .bearer_auth(mc_access_token)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|error| request_error(error, "查询 Minecraft 游戏所有权"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| request_error(error, "读取 Minecraft 游戏所有权响应"))?;
    if !status.is_success() {
        match status {
            StatusCode::UNAUTHORIZED => {
                bail!("Minecraft 登录凭证无效或已过期，请重新登录")
            }
            StatusCode::FORBIDDEN => return Ok(false),
            _ => bail!(
                "查询 Minecraft 游戏所有权失败：{}",
                describe_api_failure(&text, status)
            ),
        }
    }
    let parsed: McEntitlements =
        serde_json::from_str(&text).context("解析 Minecraft 游戏所有权响应失败")?;
    Ok(!parsed.items.is_empty())
}

/// 读取 Minecraft 档案；账号没有档案（404）时返回 `Ok(None)`，其余失败返回 `Err`。
async fn fetch_minecraft_profile(
    http: &HttpContext,
    mc_access_token: &str,
) -> Result<Option<McProfile>> {
    let response = http
        .client
        .get(http.endpoints.mc_profile_url())
        .bearer_auth(mc_access_token)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|error| request_error(error, "获取 Minecraft 档案"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| request_error(error, "读取 Minecraft 档案响应"))?;
    if status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        if status == StatusCode::UNAUTHORIZED {
            bail!("Minecraft 登录凭证无效或已过期，请重新登录");
        }
        bail!(
            "获取 Minecraft 档案失败：{}",
            describe_api_failure(&text, status)
        );
    }
    let profile: McProfile = serde_json::from_str(&text).context("解析 Minecraft 档案响应失败")?;
    Ok(Some(profile))
}

/// 从档案中抽取 UUID、角色名与当前生效皮肤，并统一 UUID 形态与皮肤模型命名。
fn summarize_profile(profile: &McProfile) -> Result<ProfileSummary> {
    let raw_id = profile.id.trim();
    if raw_id.is_empty() {
        bail!("Minecraft 档案缺少 UUID");
    }
    let uuid = Uuid::parse_str(raw_id)
        .map_err(|_| anyhow!("Minecraft 档案 UUID 无效：{raw_id}"))?
        .to_string();
    let name = profile.name.trim();
    if name.is_empty() {
        bail!("Minecraft 档案缺少角色名");
    }
    // 优先 ACTIVE 皮肤；接口未标注状态时退回第一个
    let skin = profile
        .skins
        .iter()
        .find(|skin| {
            skin.state
                .as_deref()
                .is_some_and(|state| state.eq_ignore_ascii_case("ACTIVE"))
        })
        .or_else(|| profile.skins.first());
    let (skin_url, skin_model) = match skin.and_then(|skin| {
        skin.url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
            .map(|url| (url, skin.variant.as_deref()))
    }) {
        Some((url, variant)) => {
            let model = match variant
                .map(|variant| variant.trim().to_ascii_lowercase())
                .as_deref()
            {
                Some("slim") => Some("alex".to_owned()),
                Some("classic") => Some("steve".to_owned()),
                _ => None,
            };
            (Some(url.to_owned()), model)
        }
        None => (None, None),
    };
    Ok(ProfileSummary {
        uuid,
        name: name.to_owned(),
        skin_url,
        skin_model,
    })
}

// | 表单编码与错误解析 |

/// `application/x-www-form-urlencoded`（reqwest 未启用 `form` feature，这里手工编码）。
const FORM_CONTENT_TYPE: &str = "application/x-www-form-urlencoded";

fn encode_form(fields: &[(&str, &str)]) -> String {
    let mut body = String::new();
    for (index, (name, value)) in fields.iter().enumerate() {
        if index > 0 {
            body.push('&');
        }
        push_form_component(&mut body, name);
        body.push('=');
        push_form_component(&mut body, value);
    }
    body
}

fn push_form_component(out: &mut String, value: &str) {
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            other => {
                out.push('%');
                out.push_str(&format!("{other:02X}"));
            }
        }
    }
}

/// 解析 OAuth 错误响应。非 JSON 响应不回显原文，避免把未知响应内容带进错误提示。
fn parse_oauth_error(text: &str) -> OAuthError {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return OAuthError::default();
    };
    let string_field = |key: &str| {
        value
            .get(key)
            .and_then(|field| field.as_str())
            .map(str::trim)
            .filter(|field| !field.is_empty())
            .map(str::to_owned)
    };
    OAuthError {
        error: string_field("error").unwrap_or_default(),
        error_description: string_field("error_description"),
        error_codes: value
            .get("error_codes")
            .and_then(|codes| codes.as_array())
            .map(|codes| codes.iter().filter_map(|code| code.as_i64()).collect())
            .unwrap_or_default(),
    }
}

#[derive(Default)]
struct OAuthError {
    error: String,
    error_description: Option<String>,
    error_codes: Vec<i64>,
}

fn is_expired_oauth_error(error: &OAuthError) -> bool {
    if error.error_codes.contains(&70019) {
        return true;
    }
    error
        .error_description
        .as_deref()
        .is_some_and(|description| description.to_ascii_lowercase().contains("aadsts70019"))
}

fn describe_oauth_error(error: &OAuthError, status: StatusCode) -> String {
    let description = error
        .error_description
        .as_deref()
        .map(|description| truncate_chars(description, MAX_ERROR_DETAIL_CHARS));
    match (error.error.as_str(), description.as_deref()) {
        ("", Some(description)) => format!("{description}（HTTP {status}）"),
        ("", None) => format!("HTTP {status}"),
        (code, Some(description)) => format!("{code}（{description}，HTTP {status}）"),
        (code, None) => format!("{code}（HTTP {status}）"),
    }
}

/// 从 Xbox / Minecraft 服务错误响应里提取用户可读信息；不直接回显未知响应体。
fn describe_api_failure(text: &str, status: StatusCode) -> String {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
        for key in ["errorMessage", "error_description", "message", "error"] {
            if let Some(detail) = value
                .get(key)
                .and_then(|field| field.as_str())
                .map(str::trim)
                .filter(|detail| !detail.is_empty())
            {
                return format!(
                    "{}（HTTP {status}）",
                    truncate_chars(detail, MAX_ERROR_DETAIL_CHARS)
                );
            }
        }
    }
    format!("HTTP {status}")
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut truncated: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        truncated.push('…');
    }
    truncated
}

/// 将网络错误映射为面向用户的提示；不包含请求体或令牌。
fn request_error(error: reqwest::Error, action: &str) -> anyhow::Error {
    if error.is_timeout() {
        anyhow!("{action}超时，请检查网络连接后重试")
    } else if error.is_connect() {
        anyhow!("{action}失败：无法连接到服务器，请检查网络连接")
    } else {
        anyhow!("{action}失败：{error}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::HashMap;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::task::JoinHandle;

    const TEST_CLIENT_ID: &str = "1d0ff193-113d-4913-a585-6b0938fafe4d";
    const DEVICE_SECRET: &str = "device-code-secret-should-not-leak";
    const MS_ACCESS_TOKEN: &str = "ms-access-token-secret";
    const MS_REFRESH_TOKEN: &str = "ms-refresh-token-secret";
    const XBL_TOKEN: &str = "xbl-token-secret";
    const XSTS_TOKEN: &str = "xsts-token-secret";
    const MC_ACCESS_TOKEN: &str = "mc-access-token-secret";
    const PROFILE_SKIN_URL: &str = "http://textures.minecraft.net/texture/active-skin";
    const PROFILE_UUID_DASHED: &str = "069a79f4-44e9-4726-a5be-fca90e38aaf5";

    // | 测试用本地 HTTP mock |

    #[derive(Clone, Debug)]
    struct MockRequest {
        method: String,
        path: String,
        headers: HashMap<String, String>,
        body: String,
    }

    impl MockRequest {
        fn form(&self) -> HashMap<String, String> {
            self.body
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .map(|(key, value)| (form_decode(key), form_decode(value)))
                .collect()
        }

        fn json(&self) -> serde_json::Value {
            serde_json::from_str(&self.body)
                .unwrap_or_else(|error| panic!("请求体不是 JSON：{error}；正文：{}", self.body))
        }
    }

    fn form_decode(value: &str) -> String {
        fn hex(byte: u8) -> Option<u8> {
            match byte {
                b'0'..=b'9' => Some(byte - b'0'),
                b'a'..=b'f' => Some(byte - b'a' + 10),
                b'A'..=b'F' => Some(byte - b'A' + 10),
                _ => None,
            }
        }
        let bytes = value.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            match bytes[index] {
                b'+' => {
                    out.push(b' ');
                    index += 1;
                }
                b'%' if index + 2 < bytes.len() => {
                    match (hex(bytes[index + 1]), hex(bytes[index + 2])) {
                        (Some(high), Some(low)) => {
                            out.push((high << 4) | low);
                            index += 3;
                        }
                        _ => {
                            out.push(b'%');
                            index += 1;
                        }
                    }
                }
                other => {
                    out.push(other);
                    index += 1;
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    #[derive(Clone)]
    struct MockResponse {
        status: u16,
        body: String,
        delay: Option<Duration>,
    }

    impl MockResponse {
        fn json(status: u16, body: impl Into<String>) -> Self {
            Self {
                status,
                body: body.into(),
                delay: None,
            }
        }

        fn ok(body: impl Into<String>) -> Self {
            Self::json(200, body)
        }

        fn delayed(mut self, delay: Duration) -> Self {
            self.delay = Some(delay);
            self
        }
    }

    type Handler = Arc<dyn Fn(&MockRequest) -> MockResponse + Send + Sync>;

    struct MockServer {
        base: String,
        requests: Arc<Mutex<Vec<MockRequest>>>,
        handle: JoinHandle<()>,
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.handle.abort();
        }
    }

    impl MockServer {
        async fn start(handler: Handler) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let recorded = requests.clone();
            let handle = tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    let handler = handler.clone();
                    let recorded = recorded.clone();
                    tokio::spawn(async move {
                        let _ = serve_connection(stream, handler, recorded).await;
                    });
                }
            });
            Self {
                base: format!("http://{addr}"),
                requests,
                handle,
            }
        }

        fn endpoints(&self) -> Endpoints {
            Endpoints::for_test(&self.base)
        }

        fn requests(&self) -> Vec<MockRequest> {
            self.requests.lock().unwrap().clone()
        }

        fn count_path(&self, path: &str) -> usize {
            self.requests
                .lock()
                .unwrap()
                .iter()
                .filter(|request| request.path == path)
                .count()
        }

        /// 等待某个路径至少收到 `expected` 个请求（用于与后台 wait 任务同步）。
        async fn wait_for_requests(&self, path: &str, expected: usize) {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if self.count_path(path) >= expected {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "等待请求 {path} 达到 {expected} 个超时，实际 {}",
                    self.count_path(path)
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }

    async fn serve_connection(
        mut stream: TcpStream,
        handler: Handler,
        recorded: Arc<Mutex<Vec<MockRequest>>>,
    ) -> std::io::Result<()> {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let read = stream.read(&mut chunk).await?;
            if read == 0 {
                return Ok(());
            }
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                break position;
            }
            if buffer.len() > 128 * 1024 {
                return Ok(());
            }
        };
        let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
        let mut lines = head.split("\r\n");
        let mut request_line = lines.next().unwrap_or("").split_whitespace();
        let method = request_line.next().unwrap_or("").to_owned();
        let path = request_line.next().unwrap_or("").to_owned();
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
            }
        }
        let content_length = headers
            .get("content-length")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        let mut body = buffer[header_end + 4..].to_vec();
        while body.len() < content_length {
            let read = stream.read(&mut chunk).await?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read]);
        }
        body.truncate(content_length);
        let request = MockRequest {
            method,
            path,
            headers,
            body: String::from_utf8_lossy(&body).to_string(),
        };
        recorded.lock().unwrap().push(request.clone());

        let response = handler(&request);
        if let Some(delay) = response.delay {
            tokio::time::sleep(delay).await;
        }
        let reason = match response.status {
            200 => "OK",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            500 => "Internal Server Error",
            _ => "Status",
        };
        let payload = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            response.status,
            reason,
            response.body.len(),
            response.body
        );
        stream.write_all(payload.as_bytes()).await?;
        stream.flush().await?;
        Ok(())
    }

    fn test_client() -> Client {
        Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .connect_timeout(Duration::from_secs(2))
            .build()
            .unwrap()
    }

    fn unique_flow_id(label: &str) -> String {
        format!("test-{label}-{}", Uuid::new_v4())
    }

    // | 测试数据与默认成功路由 |

    fn device_code_json(expires_in: u64, interval: u64) -> String {
        serde_json::json!({
            "device_code": DEVICE_SECRET,
            "user_code": "ABCD-EFGH",
            "verification_uri": "https://microsoft.com/devicelogin",
            "expires_in": expires_in,
            "interval": interval,
            "message": "To sign in, use a web browser to open the page https://microsoft.com/devicelogin and enter the code ABCD-EFGH to authenticate.",
        })
        .to_string()
    }

    fn ms_tokens_json(access_token: &str, refresh_token: Option<&str>) -> String {
        let mut value = serde_json::json!({
            "token_type": "Bearer",
            "scope": "XboxLive.signin offline_access",
            "expires_in": 3600,
            "access_token": access_token,
        });
        if let Some(refresh_token) = refresh_token {
            value["refresh_token"] = serde_json::json!(refresh_token);
        }
        value.to_string()
    }

    /// 默认的「全链路成功」响应；测试可按路径覆盖其中某些响应。
    fn base_mock(request: &MockRequest) -> MockResponse {
        match request.path.as_str() {
            "/login/devicecode" => MockResponse::ok(device_code_json(900, 0)),
            "/login/token" => MockResponse::ok(ms_tokens_json(
                MS_ACCESS_TOKEN,
                Some(MS_REFRESH_TOKEN),
            )),
            "/xbl/user/authenticate" => MockResponse::ok(
                serde_json::json!({
                    "Token": XBL_TOKEN,
                    "DisplayClaims": { "xui": [ { "uhs": "1234567890" } ] },
                })
                .to_string(),
            ),
            "/xsts/xsts/authorize" => MockResponse::ok(
                serde_json::json!({
                    "Token": XSTS_TOKEN,
                    "DisplayClaims": { "xui": [ { "uhs": "1234567890", "xid": "9876543210987654" } ] },
                })
                .to_string(),
            ),
            "/mc/authentication/login_with_xbox" => MockResponse::ok(
                serde_json::json!({
                    "access_token": MC_ACCESS_TOKEN,
                    "expires_in": 86400,
                })
                .to_string(),
            ),
            "/mc/entitlements/mcstore" => {
                MockResponse::ok(r#"{"items":[{"name":"game_minecraft","signature":"sig"}]}"#)
            }
            "/mc/minecraft/profile" => MockResponse::ok(
                serde_json::json!({
                    "id": "069a79f444e94726a5befca90e38aaf5",
                    "name": "Notch",
                    "skins": [
                        { "id": "inactive", "state": "INACTIVE", "url": "http://textures.minecraft.net/texture/inactive", "variant": "CLASSIC" },
                        { "id": "active", "state": "ACTIVE", "url": PROFILE_SKIN_URL, "variant": "SLIM" },
                    ],
                })
                .to_string(),
            ),
            other => MockResponse::json(
                404,
                serde_json::json!({ "error": format!("unexpected path {other}") }).to_string(),
            ),
        }
    }

    fn mock_with<F>(overrides: F) -> Handler
    where
        F: Fn(&MockRequest) -> Option<MockResponse> + Send + Sync + 'static,
    {
        Arc::new(move |request| overrides(request).unwrap_or_else(|| base_mock(request)))
    }

    async fn wait_error_with(handler: Handler) -> String {
        let server = MockServer::start(handler).await;
        let flow_id = unique_flow_id("error");
        begin_with(flow_id.clone(), server.endpoints(), test_client())
            .await
            .unwrap();
        wait(&flow_id).await.unwrap_err().to_string()
    }

    async fn wait_error_for_token_response(status: u16, body: &'static str) -> String {
        wait_error_with(mock_with(move |request| {
            (request.path == "/login/token").then(|| MockResponse::json(status, body))
        }))
        .await
    }

    fn profile_with_skins(skins: serde_json::Value) -> McProfile {
        serde_json::from_value(serde_json::json!({
            "id": "069a79f444e94726a5befca90e38aaf5",
            "name": "Steve",
            "skins": skins,
        }))
        .unwrap()
    }

    // | 端点与常量 |

    #[test]
    fn default_endpoints_use_official_hosts() {
        let endpoints = Endpoints::default();
        assert_eq!(
            endpoints.device_code_url(),
            "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode"
        );
        assert_eq!(
            endpoints.token_url(),
            "https://login.microsoftonline.com/consumers/oauth2/v2.0/token"
        );
        assert_eq!(
            endpoints.xbl_auth_url(),
            "https://user.auth.xboxlive.com/user/authenticate"
        );
        assert_eq!(
            endpoints.xsts_auth_url(),
            "https://xsts.auth.xboxlive.com/xsts/authorize"
        );
        assert_eq!(
            endpoints.mc_login_url(),
            "https://api.minecraftservices.com/authentication/login_with_xbox"
        );
        assert_eq!(
            endpoints.mc_entitlements_url(),
            "https://api.minecraftservices.com/entitlements/mcstore"
        );
        assert_eq!(
            endpoints.mc_profile_url(),
            "https://api.minecraftservices.com/minecraft/profile"
        );
    }

    #[test]
    fn form_encoding_escapes_reserved_characters() {
        let encoded = encode_form(&[
            ("client_id", "1d0ff193-113d-4913-a585-6b0938fafe4d"),
            ("scope", "XboxLive.signin offline_access"),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", "a+b/c=d&e"),
        ]);
        assert_eq!(
            encoded,
            "client_id=1d0ff193-113d-4913-a585-6b0938fafe4d&scope=XboxLive.signin+offline_access&grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code&device_code=a%2Bb%2Fc%3Dd%26e"
        );
        let parsed = MockRequest {
            method: "POST".to_owned(),
            path: "/".to_owned(),
            headers: HashMap::new(),
            body: encoded,
        }
        .form();
        assert_eq!(
            parsed.get("scope").map(String::as_str),
            Some("XboxLive.signin offline_access")
        );
        assert_eq!(
            parsed.get("grant_type").map(String::as_str),
            Some("urn:ietf:params:oauth:grant-type:device_code")
        );
        assert_eq!(
            parsed.get("device_code").map(String::as_str),
            Some("a+b/c=d&e")
        );
    }

    #[test]
    fn client_id_is_the_configured_application() {
        assert_eq!(TEST_CLIENT_ID, "1d0ff193-113d-4913-a585-6b0938fafe4d");
        assert_eq!(MICROSOFT_CLIENT_ID, TEST_CLIENT_ID);
        assert_eq!(client_id(), TEST_CLIENT_ID);
        assert_eq!(SCOPE, "XboxLive.signin offline_access");
    }

    // | DeviceCode 契约 |

    #[tokio::test]
    async fn begin_returns_only_public_fields_and_never_device_code() {
        let server = MockServer::start(Arc::new(base_mock)).await;
        let flow_id = unique_flow_id("begin");
        let device = begin_with(flow_id.clone(), server.endpoints(), test_client())
            .await
            .unwrap();

        assert_eq!(device.user_code, "ABCD-EFGH");
        assert_eq!(device.verification_uri, "https://microsoft.com/devicelogin");
        assert_eq!(device.expires_in, 900);
        assert!(device
            .message
            .as_deref()
            .is_some_and(|message| message.contains("ABCD-EFGH")));

        let value = serde_json::to_value(&device).unwrap();
        let object = value.as_object().unwrap();
        assert!(object.contains_key("userCode"));
        assert!(object.contains_key("verificationUri"));
        assert!(object.contains_key("expiresIn"));
        assert!(!object.contains_key("deviceCode"));
        assert!(!object.contains_key("device_code"));
        assert!(!object.contains_key("interval"));
        let serialized = serde_json::to_string(&device).unwrap();
        assert!(!serialized.contains(DEVICE_SECRET));
        let debug = format!("{device:?}");
        assert!(!debug.contains(DEVICE_SECRET));

        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "POST");
        assert_eq!(requests[0].path, "/login/devicecode");
        let form = requests[0].form();
        assert_eq!(
            form.get("client_id").map(String::as_str),
            Some(TEST_CLIENT_ID)
        );
        assert_eq!(form.get("scope").map(String::as_str), Some(SCOPE));

        // 清理：取消后再 wait 立即失败，且不会向令牌端点发请求
        cancel(&flow_id);
        let error = wait(&flow_id).await.unwrap_err().to_string();
        assert!(error.contains("取消"), "unexpected error: {error}");
        assert_eq!(server.requests().len(), 1);
    }

    #[tokio::test]
    async fn begin_rejects_empty_flow_id_without_network() {
        let error = begin_with("   ".to_owned(), Endpoints::default(), test_client())
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("登录流程 ID"), "unexpected error: {error}");
    }

    #[tokio::test]
    async fn begin_surfaces_device_code_endpoint_errors() {
        let server = MockServer::start(Arc::new(|request: &MockRequest| {
            if request.path == "/login/devicecode" {
                MockResponse::json(
                    400,
                    r#"{"error":"invalid_client","error_description":"AADSTS700016: Application with identifier was not found."}"#,
                )
            } else {
                base_mock(request)
            }
        }))
        .await;
        let error = begin_with(
            unique_flow_id("devicecode-error"),
            server.endpoints(),
            test_client(),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains("获取 Microsoft 登录代码失败"), "{error}");
        assert!(error.contains("invalid_client"), "{error}");
        assert_eq!(server.requests().len(), 1);
    }

    // | 完整设备码登录链路 |

    #[tokio::test]
    async fn full_login_exchanges_tokens_and_maps_profile() {
        let server = MockServer::start(Arc::new(base_mock)).await;
        let flow_id = unique_flow_id("full");
        let device = begin_with(flow_id.clone(), server.endpoints(), test_client())
            .await
            .unwrap();
        assert_eq!(device.user_code, "ABCD-EFGH");

        let login = wait(&flow_id).await.unwrap();
        assert_eq!(login.uuid, PROFILE_UUID_DASHED);
        assert_eq!(login.name, "Notch");
        assert_eq!(login.xuid, "9876543210987654");
        assert_eq!(login.access_token, MC_ACCESS_TOKEN);
        assert_eq!(login.refresh_token, MS_REFRESH_TOKEN);
        assert_eq!(login.skin_url.as_deref(), Some(PROFILE_SKIN_URL));
        assert_eq!(login.skin_model.as_deref(), Some("alex"));
        let expires_at = login.expires_at.expect("应返回 Minecraft 令牌过期时间");
        let now = OffsetDateTime::now_utc().unix_timestamp();
        assert!(
            expires_at > now + 86000 && expires_at <= now + 86410,
            "{expires_at}"
        );

        // 序列化字段为 camelCase，令牌仍可供后端保存（命令层负责不下发前端）
        let value = serde_json::to_value(&login).unwrap();
        assert_eq!(value["uuid"], PROFILE_UUID_DASHED);
        assert_eq!(value["accessToken"], MC_ACCESS_TOKEN);
        assert_eq!(value["refreshToken"], MS_REFRESH_TOKEN);
        assert_eq!(value["skinUrl"], PROFILE_SKIN_URL);
        assert_eq!(value["skinModel"], "alex");
        assert_eq!(value["xuid"], "9876543210987654");
        assert_eq!(value["expiresAt"], expires_at);

        // Debug 输出必须脱敏
        let debug = format!("{login:?}");
        assert!(!debug.contains(MS_ACCESS_TOKEN), "{debug}");
        assert!(!debug.contains(MS_REFRESH_TOKEN), "{debug}");
        assert!(!debug.contains(MC_ACCESS_TOKEN), "{debug}");
        assert!(debug.contains(PROFILE_UUID_DASHED));

        // 校验各步骤请求
        let requests = server.requests();
        let paths: Vec<&str> = requests
            .iter()
            .map(|request| request.path.as_str())
            .collect();
        assert_eq!(
            paths,
            vec![
                "/login/devicecode",
                "/login/token",
                "/xbl/user/authenticate",
                "/xsts/xsts/authorize",
                "/mc/authentication/login_with_xbox",
                "/mc/entitlements/mcstore",
                "/mc/minecraft/profile",
            ]
        );

        let token_request = &requests[1];
        assert_eq!(token_request.method, "POST");
        let form = token_request.form();
        assert_eq!(
            form.get("client_id").map(String::as_str),
            Some(TEST_CLIENT_ID)
        );
        assert_eq!(
            form.get("grant_type").map(String::as_str),
            Some("urn:ietf:params:oauth:grant-type:device_code")
        );
        assert_eq!(
            form.get("device_code").map(String::as_str),
            Some(DEVICE_SECRET)
        );

        let xbl_request = &requests[2];
        assert_eq!(xbl_request.method, "POST");
        assert_eq!(
            xbl_request
                .headers
                .get("x-xbl-contract-version")
                .map(String::as_str),
            Some("1")
        );
        let xbl_body = xbl_request.json();
        assert_eq!(xbl_body["Properties"]["AuthMethod"], "RPS");
        assert_eq!(xbl_body["Properties"]["SiteName"], "user.auth.xboxlive.com");
        assert_eq!(
            xbl_body["Properties"]["RpsTicket"],
            format!("d={MS_ACCESS_TOKEN}")
        );
        assert_eq!(xbl_body["RelyingParty"], "http://auth.xboxlive.com");
        assert_eq!(xbl_body["TokenType"], "JWT");

        let xsts_request = &requests[3];
        assert_eq!(
            xsts_request
                .headers
                .get("x-xbl-contract-version")
                .map(String::as_str),
            Some("1")
        );
        let xsts_body = xsts_request.json();
        assert_eq!(xsts_body["Properties"]["SandboxId"], "RETAIL");
        assert_eq!(
            xsts_body["Properties"]["UserTokens"],
            serde_json::json!([XBL_TOKEN])
        );
        assert_eq!(xsts_body["RelyingParty"], "rp://api.minecraftservices.com/");
        assert_eq!(xsts_body["TokenType"], "JWT");

        let mc_login_request = &requests[4];
        let mc_login_body = mc_login_request.json();
        assert_eq!(
            mc_login_body["identityToken"],
            format!("XBL3.0 x=1234567890;{XSTS_TOKEN}")
        );

        for request in &requests[5..] {
            assert_eq!(request.method, "GET");
            assert_eq!(
                request.headers.get("authorization").map(String::as_str),
                Some(format!("Bearer {MC_ACCESS_TOKEN}").as_str())
            );
        }
        // 第二次 wait 时流程已被清理
        let again = wait(&flow_id).await.unwrap_err().to_string();
        assert!(
            again.contains("不存在") || again.contains("结束"),
            "{again}"
        );
    }

    #[tokio::test]
    async fn polling_handles_pending_then_succeeds() {
        let token_calls = Arc::new(AtomicUsize::new(0));
        let calls = token_calls.clone();
        let server = MockServer::start(mock_with(move |request| {
            if request.path != "/login/token" {
                return None;
            }
            let count = calls.fetch_add(1, Ordering::SeqCst);
            Some(if count == 0 {
                MockResponse::json(
                    400,
                    r#"{"error":"authorization_pending","error_description":"AADSTS70016: OAuth 2.0 device flow error. Authorization is pending."}"#,
                )
            } else {
                MockResponse::ok(ms_tokens_json(MS_ACCESS_TOKEN, Some(MS_REFRESH_TOKEN)))
            })
        }))
        .await;
        let flow_id = unique_flow_id("pending");
        // interval=0 会按下限（50ms）轮询，测试无需等待数秒
        begin_with(flow_id.clone(), server.endpoints(), test_client())
            .await
            .unwrap();
        let login = wait(&flow_id).await.unwrap();
        assert_eq!(login.name, "Notch");
        assert!(token_calls.load(Ordering::SeqCst) >= 2);
        assert_eq!(server.count_path("/login/token"), 2);
    }

    // | 取消与 race |

    #[tokio::test]
    async fn cancel_unknown_flow_is_idempotent() {
        // 未知 flow 不报错、不 panic
        cancel("never-existed-flow");
        cancel("");
        let error = wait("never-existed-flow").await.unwrap_err().to_string();
        assert!(
            error.contains("不存在") || error.contains("结束"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn cancel_before_wait_rejects_immediately_without_polling() {
        let server = MockServer::start(Arc::new(base_mock)).await;
        let flow_id = unique_flow_id("cancel-before-wait");
        begin_with(flow_id.clone(), server.endpoints(), test_client())
            .await
            .unwrap();
        // 重复取消同样幂等
        cancel(&flow_id);
        cancel(&flow_id);
        let error = tokio::time::timeout(Duration::from_secs(1), wait(&flow_id))
            .await
            .expect("取消后的 wait 不应等待")
            .unwrap_err()
            .to_string();
        assert!(error.contains("登录已取消"), "{error}");
        assert_eq!(server.count_path("/login/token"), 0);
        // 流程已被 wait 清理，再次取消仍是幂等空操作
        cancel(&flow_id);
        let again = wait(&flow_id).await.unwrap_err().to_string();
        assert!(
            again.contains("不存在") || again.contains("结束"),
            "{again}"
        );
    }

    #[tokio::test]
    async fn cancel_during_polling_wakes_wait_promptly() {
        let server = MockServer::start(mock_with(|request| {
            (request.path == "/login/token")
                .then(|| MockResponse::json(400, r#"{"error":"authorization_pending"}"#))
        }))
        .await;
        let flow_id = unique_flow_id("cancel-polling");
        begin_with(flow_id.clone(), server.endpoints(), test_client())
            .await
            .unwrap();
        let waiter_flow_id = flow_id.clone();
        let waiter = tokio::spawn(async move { wait(&waiter_flow_id).await });
        server.wait_for_requests("/login/token", 2).await;

        let cancelled_at = Instant::now();
        cancel(&flow_id);
        let result = tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .expect("wait 应在取消后立即唤醒")
            .unwrap();
        let error = result.unwrap_err().to_string();
        assert!(error.contains("登录已取消"), "{error}");
        assert!(
            cancelled_at.elapsed() < Duration::from_secs(1),
            "取消响应过慢：{:?}",
            cancelled_at.elapsed()
        );
        let again = wait(&flow_id).await.unwrap_err().to_string();
        assert!(
            again.contains("不存在") || again.contains("结束"),
            "{again}"
        );
    }

    #[tokio::test]
    async fn second_wait_on_same_flow_is_rejected() {
        let server = MockServer::start(mock_with(|request| {
            (request.path == "/login/token")
                .then(|| MockResponse::json(400, r#"{"error":"authorization_pending"}"#))
        }))
        .await;
        let flow_id = unique_flow_id("double-wait");
        begin_with(flow_id.clone(), server.endpoints(), test_client())
            .await
            .unwrap();
        let waiter_flow_id = flow_id.clone();
        let first = tokio::spawn(async move { wait(&waiter_flow_id).await });
        server.wait_for_requests("/login/token", 1).await;

        let second = wait(&flow_id).await.unwrap_err().to_string();
        assert!(second.contains("已在等待"), "{second}");

        cancel(&flow_id);
        let error = tokio::time::timeout(Duration::from_secs(2), first)
            .await
            .expect("旧 wait 应结束")
            .unwrap()
            .unwrap_err()
            .to_string();
        assert!(error.contains("登录已取消"), "{error}");
    }

    #[tokio::test]
    async fn slow_down_increases_interval_without_failing() {
        let token_calls = Arc::new(AtomicUsize::new(0));
        let calls = token_calls.clone();
        let server = MockServer::start(mock_with(move |request| {
            if request.path != "/login/token" {
                return None;
            }
            let count = calls.fetch_add(1, Ordering::SeqCst);
            Some(if count == 0 {
                MockResponse::json(400, r#"{"error":"slow_down"}"#)
            } else {
                MockResponse::json(400, r#"{"error":"authorization_pending"}"#)
            })
        }))
        .await;
        let flow_id = unique_flow_id("slow-down");
        begin_with(flow_id.clone(), server.endpoints(), test_client())
            .await
            .unwrap();
        let waiter_flow_id = flow_id.clone();
        let waiter = tokio::spawn(async move { wait(&waiter_flow_id).await });

        // 首次轮询（约 50ms）收到 slow_down，此后轮询间隔增加 5 秒
        server.wait_for_requests("/login/token", 1).await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(!waiter.is_finished(), "slow_down 后不应立即判失败");
        assert_eq!(
            server.count_path("/login/token"),
            1,
            "slow_down 后应退避，不应继续高速轮询"
        );

        cancel(&flow_id);
        let error = tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .expect("取消应唤醒退避中的 wait")
            .unwrap()
            .unwrap_err()
            .to_string();
        assert!(error.contains("登录已取消"), "{error}");
        assert_eq!(token_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn rebegin_same_flow_id_cancels_old_wait_and_keeps_new_flow() {
        let device_calls = Arc::new(AtomicUsize::new(0));
        let counter = device_calls.clone();
        let server = MockServer::start(Arc::new(move |request: &MockRequest| {
            match request.path.as_str() {
                "/login/devicecode" => {
                    let index = counter.fetch_add(1, Ordering::SeqCst);
                    MockResponse::ok(
                        serde_json::json!({
                            "device_code": format!("device-code-{index}"),
                            "user_code": format!("CODE-{index}"),
                            "verification_uri": "https://microsoft.com/devicelogin",
                            "expires_in": 900,
                            "interval": 0,
                        })
                        .to_string(),
                    )
                }
                "/login/token" => {
                    let form = request.form();
                    match form.get("device_code").map(String::as_str) {
                        Some("device-code-0") => {
                            MockResponse::json(400, r#"{"error":"authorization_pending"}"#)
                        }
                        Some("device-code-1") => MockResponse::ok(ms_tokens_json(
                            MS_ACCESS_TOKEN,
                            Some(MS_REFRESH_TOKEN),
                        )),
                        _ => MockResponse::json(400, r#"{"error":"bad_verification_code"}"#),
                    }
                }
                _ => base_mock(request),
            }
        }))
        .await;

        let flow_id = unique_flow_id("rebind");
        let first_device = begin_with(flow_id.clone(), server.endpoints(), test_client())
            .await
            .unwrap();
        assert_eq!(first_device.user_code, "CODE-0");

        let old_flow_id = flow_id.clone();
        let old_wait = tokio::spawn(async move { wait(&old_flow_id).await });
        server.wait_for_requests("/login/token", 1).await;

        // 同一 flow_id 重新开始：旧流程被取消，新流程接管该 id
        let second_device = begin_with(flow_id.clone(), server.endpoints(), test_client())
            .await
            .unwrap();
        assert_eq!(second_device.user_code, "CODE-1");

        let old_error = tokio::time::timeout(Duration::from_secs(2), old_wait)
            .await
            .expect("旧 wait 应在重新 begin 后结束")
            .unwrap()
            .unwrap_err()
            .to_string();
        assert!(old_error.contains("登录已取消"), "{old_error}");

        // 旧 wait 的清理守卫不能把新流程从映射中删掉
        let login = tokio::time::timeout(Duration::from_secs(2), wait(&flow_id))
            .await
            .expect("新流程应能完成")
            .unwrap();
        assert_eq!(login.name, "Notch");
        assert_eq!(login.access_token, MC_ACCESS_TOKEN);
    }

    // | 超时与过期 |

    #[tokio::test]
    async fn flow_expires_when_device_code_lifetime_ends() {
        let token_calls = Arc::new(AtomicUsize::new(0));
        let calls = token_calls.clone();
        let server = MockServer::start(Arc::new(move |request: &MockRequest| {
            match request.path.as_str() {
                "/login/devicecode" => MockResponse::ok(device_code_json(1, 0)),
                "/login/token" => {
                    calls.fetch_add(1, Ordering::SeqCst);
                    MockResponse::json(400, r#"{"error":"authorization_pending"}"#)
                }
                _ => base_mock(request),
            }
        }))
        .await;
        let flow_id = unique_flow_id("expires");
        let device = begin_with(flow_id.clone(), server.endpoints(), test_client())
            .await
            .unwrap();
        assert_eq!(device.expires_in, 1);

        let error = wait(&flow_id).await.unwrap_err().to_string();
        assert!(error.contains("过期"), "{error}");
        assert!(token_calls.load(Ordering::SeqCst) >= 1);
        // 出错后流程已清理
        let again = wait(&flow_id).await.unwrap_err().to_string();
        assert!(
            again.contains("不存在") || again.contains("结束"),
            "{again}"
        );
    }

    #[tokio::test]
    async fn request_timeout_is_reported_as_timeout() {
        let server = MockServer::start(Arc::new(|request: &MockRequest| {
            if request.path == "/login/devicecode" {
                MockResponse::ok(device_code_json(900, 5)).delayed(Duration::from_millis(1500))
            } else {
                base_mock(request)
            }
        }))
        .await;
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(200))
            .build()
            .unwrap();
        let error = begin_with(unique_flow_id("timeout"), server.endpoints(), client)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("超时"), "{error}");
    }

    // | 错误映射 |

    #[tokio::test]
    async fn terminal_token_errors_are_mapped() {
        let declined = wait_error_for_token_response(
            400,
            r#"{"error":"authorization_declined","error_description":"The user declined the authorization."}"#,
        )
        .await;
        assert!(declined.contains("拒绝"), "{declined}");

        let expired = wait_error_for_token_response(400, r#"{"error":"expired_token"}"#).await;
        assert!(expired.contains("过期"), "{expired}");

        let invalid_grant = wait_error_for_token_response(
            400,
            r#"{"error":"invalid_grant","error_codes":[70019],"error_description":"AADSTS70019: Verification code expired."}"#,
        )
        .await;
        assert!(invalid_grant.contains("过期"), "{invalid_grant}");

        let bad_code = wait_error_for_token_response(
            400,
            r#"{"error":"bad_verification_code","error_description":"AADSTS70016 thing"}"#,
        )
        .await;
        assert!(
            bad_code.contains("无效") || bad_code.contains("过期"),
            "{bad_code}"
        );

        let unknown = wait_error_for_token_response(
            400,
            r#"{"error":"server_error","error_description":"something odd"}"#,
        )
        .await;
        assert!(unknown.contains("server_error"), "{unknown}");
        assert!(unknown.contains("something odd"), "{unknown}");
        assert!(unknown.contains("HTTP 400"), "{unknown}");

        // 非 JSON 错误体不回显原文
        let raw = wait_error_for_token_response(500, "RAW-BODY-SHOULD-NOT-LEAK").await;
        assert!(raw.contains("HTTP 500"), "{raw}");
        assert!(!raw.contains("RAW-BODY-SHOULD-NOT-LEAK"), "{raw}");
    }

    #[tokio::test]
    async fn xsts_errors_are_mapped_to_actionable_messages() {
        assert!(xsts_error_message(2148916233).contains("Xbox 账号"));
        assert!(xsts_error_message(2148916235).contains("国家或地区"));
        assert!(xsts_error_message(2148916236).contains("年龄验证"));
        assert!(xsts_error_message(2148916237).contains("年龄验证"));
        assert!(xsts_error_message(2148916238).contains("家庭组"));
        assert!(xsts_error_message(12345).contains("12345"));

        let error = wait_error_with(mock_with(|request| {
            (request.path == "/xsts/xsts/authorize").then(|| {
                MockResponse::json(
                    401,
                    r#"{"Identity":"0","XErr":2148916233,"Message":"The account doesn't have an Xbox account.","Redirect":"https://www.xbox.com/"}"#,
                )
            })
        }))
        .await;
        assert!(error.contains("Xbox 账号"), "{error}");
        assert!(!error.contains(MS_ACCESS_TOKEN), "{error}");
        assert!(!error.contains(XBL_TOKEN), "{error}");
        assert!(!error.contains(XSTS_TOKEN), "{error}");
    }

    #[tokio::test]
    async fn minecraft_ownership_profile_and_token_errors_are_reported() {
        // mcstore 无条目且档案也不存在 → 判定未拥有游戏
        let no_ownership = wait_error_with(mock_with(|request| {
            if request.path == "/mc/entitlements/mcstore" {
                return Some(MockResponse::ok(r#"{"items":[]}"#));
            }
            if request.path == "/mc/minecraft/profile" {
                return Some(MockResponse::json(404, "{}"));
            }
            None
        }))
        .await;
        assert!(no_ownership.contains("未拥有"), "{no_ownership}");
        assert!(no_ownership.contains("Minecraft"), "{no_ownership}");

        let profile_missing = wait_error_with(mock_with(|request| {
            (request.path == "/mc/minecraft/profile").then(|| MockResponse::json(404, "{}"))
        }))
        .await;
        assert!(
            profile_missing.contains("Minecraft 档案"),
            "{profile_missing}"
        );

        let unauthorized_profile = wait_error_with(mock_with(|request| {
            (request.path == "/mc/minecraft/profile").then(|| MockResponse::json(401, "{}"))
        }))
        .await;
        assert!(
            unauthorized_profile.contains("登录凭证无效"),
            "{unauthorized_profile}"
        );

        let missing_refresh = wait_error_with(mock_with(|request| {
            (request.path == "/login/token")
                .then(|| MockResponse::ok(ms_tokens_json(MS_ACCESS_TOKEN, None)))
        }))
        .await;
        assert!(missing_refresh.contains("刷新令牌"), "{missing_refresh}");

        let xbl_failure = wait_error_with(mock_with(|request| {
            (request.path == "/xbl/user/authenticate").then(|| {
                MockResponse::json(
                    401,
                    r#"{"error":"invalid_grant","errorMessage":"Invalid RpsTicket"}"#,
                )
            })
        }))
        .await;
        assert!(xbl_failure.contains("Xbox Live 认证失败"), "{xbl_failure}");
        assert!(xbl_failure.contains("Invalid RpsTicket"), "{xbl_failure}");

        let mc_login_failure = wait_error_with(mock_with(|request| {
            (request.path == "/mc/authentication/login_with_xbox").then(|| {
                MockResponse::json(
                    401,
                    r#"{"error":"Unauthorized","errorMessage":"Invalid identity token"}"#,
                )
            })
        }))
        .await;
        assert!(
            mc_login_failure.contains("Minecraft 登录失败"),
            "{mc_login_failure}"
        );
    }

    #[tokio::test]
    async fn empty_entitlements_with_available_profile_is_accepted() {
        // mcstore 为空但档案接口可用（例如 Game Pass）时不应误拒
        let server = MockServer::start(mock_with(|request| {
            (request.path == "/mc/entitlements/mcstore")
                .then(|| MockResponse::ok(r#"{"items":[]}"#))
        }))
        .await;
        let flow_id = unique_flow_id("game-pass");
        begin_with(flow_id.clone(), server.endpoints(), test_client())
            .await
            .unwrap();
        let login = wait(&flow_id).await.unwrap();
        assert_eq!(login.name, "Notch");
        assert_eq!(login.access_token, MC_ACCESS_TOKEN);
        assert_eq!(login.uuid, PROFILE_UUID_DASHED);
    }

    // | 刷新 |

    #[tokio::test]
    async fn refresh_rotates_refresh_token_and_reuses_exchange_chain() {
        let server = MockServer::start(mock_with(|request| {
            (request.path == "/login/token").then(|| {
                MockResponse::ok(
                    serde_json::json!({
                        "token_type": "Bearer",
                        "scope": "XboxLive.signin offline_access",
                        "expires_in": 3600,
                        "access_token": "ms-access-token-refreshed",
                        "refresh_token": "ms-refresh-token-rotated",
                    })
                    .to_string(),
                )
            })
        }))
        .await;

        let login = refresh_with("old-refresh-token", server.endpoints(), test_client())
            .await
            .unwrap();
        assert_eq!(login.uuid, PROFILE_UUID_DASHED);
        assert_eq!(login.name, "Notch");
        assert_eq!(login.xuid, "9876543210987654");
        assert_eq!(login.access_token, MC_ACCESS_TOKEN);
        assert_eq!(login.refresh_token, "ms-refresh-token-rotated");
        assert_eq!(login.skin_url.as_deref(), Some(PROFILE_SKIN_URL));
        assert_eq!(login.skin_model.as_deref(), Some("alex"));

        let requests = server.requests();
        let token_request = requests
            .iter()
            .find(|request| request.path == "/login/token")
            .expect("应调用令牌端点");
        let form = token_request.form();
        assert_eq!(
            form.get("client_id").map(String::as_str),
            Some(TEST_CLIENT_ID)
        );
        assert_eq!(
            form.get("grant_type").map(String::as_str),
            Some("refresh_token")
        );
        assert_eq!(
            form.get("refresh_token").map(String::as_str),
            Some("old-refresh-token")
        );
        assert_eq!(form.get("scope").map(String::as_str), Some(SCOPE));

        let xbl_request = requests
            .iter()
            .find(|request| request.path == "/xbl/user/authenticate")
            .expect("应完成 Xbox Live 认证");
        let xbl_body = xbl_request.json();
        assert_eq!(
            xbl_body["Properties"]["RpsTicket"],
            "d=ms-access-token-refreshed"
        );
    }

    #[tokio::test]
    async fn refresh_keeps_old_refresh_token_when_response_omits_it() {
        let server = MockServer::start(mock_with(|request| {
            (request.path == "/login/token")
                .then(|| MockResponse::ok(ms_tokens_json(MS_ACCESS_TOKEN, None)))
        }))
        .await;
        let login = refresh_with("old-refresh-token", server.endpoints(), test_client())
            .await
            .unwrap();
        assert_eq!(login.refresh_token, "old-refresh-token");
        assert_eq!(login.access_token, MC_ACCESS_TOKEN);
    }

    #[tokio::test]
    async fn refresh_reports_revoked_or_missing_refresh_token() {
        let server = MockServer::start(mock_with(|request| {
            (request.path == "/login/token").then(|| {
                MockResponse::json(
                    400,
                    r#"{"error":"invalid_grant","error_description":"AADSTS70008: The refresh token has expired."}"#,
                )
            })
        }))
        .await;
        let error = refresh_with("stale-refresh-token", server.endpoints(), test_client())
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("重新登录"), "{error}");
        assert!(error.contains("过期") || error.contains("撤销"), "{error}");

        let error = refresh_with("   ", Endpoints::default(), test_client())
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("刷新令牌"), "{error}");

        let server = MockServer::start(mock_with(|request| {
            (request.path == "/login/token").then(|| {
                MockResponse::json(
                    400,
                    r#"{"error":"server_error","error_description":"temporary outage"}"#,
                )
            })
        }))
        .await;
        let error = refresh_with("some-token", server.endpoints(), test_client())
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("刷新 Microsoft 登录令牌失败"), "{error}");
        assert!(error.contains("server_error"), "{error}");
    }

    // | 档案解析与错误解析 |

    #[test]
    fn summarize_profile_prefers_active_skin_and_maps_variants() {
        let classic = summarize_profile(&profile_with_skins(serde_json::json!([
            { "state": "INACTIVE", "url": "http://textures.minecraft.net/texture/inactive", "variant": "SLIM" },
            { "state": "ACTIVE", "url": "http://textures.minecraft.net/texture/active", "variant": "CLASSIC" },
        ])))
        .unwrap();
        assert_eq!(classic.uuid, PROFILE_UUID_DASHED);
        assert_eq!(classic.name, "Steve");
        assert_eq!(
            classic.skin_url.as_deref(),
            Some("http://textures.minecraft.net/texture/active")
        );
        assert_eq!(classic.skin_model.as_deref(), Some("steve"));

        let slim = summarize_profile(&profile_with_skins(serde_json::json!([
            { "state": "ACTIVE", "url": "http://textures.minecraft.net/texture/slim", "variant": "slim" },
        ])))
        .unwrap();
        assert_eq!(slim.skin_model.as_deref(), Some("alex"));

        let fallback = summarize_profile(&profile_with_skins(serde_json::json!([
            { "state": "INACTIVE", "url": "http://textures.minecraft.net/texture/only", "variant": "CLASSIC" },
        ])))
        .unwrap();
        assert_eq!(
            fallback.skin_url.as_deref(),
            Some("http://textures.minecraft.net/texture/only")
        );
        assert_eq!(fallback.skin_model.as_deref(), Some("steve"));

        let none = summarize_profile(&profile_with_skins(serde_json::json!([]))).unwrap();
        assert_eq!(none.uuid, PROFILE_UUID_DASHED);
        assert_eq!(none.skin_url, None);
        assert_eq!(none.skin_model, None);

        let unknown_variant = summarize_profile(&profile_with_skins(serde_json::json!([
            { "state": "ACTIVE", "url": "http://textures.minecraft.net/texture/odd", "variant": "OTHER" },
        ])))
        .unwrap();
        assert_eq!(
            unknown_variant.skin_url.as_deref(),
            Some("http://textures.minecraft.net/texture/odd")
        );
        assert_eq!(unknown_variant.skin_model, None);
    }

    #[test]
    fn summarize_profile_rejects_invalid_or_missing_uuid_and_name() {
        let bad_uuid: McProfile = serde_json::from_value(serde_json::json!({
            "id": "not-a-uuid",
            "name": "Steve",
            "skins": [],
        }))
        .unwrap();
        let error = summarize_profile(&bad_uuid).err().unwrap().to_string();
        assert!(error.contains("UUID"), "{error}");

        let no_id: McProfile = serde_json::from_value(serde_json::json!({
            "id": "   ",
            "name": "Steve",
        }))
        .unwrap();
        let error = summarize_profile(&no_id).err().unwrap().to_string();
        assert!(error.contains("UUID"), "{error}");

        let no_name: McProfile = serde_json::from_value(serde_json::json!({
            "id": "069a79f444e94726a5befca90e38aaf5",
            "name": "  ",
            "skins": [],
        }))
        .unwrap();
        let error = summarize_profile(&no_name).err().unwrap().to_string();
        assert!(error.contains("角色名"), "{error}");
    }

    #[test]
    fn oauth_error_parsing_and_expiry_detection() {
        let expired = parse_oauth_error(
            r#"{"error":"invalid_grant","error_codes":[70019],"error_description":"AADSTS70019: Verification code expired."}"#,
        );
        assert_eq!(expired.error, "invalid_grant");
        assert!(expired.error_codes.contains(&70019));
        assert!(is_expired_oauth_error(&expired));

        let described = parse_oauth_error(
            r#"{"error":"invalid_grant","error_description":"AADSTS70019: Verification code expired."}"#,
        );
        assert!(is_expired_oauth_error(&described));

        let declined = parse_oauth_error(r#"{"error":"authorization_declined"}"#);
        assert_eq!(declined.error, "authorization_declined");
        assert!(!is_expired_oauth_error(&declined));

        // 非 JSON 响应不把原文塞进错误详情
        let plain = parse_oauth_error("RAW-BODY-SHOULD-NOT-LEAK");
        assert!(plain.error.is_empty());
        assert!(plain.error_description.is_none());
        let described = describe_oauth_error(&plain, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(described, "HTTP 500 Internal Server Error");
        assert!(!described.contains("RAW-BODY"));

        // null 字段不会破坏解析
        let nulls =
            parse_oauth_error(r#"{"error":null,"error_description":null,"error_codes":null}"#);
        assert!(nulls.error.is_empty());
        assert!(nulls.error_description.is_none());
        assert!(nulls.error_codes.is_empty());
    }

    #[test]
    fn error_detail_truncation_and_api_failure_describer() {
        let long = "x".repeat(MAX_ERROR_DETAIL_CHARS + 50);
        let truncated = truncate_chars(&long, MAX_ERROR_DETAIL_CHARS);
        assert_eq!(truncated.chars().count(), MAX_ERROR_DETAIL_CHARS + 1);
        assert!(truncated.ends_with('…'));

        let api = describe_api_failure(
            r#"{"error":"Unauthorized","errorMessage":"Invalid identity token"}"#,
            StatusCode::UNAUTHORIZED,
        );
        assert!(api.contains("Invalid identity token"), "{api}");
        assert!(api.contains("HTTP 401"), "{api}");

        let unknown = describe_api_failure("RAW-BODY-SECRET", StatusCode::BAD_GATEWAY);
        assert_eq!(unknown, "HTTP 502 Bad Gateway");
    }
}
