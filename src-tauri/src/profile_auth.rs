//! Backend-owned, short-lived login sessions. The UI receives only player metadata and
//! the human-readable device code; it cannot construct an authenticated profile itself.
use std::{
    collections::HashMap,
    future::Future,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Context, Result};
use tokio::sync::watch;
use uuid::Uuid;

use crate::{
    auth_microsoft as msa, auth_yggdrasil as ygg,
    profile::{self, Credential, GameProfile, OnlinePlayer},
    skin,
};

const FLOW_TTL: Duration = Duration::from_secs(30 * 60);
const CANCEL_TTL: Duration = Duration::from_secs(120);
const MAX_ACTIVE: usize = 16;
const MAX_CANCELLED: usize = 256;

static FLOWS: LazyLock<Mutex<HashMap<String, Flow>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

struct Flow {
    serial: Uuid,
    expires: Instant,
    state: State,
    cancelled: watch::Sender<bool>,
}

enum State {
    MicrosoftStarting,
    MicrosoftPolling,
    MicrosoftFinishing,
    YggAuthenticating,
    Ready(Ready),
    Saving,
    Cancelled,
}

enum Ready {
    Microsoft {
        player: Player,
        remote_skin: Option<String>,
        refresh_token: String,
    },
    Ygg {
        provider_id: String,
        login: ygg::YggLogin,
    },
}

/// The same shape is used for Microsoft and third-party player selection.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Player {
    pub uuid: String,
    pub name: String,
    pub skin_url: Option<String>,
    pub skin_model: Option<String>,
}

fn validate_id(id: &str) -> Result<()> {
    if Uuid::parse_str(id).is_err() || id.len() != 36 {
        bail!("登录流程标识无效");
    }
    Ok(())
}

fn reserve(id: &str, state: State) -> Result<(Uuid, watch::Receiver<bool>)> {
    validate_id(id)?;
    let mut flows = FLOWS.lock().map_err(|_| anyhow!("登录状态不可用"))?;
    let now = Instant::now();
    flows.retain(|_, f| f.expires > now);
    if let Some(old) = flows.get(id) {
        let can_retry = matches!(
            (&old.state, &state),
            (State::Ready(Ready::Ygg { .. }), State::YggAuthenticating)
        );
        if !can_retry {
            bail!("该登录流程已启动或已取消，请重新开始");
        }
    } else if flows
        .values()
        .filter(|f| !matches!(f.state, State::Cancelled))
        .count()
        >= MAX_ACTIVE
    {
        bail!("进行中的登录流程过多，请重试");
    }
    let serial = Uuid::new_v4();
    let (cancelled, receiver) = watch::channel(false);
    flows.insert(
        id.to_owned(),
        Flow {
            serial,
            expires: now + FLOW_TTL,
            state,
            cancelled,
        },
    );
    drop(flows);
    let id = id.to_owned();
    tokio::spawn(async move {
        tokio::time::sleep(FLOW_TTL).await;
        forget(&id, serial);
    });
    Ok((serial, receiver))
}

async fn cancellable<T>(
    mut cancelled: watch::Receiver<bool>,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::select! {
        biased;
        _ = cancelled.wait_for(|value| *value) => bail!("登录流程已取消或过期"),
        result = work => result,
    }
}

fn forget(id: &str, serial: Uuid) {
    if let Ok(mut flows) = FLOWS.lock() {
        if flows.get(id).is_some_and(|f| f.serial == serial) {
            flows.remove(id);
        }
    }
}

fn mutate(
    id: &str,
    serial: Option<Uuid>,
    update: impl FnOnce(&mut State, Uuid) -> Result<()>,
) -> Result<()> {
    let mut flows = FLOWS.lock().map_err(|_| anyhow!("登录状态不可用"))?;
    let flow = flows
        .get_mut(id)
        .filter(|f| f.expires > Instant::now() && serial.is_none_or(|s| f.serial == s))
        .context("登录流程已取消或过期，请重新开始")?;
    if matches!(flow.state, State::Cancelled) {
        bail!("登录流程已取消");
    }
    update(&mut flow.state, flow.serial)
}

pub(crate) async fn begin_microsoft(id: String) -> Result<msa::DeviceCode> {
    let (serial, cancelled) = reserve(&id, State::MicrosoftStarting)?;
    let code = match cancellable(cancelled, msa::begin(id.clone())).await {
        Ok(code) => code,
        Err(error) => {
            forget(&id, serial);
            return Err(error);
        }
    };
    if let Err(error) = mutate(&id, Some(serial), |state, _| {
        *state = State::MicrosoftPolling;
        Ok(())
    }) {
        // Cancellation can arrive before the upstream device-code request completes.
        msa::cancel(&id);
        return Err(error);
    }
    Ok(code)
}

pub(crate) async fn wait_microsoft(id: &str) -> Result<Player> {
    let mut serial = Uuid::nil();
    mutate(id, None, |state, s| {
        if !matches!(state, State::MicrosoftPolling) {
            bail!("当前流程不在等待微软登录");
        }
        *state = State::MicrosoftFinishing;
        serial = s;
        Ok(())
    })?;
    let login = match msa::wait(id).await {
        Ok(login) => login,
        Err(error) => {
            forget(id, serial);
            return Err(error);
        }
    };
    let player = Player {
        uuid: login.uuid,
        name: login.name,
        skin_url: download_preview(login.skin_url.as_deref()).await,
        skin_model: login.skin_model,
    };
    mutate(id, Some(serial), |state, _| {
        *state = State::Ready(Ready::Microsoft {
            player: player.clone(),
            remote_skin: login.skin_url,
            refresh_token: login.refresh_token,
        });
        Ok(())
    })?;
    Ok(player)
}

pub(crate) async fn authenticate_ygg(
    id: &str,
    provider: &str,
    account: &str,
    password: &str,
) -> Result<Vec<Player>> {
    let account = account.trim();
    if account.is_empty() || account.len() > 320 || password.is_empty() || password.len() > 4096 {
        bail!("请填写有效的皮肤站账号和密码");
    }
    let provider = ygg::get(provider)?;
    let (serial, cancelled) = reserve(id, State::YggAuthenticating)?;
    let login = match cancellable(cancelled, ygg::authenticate(&provider, account, password)).await
    {
        Ok(login) if !login.profiles.is_empty() => login,
        Ok(_) => {
            forget(id, serial);
            bail!("这个账号没有可用的玩家档案，请先在皮肤站创建角色");
        }
        Err(error) => {
            forget(id, serial);
            return Err(error);
        }
    };
    let players = login
        .profiles
        .iter()
        .map(|p| Player {
            uuid: p.uuid.clone(),
            name: p.name.clone(),
            skin_url: None,
            skin_model: p.skin_model.clone(),
        })
        .collect();
    mutate(id, Some(serial), |state, _| {
        *state = State::Ready(Ready::Ygg {
            provider_id: provider.id,
            login,
        });
        Ok(())
    })?;
    Ok(players)
}

async fn download_preview(url: Option<&str>) -> Option<String> {
    if let Some(url) = url {
        return tokio::time::timeout(Duration::from_secs(5), skin::preview_remote(url))
            .await
            .ok()
            .and_then(Result::ok);
    }
    None
}

pub(crate) async fn preview_authenticated(id: &str, uuid: &str) -> Result<SkinPreview> {
    let mut texture = None;
    mutate(id, None, |state, serial| {
        let State::Ready(Ready::Ygg { login, provider_id }) = state else {
            bail!("请先登录皮肤站");
        };
        let p = login
            .profiles
            .iter()
            .find(|p| profile::same_uuid(&p.uuid, uuid))
            .context("该玩家档案不存在")?;
        texture = Some((
            p.skin_url.clone(),
            p.skin_model.clone(),
            provider_id.clone(),
            serial,
        ));
        Ok(())
    })?;
    let (mut url, mut skin_model, provider_id, serial) = texture.context("皮肤信息不可用")?;
    if url.is_none() {
        let provider = ygg::get(&provider_id)?;
        if let Ok(Ok(metadata)) = tokio::time::timeout(
            Duration::from_secs(5),
            ygg::fetch_profile_metadata(&provider, uuid),
        )
        .await
        {
            if profile::same_uuid(&metadata.uuid, uuid) {
                url = metadata.skin_url;
                skin_model = metadata.skin_model;
                mutate(id, Some(serial), |state, _| {
                    let State::Ready(Ready::Ygg { login, .. }) = state else {
                        bail!("登录流程已更新");
                    };
                    let p = login
                        .profiles
                        .iter_mut()
                        .find(|p| profile::same_uuid(&p.uuid, uuid))
                        .context("该玩家档案不存在")?;
                    p.skin_url = url.clone();
                    p.skin_model = skin_model.clone();
                    Ok(())
                })?;
            }
        }
    }
    let skin_url = download_preview(url.as_deref()).await;
    mutate(id, Some(serial), |_, _| Ok(()))?;
    Ok(SkinPreview {
        skin_url,
        skin_model,
    })
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkinPreview {
    skin_url: Option<String>,
    skin_model: Option<String>,
}

pub(crate) fn cancel(id: &str) -> Result<()> {
    validate_id(id)?;
    {
        let mut flows = FLOWS.lock().map_err(|_| anyhow!("登录状态不可用"))?;
        let now = Instant::now();
        flows.retain(|_, f| f.expires > now);
        if matches!(flows.get(id).map(|flow| &flow.state), Some(State::Saving)) {
            // Once committing, the result belongs to the save rather than the provisional flow.
            return Ok(());
        }
        if flows
            .values()
            .filter(|f| matches!(f.state, State::Cancelled))
            .count()
            >= MAX_CANCELLED
        {
            if let Some(first) = flows
                .iter()
                .filter(|(_, f)| matches!(f.state, State::Cancelled))
                .min_by_key(|(_, f)| f.expires)
                .map(|(id, _)| id.clone())
            {
                flows.remove(&first);
            }
        }
        let (cancelled, _) = watch::channel(true);
        if let Some(old) = flows.insert(
            id.to_owned(),
            Flow {
                serial: Uuid::new_v4(),
                expires: now + CANCEL_TTL,
                state: State::Cancelled,
                cancelled,
            },
        ) {
            old.cancelled.send_replace(true);
        }
    }
    msa::cancel(id);
    Ok(())
}

fn save_ready(ready: &Ready, uuid: &str) -> Result<GameProfile> {
    match ready {
        Ready::Microsoft {
            player,
            remote_skin,
            refresh_token,
        } if profile::same_uuid(&player.uuid, uuid) => profile::create_online(
            OnlinePlayer {
                uuid: &player.uuid,
                name: &player.name,
                skin_url: remote_skin.as_deref(),
                skin_model: player.skin_model.as_deref(),
                provider_id: None,
            },
            &Credential::Microsoft {
                refresh_token: refresh_token.clone(),
            },
        ),
        Ready::Ygg { provider_id, login } => {
            let player = login
                .profiles
                .iter()
                .find(|p| profile::same_uuid(&p.uuid, uuid))
                .context("请选择该账号拥有的玩家档案")?;
            profile::create_online(
                OnlinePlayer {
                    uuid: &player.uuid,
                    name: &player.name,
                    skin_url: player.skin_url.as_deref(),
                    skin_model: player.skin_model.as_deref(),
                    provider_id: Some(provider_id),
                },
                &Credential::Yggdrasil {
                    access_token: login.access_token.clone(),
                    client_token: login.client_token.clone(),
                },
            )
        }
        _ => bail!("请选择该账号拥有的玩家档案"),
    }
}

pub(crate) async fn commit(id: String, uuid: String) -> Result<GameProfile> {
    tokio::task::spawn_blocking(move || {
        let mut claimed = None;
        mutate(&id, None, |state, serial| {
            if !matches!(state, State::Ready(_)) {
                bail!("登录尚未完成，请先返回登录步骤");
            }
            if let State::Ready(ready) = std::mem::replace(state, State::Saving) {
                claimed = Some((serial, ready));
            }
            Ok(())
        })?;
        let (serial, ready) = claimed.context("登录尚未完成")?;
        let saved = save_ready(&ready, &uuid);
        if saved.is_ok() {
            forget(&id, serial);
        } else {
            let _ = mutate(&id, Some(serial), |state, _| {
                *state = State::Ready(ready);
                Ok(())
            });
        }
        saved
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancelled_flow_rejects_a_late_start() {
        let id = Uuid::new_v4().to_string();
        cancel(&id).unwrap();
        assert!(reserve(&id, State::MicrosoftStarting).is_err());
    }

    #[tokio::test]
    async fn cancelling_running_flow_prevents_commit() {
        let id = Uuid::new_v4().to_string();
        let (serial, cancelled) = reserve(&id, State::MicrosoftStarting).unwrap();
        cancel(&id).unwrap();
        assert!(cancellable(cancelled, std::future::pending::<Result<()>>())
            .await
            .is_err());
        assert!(mutate(&id, Some(serial), |_, _| panic!("cancelled flow was used")).is_err());
        assert!(commit(id, Uuid::new_v4().to_string()).await.is_err());
    }
}
