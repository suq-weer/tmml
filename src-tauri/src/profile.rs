use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex as StdMutex, MutexGuard},
};

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use md5::{Digest, Md5};
use time::OffsetDateTime;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{appfile::dirs, auth_microsoft, auth_yggdrasil, config::MainConfig, skin};

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AuthType {
    Offline,
    Microsoft,
    #[serde(rename = "authlib-injector")]
    AuthlibInjector,
}

/// Only non-secret player metadata is persisted in the profile document or sent to the UI.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameProfile {
    /// Launcher record key. It is independent of the UUID passed to the game.
    pub id: String,
    pub name: String,
    pub auth_type: AuthType,
    pub username: Option<String>,
    pub uuid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_model: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub custom_skin: bool,
    pub created_at: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Credential {
    Microsoft {
        refresh_token: String,
    },
    Yggdrasil {
        access_token: String,
        client_token: String,
    },
}

// Deliberately not Debug: a launch token must not be included in logs.
pub struct LaunchAuth {
    pub access_token: String,
    pub xuid: Option<String>,
    pub client_id: Option<String>,
    pub ygg_api_url: Option<String>,
}

static CURRENT_PROFILE: LazyLock<Mutex<Option<GameProfile>>> = LazyLock::new(|| Mutex::new(None));
static PROFILE_WRITE: StdMutex<()> = StdMutex::new(());
static LAUNCH_REFRESH: Mutex<()> = Mutex::const_new(());

pub(crate) fn lock_writes() -> Result<MutexGuard<'static, ()>> {
    PROFILE_WRITE
        .lock()
        .map_err(|_| anyhow!("游戏档案存储锁不可用"))
}

fn profiles_file() -> Result<PathBuf> {
    Ok(dirs::dot_minecraft()?.join("tmml_profiles.json"))
}

fn load() -> Result<Vec<GameProfile>> {
    match fs::read(profiles_file()?) {
        Ok(data) => serde_json::from_slice(&data).context("解析 tmml_profiles.json 失败"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error).context("读取游戏档案失败"),
    }
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().context("档案文件缺少父目录")?;
    fs::create_dir_all(dir)?;
    let mut tempfile = tempfile::NamedTempFile::new_in(dir)?;
    tempfile.write_all(data)?;
    tempfile.as_file().sync_all()?;
    tempfile.persist(path).context("替换档案文件失败")?;
    Ok(())
}

fn save(profiles: &[GameProfile]) -> Result<()> {
    atomic_write(&profiles_file()?, &serde_json::to_vec_pretty(profiles)?)
}

fn skin_file(id: &str) -> Result<PathBuf> {
    let id = Uuid::parse_str(id).context("无效的启动器档案 ID")?;
    Ok(dirs::dot_minecraft()?
        .join("tmml_profile_skins")
        .join(format!("{id}.png")))
}

fn offline_uuid(name: &str) -> String {
    // Java UUID.nameUUIDFromBytes(UTF-8("OfflinePlayer:" + name)).
    let mut hash = Md5::new();
    hash.update(b"OfflinePlayer:");
    hash.update(name.as_bytes());
    let mut digest: [u8; 16] = hash.finalize().into();
    digest[6] = (digest[6] & 0x0f) | 0x30;
    digest[8] = (digest[8] & 0x3f) | 0x80;
    Uuid::from_bytes(digest).simple().to_string()
}

pub(crate) fn valid_offline_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 16
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn model(value: Option<&str>) -> Result<Option<String>> {
    match value {
        Some(model @ ("steve" | "alex")) => Ok(Some(model.into())),
        None => Ok(None),
        _ => anyhow::bail!("未知的皮肤模型"),
    }
}

fn timestamp() -> Result<String> {
    Ok(OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339)?)
}

pub(crate) fn create_offline(
    username: &str,
    skin_data: Option<&str>,
    skin_model: Option<&str>,
) -> Result<GameProfile> {
    let name = username.trim();
    if !valid_offline_name(name) {
        bail!("玩家名须为 1–16 位英文字母、数字或下划线");
    }
    let skin_bytes = skin_data.map(skin::decode_custom_skin).transpose()?;
    let skin_model = if skin_bytes.is_some() {
        model(skin_model)?
    } else {
        None
    };
    let profile = GameProfile {
        id: Uuid::new_v4().to_string(),
        name: name.to_owned(),
        auth_type: AuthType::Offline,
        username: Some(name.to_owned()),
        uuid: offline_uuid(name),
        provider_id: None,
        skin_url: None,
        skin_model,
        custom_skin: skin_bytes.is_some(),
        created_at: timestamp()?,
    };
    let _guard = lock_writes()?;
    let mut profiles = load()?;
    profiles.push(profile.clone());
    let path = if let Some(bytes) = skin_bytes {
        let path = skin_file(&profile.id)?;
        atomic_write(&path, &bytes)?;
        Some(path)
    } else {
        None
    };
    if let Err(error) = save(&profiles) {
        if let Some(path) = path {
            let _ = fs::remove_file(path);
        }
        return Err(error);
    }
    Ok(profile)
}

pub(crate) struct OnlinePlayer<'a> {
    pub uuid: &'a str,
    pub name: &'a str,
    pub skin_url: Option<&'a str>,
    pub skin_model: Option<&'a str>,
    pub provider_id: Option<&'a str>,
}

pub(crate) fn create_online(
    player: OnlinePlayer<'_>,
    credential: &Credential,
) -> Result<GameProfile> {
    let uuid = Uuid::parse_str(player.uuid)
        .context("认证服务器返回了无效的玩家 UUID")?
        .simple()
        .to_string();
    if player.name.trim().is_empty()
        || player.name.len() > 128
        || player.name.chars().any(char::is_control)
    {
        bail!("认证服务器返回了无效的玩家名");
    }
    let auth_type = match (credential, player.provider_id) {
        (Credential::Microsoft { .. }, None) => AuthType::Microsoft,
        (Credential::Yggdrasil { .. }, Some(_)) => AuthType::AuthlibInjector,
        _ => bail!("认证方式与皮肤站配置不一致"),
    };
    let profile = GameProfile {
        id: Uuid::new_v4().to_string(),
        name: player.name.to_owned(),
        auth_type,
        username: Some(player.name.to_owned()),
        uuid,
        provider_id: player.provider_id.map(str::to_owned),
        skin_url: player.skin_url.map(str::to_owned),
        skin_model: model(player.skin_model)?,
        custom_skin: false,
        created_at: timestamp()?,
    };
    let _guard = lock_writes()?;
    if let Some(provider_id) = &profile.provider_id {
        auth_yggdrasil::get(provider_id)?;
    }
    let mut profiles = load()?;
    profiles.push(profile.clone());
    write_credential(&profile.id, credential)?;
    if let Err(error) = save(&profiles) {
        let _ = remove_credential(&profile.id);
        return Err(error);
    }
    Ok(profile)
}

fn entry(id: &str) -> Result<keyring::Entry> {
    keyring::Entry::new("top.xiaosuoaa.tmml", id).context("系统钥匙串不可用")
}

fn write_credential(id: &str, credential: &Credential) -> Result<()> {
    entry(id)?
        .set_password(&serde_json::to_string(credential)?)
        .context("无法保存登录凭证；请确认系统钥匙串已启动并解锁")
}

fn read_credential(id: &str) -> Result<Credential> {
    let value = entry(id)?
        .get_password()
        .context("无法读取登录凭证；请确认系统钥匙串已解锁，或重新登录")?;
    // Never propagate an error that could contain fragments of the stored value.
    serde_json::from_str(&value).map_err(|_| anyhow!("登录凭证格式无效，请重新登录"))
}

fn remove_credential(id: &str) -> Result<()> {
    match entry(id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error).context("无法清理系统钥匙串中的登录凭证"),
    }
}

pub async fn delete(id: &str) -> Result<()> {
    let _auth_guard = LAUNCH_REFRESH.lock().await;
    let target = id.to_owned();
    let removed = tokio::task::spawn_blocking(move || -> Result<GameProfile> {
        let _guard = lock_writes()?;
        let mut profiles = load()?;
        let index = profiles
            .iter()
            .position(|p| p.id == target)
            .context("该游戏档案不存在")?;
        let removed = profiles.remove(index);
        save(&profiles)?;
        if removed.auth_type != AuthType::Offline {
            if let Err(error) = remove_credential(&target) {
                if let Ok(mut restored) = load() {
                    restored.insert(index, removed);
                    let _ = save(&restored);
                }
                return Err(error);
            }
        }
        if removed.custom_skin {
            if let Ok(path) = skin_file(&target) {
                let _ = fs::remove_file(path);
            }
        }
        Ok(removed)
    })
    .await??;
    let _ = MainConfig::update(|config| {
        if config.default_profile_id.as_deref() == Some(id) {
            config.default_profile_id = None;
        }
    })
    .await;
    let mut current = CURRENT_PROFILE.lock().await;
    if current.as_ref().map(|p| p.id.as_str()) == Some(id) {
        *current = None;
    }
    tracing::info!(id = %removed.id, "已删除游戏档案");
    Ok(())
}

pub fn list() -> Result<Vec<GameProfile>> {
    load()
}

pub fn get(id: &str) -> Result<Option<GameProfile>> {
    Ok(load()?.into_iter().find(|p| p.id == id))
}

pub async fn init_current() -> Result<()> {
    let config = MainConfig::get().await;
    let profiles = list()?;
    *CURRENT_PROFILE.lock().await = config
        .default_profile_id
        .as_ref()
        .and_then(|id| profiles.iter().find(|p| &p.id == id))
        .or_else(|| profiles.first())
        .cloned();
    Ok(())
}

pub async fn get_current() -> Option<GameProfile> {
    CURRENT_PROFILE.lock().await.clone()
}

pub async fn set_current(profile: Option<GameProfile>) {
    *CURRENT_PROFILE.lock().await = profile;
}

pub async fn get_avatar(profile: &GameProfile) -> Result<Option<String>> {
    if profile.custom_skin {
        let bytes = tokio::fs::read(skin_file(&profile.id)?)
            .await
            .context("读取自定义皮肤失败")?;
        return skin::avatar_from_bytes(&bytes).map(Some);
    }
    if let Some(url) = &profile.skin_url {
        let data = skin::preview_remote(url).await?;
        let encoded = data
            .strip_prefix("data:image/png;base64,")
            .context("皮肤预览数据格式不正确")?;
        return skin::avatar_from_bytes(&STANDARD.decode(encoded)?).map(Some);
    }
    if profile.auth_type == AuthType::Offline {
        return skin::get_profile_avatar(&profile.name).await;
    }
    Ok(None)
}

pub async fn launch_auth(profile: &GameProfile) -> Result<LaunchAuth> {
    if profile.auth_type == AuthType::Offline {
        return Ok(LaunchAuth {
            access_token: "0".into(),
            xuid: None,
            client_id: None,
            ygg_api_url: None,
        });
    }
    let _guard = LAUNCH_REFRESH.lock().await;
    let id = profile.id.clone();
    let credential = tokio::task::spawn_blocking(move || read_credential(&id)).await??;
    let (auth, updated) = match (credential, &profile.auth_type) {
        (Credential::Microsoft { refresh_token }, AuthType::Microsoft) => {
            let login = auth_microsoft::refresh(&refresh_token).await?;
            if !same_uuid(&login.uuid, &profile.uuid) {
                bail!("微软账户返回了不同的 Minecraft 玩家档案，请重新登录");
            }
            (
                LaunchAuth {
                    access_token: login.access_token,
                    xuid: Some(login.xuid),
                    client_id: Some(auth_microsoft::client_id().to_owned()),
                    ygg_api_url: None,
                },
                Credential::Microsoft {
                    refresh_token: login.refresh_token,
                },
            )
        }
        (
            Credential::Yggdrasil {
                access_token,
                client_token,
            },
            AuthType::AuthlibInjector,
        ) => {
            let provider_id = profile
                .provider_id
                .as_deref()
                .context("档案没有关联皮肤站")?;
            let provider = auth_yggdrasil::get(provider_id)?;
            let token =
                auth_yggdrasil::refresh(&provider, &access_token, &client_token, &profile.uuid)
                    .await?;
            (
                LaunchAuth {
                    access_token: token.clone(),
                    xuid: None,
                    client_id: None,
                    ygg_api_url: Some(provider.api_url),
                },
                Credential::Yggdrasil {
                    access_token: token,
                    client_token,
                },
            )
        }
        _ => bail!("凭证与档案登录方式不匹配，请重新登录"),
    };
    let id = profile.id.clone();
    tokio::task::spawn_blocking(move || write_credential(&id, &updated)).await??;
    Ok(auth)
}

pub(crate) fn same_uuid(a: &str, b: &str) -> bool {
    match (Uuid::parse_str(a), Uuid::parse_str(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_the_java_offline_uuid() {
        assert_eq!(offline_uuid("Notch"), "b50ad385829d3141a2167e7d7539ba7f");
        assert_ne!(offline_uuid("notch"), offline_uuid("Notch"));
    }

    #[test]
    fn auth_type_matches_the_app_wire_format() {
        assert_eq!(
            serde_json::to_string(&AuthType::AuthlibInjector).unwrap(),
            "\"authlib-injector\""
        );
    }

    #[test]
    fn validates_names_and_compares_real_uuids() {
        assert!(valid_offline_name("A_0"));
        assert!(!valid_offline_name("Steve/.."));
        assert!(!valid_offline_name("史蒂夫"));
        assert!(same_uuid(
            "b50ad385829d3141a2167e7d7539ba7f",
            "B50AD385-829D-3141-A216-7E7D7539BA7F"
        ));
        assert!(!same_uuid("invalid", "invalid"));
    }
}
