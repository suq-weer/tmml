//! Yggdrasil（authlib-injector）皮肤站供应商与认证协议。
//!
//! 设计要点：
//!
//! - **内置 + 自定义供应商**：LittleSkin 作为内置供应商永远排在列表第一位，不入盘；
//!   自定义供应商只把业务字段（`id` / `name` / `apiUrl` / `description`）保存到
//!   `<config>/yggdrasil_providers.json`，采用“同目录临时文件 + 同步 + 原子替换”，
//!   读写全程由进程内互斥锁串行化，任何一步失败都不会留下半截文件。
//! - **图标主站发现与缓存边界**：图标只从供应商 API 地址的**同源 HTTPS 主站**发现
//!   （HTML `<link rel="icon">`，回退 `/favicon.ico`），只允许同源 HTTPS 重定向，
//!   只接受有大小上限的栅格图片（PNG / JPEG / GIF / WebP / ICO，校验魔数；拒绝 SVG /
//!   HTML）。图标以 data URL 形式缓存在 `<config>/yggdrasil_icons/<id>.json`，带 TTL、
//!   文件大小与 data URL 校验边界；读取时只返回“仍存在的供应商”的缓存。图标拉取在
//!   锁外进行，写缓存前在锁内重新确认供应商仍存在且 `apiUrl` 未变，因此并发删除
//!   （或删除后迟到的图标请求）不可能复活缓存；删除供应商时在同一临界区内清理图标。
//! - **Yggdrasil 协议**：`authenticate` / `refresh` / `invalidate` / 玩家档案元数据；
//!   所有请求仅 HTTPS、带超时，认证 / 刷新 / 档案请求**不跟随任何重定向**；错误与
//!   日志绝不包含密码、访问令牌或客户端令牌，也不回显皮肤站响应体。
//! - **皮肤元数据**：皮肤 URL 只接受 HTTPS 且不带凭据的地址；手臂模型按 App 约定
//!   归一化为 `steve`（Yggdrasil `default` / `classic`）或 `alex`（Yggdrasil `slim`）。

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, bail, Context, Result};
use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
    Engine as _,
};
use futures_util::future::join_all;
use reqwest::{redirect::Policy, Client, StatusCode, Url};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

mod icons;
#[cfg(test)]
mod tests;

/// 内置 LittleSkin 供应商的稳定标识。
pub const LITTLESKIN_ID: &str = "littleskin";
/// 内置 LittleSkin 的 Yggdrasil API 地址（规范化后）。
pub const LITTLESKIN_API_URL: &str = "https://littleskin.cn/api/yggdrasil";
/// 内置 LittleSkin 的显示名称。
pub const LITTLESKIN_NAME: &str = "LittleSkin";

const PROVIDERS_FILE: &str = "yggdrasil_providers.json";
const ICONS_DIR: &str = "yggdrasil_icons";
const CONFIG_VERSION: u32 = 1;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const API_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const METADATA_TIMEOUT: Duration = Duration::from_secs(8);
const PROFILE_TIMEOUT: Duration = Duration::from_secs(6);

const MAX_API_URL_LEN: usize = 2048;
const MAX_NAME_CHARS: usize = 64;
const MAX_DESCRIPTION_CHARS: usize = 200;
const MAX_AUTH_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_PROFILE_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_METADATA_BYTES: usize = 256 * 1024;
const MAX_TEXTURE_VALUE_BYTES: usize = 64 * 1024;

// | 公开数据类型 |

/// 皮肤站供应商。JSON 采用 camelCase：`id` / `name` / `apiUrl` / `description` /
/// `builtIn` / `icon`（data URL，可选）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub api_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub built_in: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// 供应商 API 可用状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub id: String,
    pub reachable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
}

/// Yggdrasil 账号下的一个游戏角色及其皮肤元数据。
///
/// `skin_model` 统一为 App 约定的 `steve` / `alex`；无模型信息时为 `None`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YggProfile {
    pub uuid: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_model: Option<String>,
}

/// 一次皮肤站认证的结果。`Debug` 对令牌脱敏，避免被日志意外打印。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YggLogin {
    pub access_token: String,
    pub client_token: String,
    pub profiles: Vec<YggProfile>,
}

impl std::fmt::Debug for YggLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("YggLogin")
            .field("access_token", &"<redacted>")
            .field("client_token", &"<redacted>")
            .field("profiles", &self.profiles)
            .finish()
    }
}

// | 持久化与并发边界 |

static STORE_LOCK: Mutex<()> = Mutex::new(());

fn lock_store() -> MutexGuard<'static, ()> {
    // 锁内只做本模块的短临界区操作；即使之前某次 panic 毒化了锁，也继续使用内部数据。
    STORE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn default_store() -> Result<Store> {
    Ok(Store::new(crate::appfile::dirs::config()?))
}

#[derive(Debug, Clone)]
struct Store {
    root: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredProvider {
    id: String,
    name: String,
    api_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProviderFile {
    version: u32,
    #[serde(default)]
    providers: Vec<StoredProvider>,
}

fn valid_provider_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn builtin_provider(icon: Option<String>) -> Provider {
    Provider {
        id: LITTLESKIN_ID.to_owned(),
        name: LITTLESKIN_NAME.to_owned(),
        api_url: LITTLESKIN_API_URL.to_owned(),
        description: Some("LittleSkin 皮肤站（内置）".to_owned()),
        built_in: true,
        icon,
    }
}

fn validate_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        bail!("请填写皮肤站名称");
    }
    if name.chars().count() > MAX_NAME_CHARS {
        bail!("皮肤站名称不能超过 {} 个字符", MAX_NAME_CHARS);
    }
    if name.chars().any(char::is_control) {
        bail!("皮肤站名称包含无效字符");
    }
    Ok(name.to_owned())
}

fn normalize_description(raw: Option<String>) -> Result<Option<String>> {
    let Some(text) = raw else {
        return Ok(None);
    };
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > MAX_DESCRIPTION_CHARS {
        bail!("皮肤站描述不能超过 {} 个字符", MAX_DESCRIPTION_CHARS);
    }
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        bail!("皮肤站描述包含无效字符");
    }
    Ok(Some(text.to_owned()))
}

/// 校验并规范化皮肤站 API 地址：仅允许 HTTPS；不允许内嵌账号密码、query 或
/// fragment；去除尾部斜杠。返回的字符串可直接拼接 Yggdrasil 端点。
pub fn normalize_api_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("请填写皮肤站 API 地址");
    }
    if trimmed.len() > MAX_API_URL_LEN {
        bail!("皮肤站 API 地址过长");
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("皮肤站 API 地址包含无效字符");
    }
    let mut url = Url::parse(trimmed).map_err(|_| anyhow!("无效的皮肤站 API 地址"))?;
    if url.scheme() != "https" {
        bail!("皮肤站 API 地址必须使用 HTTPS");
    }
    if url.host_str().is_none_or(str::is_empty) {
        bail!("无效的皮肤站 API 地址");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("皮肤站 API 地址不能包含账号密码信息");
    }
    if url.query().is_some() || url.fragment().is_some() {
        bail!("皮肤站 API 地址不能包含查询参数或片段");
    }
    url.set_query(None);
    url.set_fragment(None);
    let normalized = url.as_str().trim_end_matches('/').to_owned();
    if normalized.is_empty() || normalized == "https:" {
        bail!("无效的皮肤站 API 地址");
    }
    Ok(normalized)
}

/// `normalize_api_url` 的布尔版本，便于启动层直接判断某个地址能否安全交给
/// authlib-injector 使用。
pub fn is_safe_api_url(raw: &str) -> bool {
    normalize_api_url(raw).is_ok()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn endpoint(api_url: &str, path: &str) -> String {
    format!("{}/{}", api_url.trim_end_matches('/'), path.trim_start_matches('/'))
}

fn atomic_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(not(windows))]
    {
        fs::rename(from, to)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
        }
        let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
        // MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0x1 | 0x8) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
}

/// 同目录临时文件写完并 `sync_all` 后原子替换目标；替换前的任何失败都保留原文件。
fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("目标文件缺少父目录"))?;
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("data");
    let temporary = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        atomic_replace(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

impl Store {
    fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn providers_path(&self) -> PathBuf {
        self.root.join(PROVIDERS_FILE)
    }

    fn icons_dir(&self) -> PathBuf {
        self.root.join(ICONS_DIR)
    }

    /// 加载并校验自定义供应商配置；文件不存在视为空列表，损坏/非法配置显式报错，
    /// 避免后续写入把用户原有数据覆盖掉。
    fn load_custom(&self) -> Result<Vec<StoredProvider>> {
        let path = self.providers_path();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error).with_context(|| "读取皮肤站配置文件失败"),
        };
        let file: ProviderFile =
            serde_json::from_slice(&bytes).context("解析皮肤站配置文件失败")?;
        if file.version != CONFIG_VERSION {
            bail!("不支持的皮肤站配置版本: {}", file.version);
        }
        let mut seen_ids = HashSet::new();
        let mut seen_urls = HashSet::new();
        let mut custom = Vec::with_capacity(file.providers.len());
        for raw in file.providers {
            let id = raw.id.trim();
            if !valid_provider_id(id) || id == LITTLESKIN_ID {
                bail!("皮肤站配置中存在无效的供应商标识");
            }
            if !seen_ids.insert(id.to_owned()) {
                bail!("皮肤站配置中存在重复的供应商标识");
            }
            let name = validate_name(&raw.name).context("皮肤站配置中存在无效的供应商名称")?;
            let api_url =
                normalize_api_url(&raw.api_url).context("皮肤站配置中存在无效的 API 地址")?;
            if api_url == LITTLESKIN_API_URL || !seen_urls.insert(api_url.clone()) {
                bail!("皮肤站配置中存在重复的 API 地址");
            }
            let description = normalize_description(raw.description)
                .context("皮肤站配置中存在无效的供应商描述")?;
            custom.push(StoredProvider {
                id: id.to_owned(),
                name,
                api_url,
                description,
            });
        }
        Ok(custom)
    }

    fn save_custom(&self, providers: &[StoredProvider]) -> Result<()> {
        let file = ProviderFile {
            version: CONFIG_VERSION,
            providers: providers.to_vec(),
        };
        let bytes = serde_json::to_vec_pretty(&file).context("序列化皮肤站配置失败")?;
        atomic_write(&self.providers_path(), &bytes).context("保存皮肤站配置失败")
    }

    fn attach_icon(&self, provider: &mut Provider) {
        provider.icon = icons::read_cached_icon(&self.icons_dir(), provider, now_secs())
            .map(|cached| cached.data_url);
    }

    fn list_unlocked(&self) -> Result<Vec<Provider>> {
        let custom = self.load_custom()?;
        let mut providers = Vec::with_capacity(custom.len() + 1);
        let mut builtin = builtin_provider(None);
        self.attach_icon(&mut builtin);
        providers.push(builtin);
        for stored in custom {
            let mut provider = Provider {
                id: stored.id,
                name: stored.name,
                api_url: stored.api_url,
                description: stored.description,
                built_in: false,
                icon: None,
            };
            self.attach_icon(&mut provider);
            providers.push(provider);
        }
        Ok(providers)
    }

    fn provider_api_url_unlocked(&self, id: &str) -> Result<Option<String>> {
        if id == LITTLESKIN_ID {
            return Ok(Some(LITTLESKIN_API_URL.to_owned()));
        }
        if !valid_provider_id(id) {
            return Ok(None);
        }
        Ok(self
            .load_custom()?
            .into_iter()
            .find(|provider| provider.id == id)
            .map(|provider| provider.api_url))
    }

    fn find_unlocked(&self, id: &str) -> Result<Option<Provider>> {
        if id == LITTLESKIN_ID {
            let mut provider = builtin_provider(None);
            self.attach_icon(&mut provider);
            return Ok(Some(provider));
        }
        if !valid_provider_id(id) {
            return Ok(None);
        }
        let Some(stored) = self
            .load_custom()?
            .into_iter()
            .find(|provider| provider.id == id)
        else {
            return Ok(None);
        };
        let mut provider = Provider {
            id: stored.id,
            name: stored.name,
            api_url: stored.api_url,
            description: stored.description,
            built_in: false,
            icon: None,
        };
        self.attach_icon(&mut provider);
        Ok(Some(provider))
    }

    /// 校验、查重并原子落盘；不访问网络（图标由 [`Store::add`] 在锁外拉取）。
    fn insert_provider(
        &self,
        name: String,
        api_url: String,
        description: Option<String>,
    ) -> Result<Provider> {
        let name = validate_name(&name)?;
        let api_url = normalize_api_url(&api_url)?;
        let description = normalize_description(description)?;
        let _guard = lock_store();
        let mut custom = self.load_custom()?;
        if api_url == LITTLESKIN_API_URL
            || custom.iter().any(|provider| provider.api_url == api_url)
        {
            bail!("该皮肤站 API 地址已存在");
        }
        let provider = Provider {
            id: Uuid::new_v4().to_string(),
            name,
            api_url,
            description,
            built_in: false,
            icon: None,
        };
        custom.push(StoredProvider {
            id: provider.id.clone(),
            name: provider.name.clone(),
            api_url: provider.api_url.clone(),
            description: provider.description.clone(),
        });
        self.save_custom(&custom)?;
        Ok(provider)
    }

    /// 在锁内重新确认供应商仍存在且 API 地址一致后才写入图标缓存；
    /// 并发删除后迟到的图标拉取不会复活缓存。
    fn commit_icon(&self, id: &str, api_url: &str, data_url: &str) -> bool {
        if !icons::validate_icon_data_url(data_url) {
            return false;
        }
        let _guard = lock_store();
        let exists = matches!(self.provider_api_url_unlocked(id), Ok(Some(current)) if current == api_url);
        if !exists {
            return false;
        }
        match icons::write_cached_icon(&self.icons_dir(), id, api_url, data_url, now_secs()) {
            Ok(()) => true,
            Err(error) => {
                tracing::debug!(provider_id = id, "写入皮肤站图标缓存失败: {error}");
                false
            }
        }
    }

    async fn add(
        &self,
        name: String,
        api_url: String,
        description: Option<String>,
    ) -> Result<Provider> {
        let mut provider = self.insert_provider(name, api_url, description)?;
        // 图标拉取失败不影响添加；总耗时由 icons::discover_icon 的全局超时约束。
        if let Some(icon) = icons::discover_icon(&provider.api_url).await {
            if self.commit_icon(&provider.id, &provider.api_url, &icon) {
                provider.icon = Some(icon);
            }
        }
        tracing::info!(provider_id = %provider.id, "已添加皮肤站供应商");
        Ok(provider)
    }

    /// 批量删除自定义供应商：任一 id 触碰内置供应商或仍在 `in_use` 中则整批拒绝；
    /// 不存在的 id 幂等忽略；删除配置与清理图标在同一临界区内完成。
    fn remove(&self, ids: Vec<String>, in_use: &HashSet<String>) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let _guard = lock_store();
        let mut targets = Vec::new();
        let mut seen = HashSet::new();
        for id in ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            if id == LITTLESKIN_ID {
                bail!("内置皮肤站 LittleSkin 不能删除");
            }
            if !valid_provider_id(&id) {
                bail!("无效的皮肤站供应商标识");
            }
            if in_use.contains(&id) {
                bail!("该皮肤站仍被游戏档案使用，无法删除");
            }
            targets.push(id);
        }
        let custom = self.load_custom()?;
        let before = custom.len();
        let remaining: Vec<StoredProvider> = custom
            .into_iter()
            .filter(|provider| !seen.contains(&provider.id))
            .collect();
        if remaining.len() != before {
            self.save_custom(&remaining)?;
        }
        let icons_dir = self.icons_dir();
        for id in &targets {
            icons::remove_cached_icon(&icons_dir, id);
        }
        Ok(())
    }

    async fn probe(&self) -> Result<Vec<ProviderStatus>> {
        let providers = {
            let _guard = lock_store();
            self.list_unlocked()?
        };
        let client = build_client(PROBE_TIMEOUT, Policy::none())?;
        let futures = providers.iter().map(|provider| probe_one(&client, provider));
        Ok(join_all(futures).await)
    }

    async fn refresh_icons(&self, force: bool) -> Result<()> {
        let now = now_secs();
        let pending: Vec<Provider> = {
            let _guard = lock_store();
            self.list_unlocked()?
                .into_iter()
                .filter(|provider| {
                    if force {
                        return true;
                    }
                    match icons::read_cached_icon(&self.icons_dir(), provider, now) {
                        Some(cached) => !cached.fresh,
                        None => true,
                    }
                })
                .collect()
        };
        if pending.is_empty() {
            return Ok(());
        }
        let futures = pending.into_iter().map(|provider| async move {
            if let Some(icon) = icons::discover_icon(&provider.api_url).await {
                if self.commit_icon(&provider.id, &provider.api_url, &icon) {
                    tracing::debug!(provider_id = %provider.id, "已刷新皮肤站图标");
                }
            }
        });
        join_all(futures).await;
        Ok(())
    }
}

// | 公开供应商 API |

/// 列出全部供应商：内置 LittleSkin 在首位，随后是持久化的自定义供应商（保持添加顺序）。
pub fn list() -> Result<Vec<Provider>> {
    let store = default_store()?;
    let _guard = lock_store();
    store.list_unlocked()
}

/// 按 id 查找供应商；不存在返回 `Ok(None)`。
pub fn find(id: &str) -> Result<Option<Provider>> {
    let store = default_store()?;
    let _guard = lock_store();
    store.find_unlocked(id)
}

/// 按 id 获取供应商；不存在时返回错误。
pub fn get(id: &str) -> Result<Provider> {
    find(id)?.ok_or_else(|| anyhow!("皮肤站供应商不存在或已被删除"))
}

/// 添加自定义供应商并立即持久化。图标从 API 同源主站尽力发现并缓存；
/// 图标失败不会导致添加失败（返回的 `icon` 为 `None`）。
pub async fn add(name: String, api_url: String, description: Option<String>) -> Result<Provider> {
    default_store()?.add(name, api_url, description).await
}

/// 探测全部供应商的 API 可达性（并发、5 秒超时、不跟随重定向）。
pub async fn probe() -> Result<Vec<ProviderStatus>> {
    default_store()?.probe().await
}

/// 批量删除自定义供应商。`in_use` 中的 id 与内置供应商不可删除；任一被阻止则整批拒绝。
/// 不存在的 id 幂等忽略；并发调用由存储锁串行化。
pub fn remove(ids: Vec<String>, in_use: &HashSet<String>) -> Result<()> {
    default_store()?.remove(ids, in_use)
}

/// 尽力刷新缺失或过期的供应商图标（包括内置 LittleSkin）。`force = true` 时忽略 TTL。
/// 单个图标失败只记录调试日志，不使整体失败；并发删除后迟到的结果不会写入缓存。
pub async fn refresh_icons(force: bool) -> Result<()> {
    default_store()?.refresh_icons(force).await
}

// | HTTP 基础设施 |

/// 构建仅 HTTPS 的客户端。`redirect` 由调用方指定：认证类请求一律 [`Policy::none`]。
fn build_client(timeout: Duration, redirect: Policy) -> Result<Client> {
    Client::builder()
        .timeout(timeout)
        .connect_timeout(CONNECT_TIMEOUT.min(timeout))
        .redirect(redirect)
        .https_only(true)
        .user_agent(format!("tmml/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| anyhow!("初始化网络客户端失败"))
}

/// 元数据请求允许重定向，但只允许继续跳到 HTTPS 地址（不降级），最多 3 次。
fn https_only_redirect_policy(max: usize) -> Policy {
    Policy::custom(move |attempt| {
        if attempt.previous().len() >= max {
            return attempt.error("too many redirects");
        }
        let url = attempt.url();
        if url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
        {
            attempt.follow()
        } else {
            attempt.error("redirect not allowed")
        }
    })
}

async fn read_limited(mut resp: reqwest::Response, limit: usize, what: &str) -> Result<Vec<u8>> {
    if let Some(length) = resp.content_length() {
        if length > limit as u64 {
            bail!("{what}过大");
        }
    }
    let mut data = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if data.len().saturating_add(chunk.len()) > limit {
                    bail!("{what}过大");
                }
                data.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(error) => {
                tracing::debug!(error = %error, "读取皮肤站响应失败");
                bail!("读取{what}失败");
            }
        }
    }
    Ok(data)
}

// | API 元数据 |

/// 获取 Yggdrasil API Root 元数据（JSON 对象）。请求仅 HTTPS，允许重定向到 HTTPS。
#[allow(dead_code)] // 供启动层按需解析元数据；prefetch_metadata 直接编码原始响应字节。
pub async fn fetch_metadata(api_url: &str) -> Result<serde_json::Value> {
    fetch_metadata_raw(api_url).await.map(|(_, value)| value)
}

/// 获取 API Root 元数据并把**原始响应字节**编码为标准 Base64（无换行），
/// 供 authlib-injector 的 `-Dauthlibinjector.yggdrasil.prefetched=<base64>` 使用。
/// 任何失败都返回 `Err`，不会返回半截数据。
pub async fn prefetch_metadata(api_url: &str) -> Result<String> {
    fetch_metadata_raw(api_url)
        .await
        .map(|(bytes, _)| STANDARD.encode(bytes))
}

async fn fetch_metadata_raw(api_url: &str) -> Result<(Vec<u8>, serde_json::Value)> {
    let api_url = normalize_api_url(api_url).context("皮肤站 API 地址无效")?;
    let client = build_client(METADATA_TIMEOUT, https_only_redirect_policy(3))?;
    let resp = client
        .get(&api_url)
        .header(reqwest::header::ACCEPT, "application/json")
        .timeout(METADATA_TIMEOUT)
        .send()
        .await
        .map_err(|error| {
            tracing::debug!(error = %error, "获取皮肤站元数据请求失败");
            anyhow!("无法连接皮肤站，请检查网络或稍后再试")
        })?;
    let status = resp.status();
    if !status.is_success() {
        return Err(metadata_error(status));
    }
    let bytes = read_limited(resp, MAX_METADATA_BYTES, "皮肤站元数据").await?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("皮肤站元数据不是有效的 JSON"))?;
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("皮肤站元数据格式无效"))?;
    validate_metadata_object(object)?;
    Ok((bytes, value))
}

fn validate_metadata_object(object: &serde_json::Map<String, serde_json::Value>) -> Result<()> {
    if let Some(meta) = object.get("meta") {
        if !meta.is_object() {
            bail!("皮肤站元数据格式无效");
        }
    }
    if let Some(domains) = object.get("skinDomains") {
        let domains = domains
            .as_array()
            .ok_or_else(|| anyhow!("皮肤站元数据格式无效"))?;
        if domains.iter().any(|domain| !domain.is_string()) {
            bail!("皮肤站元数据格式无效");
        }
    }
    if let Some(key) = object.get("signaturePublickey") {
        if !key.is_string() {
            bail!("皮肤站元数据格式无效");
        }
    }
    if !object
        .keys()
        .any(|key| matches!(key.as_str(), "meta" | "skinDomains" | "signaturePublickey"))
    {
        bail!("皮肤站元数据缺少必要字段");
    }
    Ok(())
}

fn metadata_error(status: StatusCode) -> anyhow::Error {
    let code = status.as_u16();
    match code {
        300..=399 => anyhow!("皮肤站元数据请求被重定向到不受信任的地址，已拒绝"),
        401 | 403 => anyhow!("皮肤站拒绝访问元数据（HTTP {code}）"),
        404 => anyhow!("皮肤站 API 地址不存在（HTTP 404）"),
        429 => anyhow!("请求过于频繁，请稍后再试"),
        _ => anyhow!("获取皮肤站元数据失败（HTTP {code}）"),
    }
}

// | Yggdrasil 认证 / 刷新 / 注销 |

/// 使用账号密码向皮肤站认证，返回访问令牌与可用角色列表（含皮肤元数据）。
///
/// 请求不会跟随任何重定向；错误与日志不包含密码或令牌。
pub async fn authenticate(provider: &Provider, account: &str, password: &str) -> Result<YggLogin> {
    let api_url = normalize_api_url(&provider.api_url).context("皮肤站 API 地址无效")?;
    let account = account.trim();
    if account.is_empty() || password.is_empty() {
        bail!("请输入皮肤站账号和密码");
    }
    let client = build_client(API_TIMEOUT, Policy::none())?;
    authenticate_with_client(&client, &api_url, &provider.id, account, password).await
}

#[derive(Serialize)]
struct Agent<'a> {
    name: &'a str,
    version: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthenticateRequest<'a> {
    agent: Agent<'a>,
    username: &'a str,
    password: &'a str,
    client_token: &'a str,
    request_user: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthResponse {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    client_token: Option<String>,
    #[serde(default)]
    selected_profile: Option<RawProfile>,
    #[serde(default)]
    available_profiles: Vec<RawProfile>,
}

#[derive(Deserialize, Clone, Default)]
struct RawProfile {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    properties: Vec<RawProperty>,
}

#[derive(Deserialize, Clone, Default)]
struct RawProperty {
    #[serde(default)]
    name: String,
    #[serde(default)]
    value: String,
}

async fn authenticate_with_client(
    client: &Client,
    api_url: &str,
    provider_id: &str,
    account: &str,
    password: &str,
) -> Result<YggLogin> {
    let client_token = Uuid::new_v4().simple().to_string();
    let payload = AuthenticateRequest {
        agent: Agent {
            name: "Minecraft",
            version: 1,
        },
        username: account,
        password,
        client_token: &client_token,
        request_user: false,
    };
    let url = endpoint(api_url, "authserver/authenticate");
    let resp = client
        .post(&url)
        .header(reqwest::header::ACCEPT, "application/json")
        .json(&payload)
        .send()
        .await
        .map_err(|error| {
            tracing::debug!(provider_id, error = %error, "皮肤站认证请求失败");
            anyhow!("无法连接皮肤站，请检查网络或稍后再试")
        })?;
    let status = resp.status();
    if !status.is_success() {
        return Err(auth_error(status));
    }
    let bytes = read_limited(resp, MAX_AUTH_RESPONSE_BYTES, "认证响应").await?;
    let parsed: AuthResponse =
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("解析皮肤站认证响应失败"))?;
    let access_token = parsed.access_token.unwrap_or_default();
    if access_token.trim().is_empty() {
        bail!("皮肤站认证响应缺少访问令牌");
    }
    let client_token = parsed
        .client_token
        .filter(|value| !value.is_empty())
        .unwrap_or(client_token);
    let profiles = build_profiles(parsed.available_profiles, parsed.selected_profile)?;
    if profiles.is_empty() {
        bail!("该账号在皮肤站没有可用的游戏角色");
    }
    tracing::debug!(provider_id, count = profiles.len(), "皮肤站认证成功");
    Ok(YggLogin {
        access_token,
        client_token,
        profiles,
    })
}

fn auth_error(status: StatusCode) -> anyhow::Error {
    let code = status.as_u16();
    match code {
        300..=399 => anyhow!("皮肤站认证请求被重定向，已拒绝"),
        400 => anyhow!("皮肤站拒绝了登录请求，请检查账号输入"),
        401 | 403 => anyhow!("账号或密码错误，或该账号已被皮肤站限制登录"),
        429 => anyhow!("登录请求过于频繁，请稍后再试"),
        _ => anyhow!("皮肤站认证失败（HTTP {code}）"),
    }
}

/// 用访问令牌刷新 Yggdrasil 登录凭证，返回新的 `accessToken`。
///
/// 会把 `selectedProfile` 绑定到 `uuid`；角色名通过会话档案接口尽力解析，
/// 解析失败时只提交角色 UUID。请求不跟随重定向。
pub async fn refresh(
    provider: &Provider,
    access_token: &str,
    client_token: &str,
    uuid: &str,
) -> Result<String> {
    let api_url = normalize_api_url(&provider.api_url).context("皮肤站 API 地址无效")?;
    let uuid = normalize_uuid(uuid).context("玩家档案 UUID 无效")?;
    if access_token.trim().is_empty() {
        bail!("皮肤站登录凭证无效，请重新登录");
    }
    let client = build_client(API_TIMEOUT, Policy::none())?;
    let name = fetch_profile_with_client(&client, &api_url, &uuid)
        .await
        .ok()
        .map(|profile| profile.name);
    refresh_with_client(
        &client,
        &api_url,
        provider,
        access_token,
        client_token,
        &uuid,
        name.as_deref(),
    )
    .await
}

/// 与 [`refresh`] 相同，但由调用方提供角色名，省去一次查询。
pub async fn refresh_with_name(
    provider: &Provider,
    access_token: &str,
    client_token: &str,
    uuid: &str,
    name: &str,
) -> Result<String> {
    let api_url = normalize_api_url(&provider.api_url).context("皮肤站 API 地址无效")?;
    let uuid = normalize_uuid(uuid).context("玩家档案 UUID 无效")?;
    if access_token.trim().is_empty() {
        bail!("皮肤站登录凭证无效，请重新登录");
    }
    let name = name.trim();
    let name = if name.is_empty() || name.chars().any(char::is_control) {
        None
    } else {
        Some(name)
    };
    let client = build_client(API_TIMEOUT, Policy::none())?;
    refresh_with_client(
        &client,
        &api_url,
        provider,
        access_token,
        client_token,
        &uuid,
        name,
    )
    .await
}

#[derive(Serialize)]
struct SelectedProfileRequest<'a> {
    id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefreshRequest<'a> {
    access_token: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_token: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_profile: Option<SelectedProfileRequest<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshResponse {
    #[serde(default)]
    access_token: Option<String>,
}

#[allow(clippy::too_many_arguments)]
async fn refresh_with_client(
    client: &Client,
    api_url: &str,
    provider: &Provider,
    access_token: &str,
    client_token: &str,
    uuid: &str,
    name: Option<&str>,
) -> Result<String> {
    let payload = RefreshRequest {
        access_token,
        client_token: (!client_token.is_empty()).then_some(client_token),
        selected_profile: Some(SelectedProfileRequest { id: uuid, name }),
    };
    let url = endpoint(api_url, "authserver/refresh");
    let resp = client
        .post(&url)
        .header(reqwest::header::ACCEPT, "application/json")
        .json(&payload)
        .send()
        .await
        .map_err(|error| {
            tracing::debug!(provider_id = %provider.id, error = %error, "刷新皮肤站登录凭证请求失败");
            anyhow!("无法连接皮肤站，请检查网络或稍后再试")
        })?;
    let status = resp.status();
    if !status.is_success() {
        return Err(refresh_error(status));
    }
    let bytes = read_limited(resp, MAX_AUTH_RESPONSE_BYTES, "刷新响应").await?;
    let parsed: RefreshResponse =
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("解析皮肤站刷新响应失败"))?;
    let token = parsed.access_token.unwrap_or_default();
    if token.trim().is_empty() {
        bail!("皮肤站刷新响应缺少访问令牌，请重新登录");
    }
    Ok(token)
}

fn refresh_error(status: StatusCode) -> anyhow::Error {
    let code = status.as_u16();
    match code {
        300..=399 => anyhow!("皮肤站刷新请求被重定向，已拒绝"),
        400 => anyhow!("皮肤站拒绝了刷新请求，请重新登录"),
        401 | 403 => anyhow!("皮肤站登录已失效，请重新登录"),
        429 => anyhow!("请求过于频繁，请稍后再试"),
        _ => anyhow!("刷新皮肤站登录凭证失败（HTTP {code}）"),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InvalidateRequest<'a> {
    access_token: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_token: Option<&'a str>,
}

/// 注销（使）给定访问令牌失效。令牌本已失效时同样视为成功。
pub async fn invalidate(provider: &Provider, access_token: &str, client_token: &str) -> Result<()> {
    let api_url = normalize_api_url(&provider.api_url).context("皮肤站 API 地址无效")?;
    if access_token.trim().is_empty() {
        bail!("皮肤站登录凭证无效");
    }
    let client = build_client(API_TIMEOUT, Policy::none())?;
    let payload = InvalidateRequest {
        access_token,
        client_token: (!client_token.is_empty()).then_some(client_token),
    };
    let url = endpoint(&api_url, "authserver/invalidate");
    let resp = client
        .post(&url)
        .header(reqwest::header::ACCEPT, "application/json")
        .json(&payload)
        .send()
        .await
        .map_err(|error| {
            tracing::debug!(provider_id = %provider.id, error = %error, "注销皮肤站凭证请求失败");
            anyhow!("无法连接皮肤站，请检查网络或稍后再试")
        })?;
    let status = resp.status();
    if status.is_success() || matches!(status.as_u16(), 401 | 403) {
        return Ok(());
    }
    let code = status.as_u16();
    if (300..=399).contains(&code) {
        bail!("皮肤站注销请求被重定向，已拒绝");
    }
    bail!("注销皮肤站登录凭证失败（HTTP {code}）")
}

// | 玩家档案与皮肤元数据 |

/// 从皮肤站会话档案接口获取单个角色的信息与皮肤元数据（选中角色后可再次调用）。
pub async fn fetch_profile_metadata(provider: &Provider, uuid: &str) -> Result<YggProfile> {
    let api_url = normalize_api_url(&provider.api_url).context("皮肤站 API 地址无效")?;
    let uuid = normalize_uuid(uuid).context("玩家档案 UUID 无效")?;
    let client = build_client(API_TIMEOUT, Policy::none())?;
    fetch_profile_with_client(&client, &api_url, &uuid).await
}

async fn fetch_profile_with_client(
    client: &Client,
    api_url: &str,
    uuid: &str,
) -> Result<YggProfile> {
    let url = endpoint(api_url, &format!("sessionserver/session/minecraft/profile/{uuid}"));
    let resp = client
        .get(&url)
        .header(reqwest::header::ACCEPT, "application/json")
        .timeout(PROFILE_TIMEOUT)
        .send()
        .await
        .map_err(|error| {
            tracing::debug!(error = %error, "获取皮肤站玩家档案请求失败");
            anyhow!("无法连接皮肤站，请检查网络或稍后再试")
        })?;
    let status = resp.status();
    if !status.is_success() {
        return Err(profile_error(status));
    }
    let bytes = read_limited(resp, MAX_PROFILE_RESPONSE_BYTES, "玩家档案响应").await?;
    let raw: RawProfile =
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("解析皮肤站玩家档案响应失败"))?;
    let parsed = parse_profile(&raw).map_err(|_| anyhow!("皮肤站返回的玩家档案无效"))?;
    if parsed.uuid != uuid {
        bail!("皮肤站返回了不匹配的玩家档案");
    }
    Ok(parsed)
}

fn profile_error(status: StatusCode) -> anyhow::Error {
    let code = status.as_u16();
    match code {
        204 | 404 => anyhow!("皮肤站中找不到该玩家档案"),
        300..=399 => anyhow!("获取皮肤站玩家档案请求被重定向，已拒绝"),
        401 | 403 => anyhow!("皮肤站拒绝访问玩家档案"),
        429 => anyhow!("请求过于频繁，请稍后再试"),
        _ => anyhow!("获取皮肤站玩家档案失败（HTTP {code}）"),
    }
}

fn build_profiles(
    available: Vec<RawProfile>,
    selected: Option<RawProfile>,
) -> Result<Vec<YggProfile>> {
    let mut profiles: Vec<YggProfile> = Vec::new();
    let mut seen = HashSet::new();

    let mut push = |profile: YggProfile| {
        if seen.insert(profile.uuid.clone()) {
            profiles.push(profile);
        }
    };

    if let Some(raw) = selected {
        let profile = parse_profile(&raw).map_err(|_| anyhow!("皮肤站返回的玩家档案无效"))?;
        push(profile);
    }
    for raw in available {
        match parse_profile(&raw) {
            Ok(profile) => push(profile),
            Err(_) => tracing::debug!("忽略皮肤站返回的无效玩家档案"),
        }
    }
    Ok(profiles)
}

/// 将任意 UUID 形态规范化为 Yggdrasil 使用的无连字符小写形式。
fn normalize_uuid(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("玩家档案 UUID 为空");
    }
    let uuid = Uuid::parse_str(trimmed).map_err(|_| anyhow!("玩家档案 UUID 无效"))?;
    Ok(uuid.simple().to_string())
}

fn parse_profile(raw: &RawProfile) -> Result<YggProfile> {
    let uuid = normalize_uuid(&raw.id).map_err(|_| anyhow!("玩家档案 UUID 无效"))?;
    let name = raw.name.trim();
    if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
        bail!("玩家档案名称无效");
    }
    let mut skin_url = None;
    let mut skin_model = None;
    for property in &raw.properties {
        if property.name != "textures" {
            continue;
        }
        if let Some((url, model)) = parse_textures_property(&property.value) {
            skin_url = Some(url);
            skin_model = model;
            break;
        }
    }
    Ok(YggProfile {
        uuid,
        name: name.to_owned(),
        skin_url,
        skin_model,
    })
}

fn decode_base64_text(value: &str) -> Option<Vec<u8>> {
    let compact: String = value
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if compact.is_empty() || compact.len() > MAX_TEXTURE_VALUE_BYTES {
        return None;
    }
    STANDARD
        .decode(&compact)
        .or_else(|_| STANDARD_NO_PAD.decode(&compact))
        .ok()
}

#[derive(Deserialize)]
struct TexturePayload {
    #[serde(default)]
    textures: TextureMap,
}

#[derive(Deserialize, Default)]
struct TextureMap {
    #[serde(rename = "SKIN", default)]
    skin: Option<TextureEntry>,
}

#[derive(Deserialize)]
struct TextureEntry {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    metadata: Option<TextureMetadata>,
}

#[derive(Deserialize)]
struct TextureMetadata {
    #[serde(default)]
    model: Option<String>,
}

/// 解析 `textures` 属性值：Base64(JSON)。返回（安全皮肤 URL，归一化手臂模型）。
fn parse_textures_property(value: &str) -> Option<(String, Option<String>)> {
    let decoded = decode_base64_text(value)?;
    let payload: TexturePayload = serde_json::from_slice(&decoded).ok()?;
    let skin = payload.textures.skin?;
    let url = sanitize_skin_url(skin.url.as_deref()?)?;
    let model = skin
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.model.as_deref())
        .map(str::trim)
        .map(|model| match model.to_ascii_lowercase().as_str() {
            "slim" => "alex",
            "default" | "classic" => "steve",
            _ => "",
        })
        .filter(|model| !model.is_empty())
        .map(str::to_owned);
    Some((url, model))
}

fn sanitize_skin_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_API_URL_LEN {
        return None;
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let mut url = Url::parse(trimmed).ok()?;
    if url.scheme() != "https" || url.host_str().is_none_or(str::is_empty) {
        return None;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    url.set_fragment(None);
    Some(url.as_str().to_owned())
}

// | 探测辅助 |

async fn probe_one(client: &Client, provider: &Provider) -> ProviderStatus {
    let status = |reachable: bool, latency_ms: Option<u64>| ProviderStatus {
        id: provider.id.clone(),
        reachable,
        latency_ms,
    };
    let Ok(api_url) = normalize_api_url(&provider.api_url) else {
        return status(false, None);
    };
    let started = Instant::now();
    match client.get(&api_url).send().await {
        Ok(resp) => {
            let elapsed = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
            // 不读取响应体；只看 API Root 是否成功响应。
            status(resp.status().is_success(), Some(elapsed))
        }
        Err(_) => status(false, None),
    }
}
