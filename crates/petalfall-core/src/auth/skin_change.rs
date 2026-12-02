//! 换皮肤（一期：上传与恢复默认）：与续期排同一把闸，写请求只发一次，读回确认后写回账户记录的皮肤。
//!
//! 写请求要用此刻有效的令牌，换令牌又会轮换凭据，所以和启动前的续期、账户页的刷新排同一把闸，排在后面的一方
//! 以库里刚续出的凭据为准。写请求不经重试策略：皮肤服务没有事务，重发可能换两次，外置站点还可能扣两次积分。
//! 401 只说明令牌被拒，换过令牌至多再发一次；429 之后这个账户在冷却期内不再发（只在内存）。超时或断开时不知道
//! 服务器收没收下，读回档案判定。上传路径上的错误都不判凭据失效：外置站点积分不够也回 403
//! ForbiddenOperationException，判成失效就会把能用的账户标成要重新登录。

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use petalfall_auth::yggdrasil::SessionProfile;
use petalfall_auth::{
    Account, AccountCredentials, AccountStatus, AuthError, MicrosoftAuth, MicrosoftCredentials,
    SKIN_WRITE_TIMEOUT, SkinModel, SkinRef, UploadableTextures, WriteReply, YggdrasilClient,
    YggdrasilCredentials, unix_millis,
};

use super::{GateKey, apply_session_profile};
use crate::error::{CoreError, Result, SkinChangeRefusal};
use crate::facade::Petalfall;

/// 服务器没给 Retry-After 时，429 之后这个账户多久不再发写请求。
pub const SKIN_COOLDOWN_DEFAULT: Duration = Duration::from_secs(120);

/// 换皮肤的请求。
#[derive(Clone)]
pub enum SkinChange {
    /// 上传一张 PNG：外壳从材质服务的草稿表或「上一张」里取出的字节，门面不读本机文件。
    Upload { png: Arc<Vec<u8>>, model: SkinModel },
    /// 恢复默认：正版删掉启用的皮肤，外置清除皮肤。
    Reset,
}

// 手写：图片字节动辄几 KB，打进日志既没用又刷屏，只写种类、体型与字节数。
impl fmt::Debug for SkinChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SkinChange::Upload { png, model } => f
                .debug_struct("Upload")
                .field("model", model)
                .field("png_bytes", &png.len())
                .finish(),
            SkinChange::Reset => f.write_str("Reset"),
        }
    }
}

impl SkinChange {
    /// 报错与日志里这一步的名字。
    fn step(&self) -> &'static str {
        match self {
            SkinChange::Upload { .. } => "更换皮肤",
            SkinChange::Reset => "恢复默认皮肤",
        }
    }

    /// 超时或断开、读回也确认不了时，报出的网络错误的上下文。
    fn unconfirmed(&self) -> &'static str {
        match self {
            SkinChange::Upload { .. } => "更换皮肤：未能确认是否已更换，已重新读取档案",
            SkinChange::Reset => "恢复默认皮肤：未能确认是否已恢复，已重新读取档案",
        }
    }
}

/// 换完的结局。
#[derive(Debug, Clone, PartialEq)]
pub struct SkinChangeOutcome {
    /// 写回之后的账户；等回音期间账户被删时为 None（服务器上已经生效，只是没处写回）。
    pub account: Option<Account>,
    /// 换之前档案里的皮肤（进闸并确保令牌之后库里的那份）；之前没有皮肤为 None。
    pub previous: Option<SkinRef>,
    /// 服务器接受了，但读回的档案还不是新皮肤（地址没变且像素不同，或读不回来）。
    pub stale: bool,
}

/// 429 之后各账户的冷却到期时刻，键与续期闸相同。只在内存，重开即清：冷却只是不去连着撞限流，不值得落盘。
/// 表里只有时刻，中毒不携带需要放弃的状态。
static SKIN_COOLDOWNS: LazyLock<Mutex<HashMap<GateKey, Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 这个账户还要冷却多久；不在冷却期为 None，到期的表项顺手清掉。
fn cooldown_left(key: &GateKey) -> Option<Duration> {
    let mut cooldowns = SKIN_COOLDOWNS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let left = cooldowns
        .get(key)?
        .saturating_duration_since(Instant::now());
    if left.is_zero() {
        cooldowns.remove(key);
        return None;
    }
    Some(left)
}

fn start_cooldown(key: GateKey, length: Duration) {
    SKIN_COOLDOWNS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key, Instant::now() + length);
}

/// 向上取整的秒数：报给界面的是还要等多久，向下取整会让界面在冷却到期之前就放开按钮。
fn whole_secs_up(duration: Duration) -> u64 {
    duration.as_secs() + u64::from(duration.subsec_nanos() > 0)
}

fn refused(account: &Account, reason: SkinChangeRefusal) -> CoreError {
    CoreError::SkinChangeRefused {
        uuid: account.uuid.clone(),
        reason,
    }
}

/// 会话档案说能传什么。角色在服务器上已不存在（204）时什么都传不了。
fn uploadable_of(profile: Option<SessionProfile>) -> UploadableTextures {
    profile.map_or_else(UploadableTextures::default, |profile| profile.uploadable)
}

/// 令牌有效或刚走完令牌链的凭据里的 Minecraft 令牌。
fn minecraft_token(creds: &MicrosoftCredentials) -> &str {
    creds
        .minecraft_token
        .as_deref()
        .expect("令牌有效或刚走完令牌链，凭据里一定有 Minecraft 令牌")
}

/// 外置站点回 401、校验又说令牌有效时报的错。不刷新：刷新会让旧令牌当场作废，白白轮换一次。
fn token_refused(change: &SkinChange) -> CoreError {
    AuthError::Response {
        context: change.step(),
        detail: "验证服务器拒绝了令牌（HTTP 401）".into(),
    }
    .into()
}

/// 换完之后读到的档案：正版只看皮肤；外置是整份会话档案，写回时名字一并更新，角色已不存在为 None。
enum Readback {
    Microsoft(Option<SkinRef>),
    Authlib(Option<SessionProfile>),
}

impl Readback {
    fn skin(&self) -> Option<&SkinRef> {
        match self {
            Readback::Microsoft(skin) => skin.as_ref(),
            Readback::Authlib(profile) => profile.as_ref().and_then(|p| p.skin.as_ref()),
        }
    }

    fn apply(self, stored: &mut Account) {
        match self {
            Readback::Microsoft(skin) => stored.skin = skin,
            Readback::Authlib(profile) => apply_session_profile(stored, profile),
        }
    }
}

async fn send_microsoft(
    auth: &MicrosoftAuth,
    creds: &MicrosoftCredentials,
    change: &SkinChange,
    timeout: Duration,
) -> petalfall_auth::Result<WriteReply> {
    let token = minecraft_token(creds);
    match change {
        SkinChange::Upload { png, model } => {
            auth.upload_skin(token, png.to_vec(), *model, timeout).await
        }
        SkinChange::Reset => auth.reset_skin(token, timeout).await,
    }
}

async fn send_authlib(
    client: &YggdrasilClient,
    creds: &YggdrasilCredentials,
    profile_id: &str,
    change: &SkinChange,
    timeout: Duration,
) -> petalfall_auth::Result<WriteReply> {
    match change {
        SkinChange::Upload { png, model } => {
            client
                .upload_skin(
                    &creds.access_token,
                    profile_id,
                    png.to_vec(),
                    *model,
                    timeout,
                )
                .await
        }
        SkinChange::Reset => {
            client
                .clear_skin(&creds.access_token, profile_id, timeout)
                .await
        }
    }
}

/// 读回档案；读不回来只记 warn，调用方按「没能确认」处理。
async fn read_back_or_warn(
    uuid: &str,
    change: &SkinChange,
    read_back: impl Future<Output = petalfall_auth::Result<Readback>>,
) -> Option<Readback> {
    match read_back.await {
        Ok(readback) => Some(readback),
        Err(err) => {
            tracing::warn!(
                uuid,
                step = change.step(),
                error = %err,
                causes = %petalfall_base::error_with_causes(&err),
                "换皮肤之后没能读回档案"
            );
            None
        }
    }
}

impl Petalfall {
    /// 这个账户能从落樱传哪几种材质：正版一期恒为 skin = true、cape = false，不联网；外置读一次会话档案，
    /// 角色不存在为两项都 false。离线账户、已失效账户报 SkinChangeRefused；账户不存在报 AccountNotFound。
    pub async fn skin_upload_options(&self, uuid: &str) -> Result<UploadableTextures> {
        let account = self.stored_account(uuid).await?;
        match &account.credentials {
            AccountCredentials::Offline => {
                Err(refused(&account, SkinChangeRefusal::OfflineAccount))
            }
            _ if account.status == AccountStatus::Expired => {
                Err(refused(&account, SkinChangeRefusal::Expired))
            }
            // 正版写接口只认 Minecraft 令牌，档案里没有能不能传的说法；披风一期不做。
            AccountCredentials::Microsoft(_) => Ok(UploadableTextures {
                skin: true,
                cape: false,
            }),
            AccountCredentials::AuthlibInjector(creds) => {
                let profile = self
                    .yggdrasil(&creds.api_root)
                    .session_profile(&account.uuid)
                    .await?;
                Ok(uploadable_of(profile))
            }
        }
    }

    /// 换皮肤。在独立任务里（同 renew_detached）排这个账户的续期闸；冷却期内直接报 RateLimited、不发请求，
    /// 否则读库、确保令牌、发写请求、读回、写回。
    pub async fn change_skin(&self, uuid: &str, change: SkinChange) -> Result<SkinChangeOutcome> {
        self.change_skin_within(uuid, change, SKIN_WRITE_TIMEOUT)
            .await
    }

    /// 同 [`Petalfall::change_skin`]，写请求的整体时限由调用方给（测试用几百毫秒）。
    ///
    /// 跑在独立任务里：写请求一发出，服务器那边就可能已经换上，回音只在这一程里；调用方被取消时照样读回、写回。
    async fn change_skin_within(
        &self,
        uuid: &str,
        change: SkinChange,
        timeout: Duration,
    ) -> Result<SkinChangeOutcome> {
        let target = uuid.to_owned();
        self.renew_detached(uuid, move |petalfall| async move {
            petalfall.change_skin_now(&target, change, timeout).await
        })
        .await
    }

    async fn change_skin_now(
        &self,
        uuid: &str,
        change: SkinChange,
        timeout: Duration,
    ) -> Result<SkinChangeOutcome> {
        let _gate = self.refresh_gate(uuid).await;
        // 进闸之后再看冷却：排在一次刚被限流的写请求后面的，拿到闸时冷却才开始。
        let key = self.gate_key(uuid);
        if let Some(left) = cooldown_left(&key) {
            tracing::info!(
                uuid,
                step = change.step(),
                left_secs = left.as_secs(),
                "这个账户的换皮肤请求刚被限流，冷却期内不再发"
            );
            return Err(AuthError::RateLimited {
                step: change.step(),
                retry_after: Some(whole_secs_up(left)),
            }
            .into());
        }
        let account = self.stored_account(uuid).await?;
        let changed = match &account.credentials {
            AccountCredentials::Offline => {
                Err(refused(&account, SkinChangeRefusal::OfflineAccount))
            }
            _ if account.status == AccountStatus::Expired => {
                Err(refused(&account, SkinChangeRefusal::Expired))
            }
            AccountCredentials::Microsoft(creds) => {
                let creds = creds.clone();
                self.change_microsoft_skin(account, creds, &change, timeout)
                    .await
            }
            AccountCredentials::AuthlibInjector(creds) => {
                let creds = creds.clone();
                self.change_authlib_skin(account, creds, &change, timeout)
                    .await
            }
        };
        if let Err(CoreError::Auth(AuthError::RateLimited { retry_after, .. })) = &changed {
            start_cooldown(
                key,
                retry_after.map_or(SKIN_COOLDOWN_DEFAULT, Duration::from_secs),
            );
        }
        if let Ok(outcome) = &changed {
            tracing::info!(
                uuid,
                step = change.step(),
                stale = outcome.stale,
                written = outcome.account.is_some(),
                "皮肤服务接受了这次更换"
            );
        }
        changed
    }

    async fn change_microsoft_skin(
        &self,
        stored: Account,
        creds: MicrosoftCredentials,
        change: &SkinChange,
        timeout: Duration,
    ) -> Result<SkinChangeOutcome> {
        let auth = self.msa_client()?;
        let (mut account, mut creds) = if creds.minecraft_token_valid_at(unix_millis() / 1000) {
            (stored, creds)
        } else {
            self.renew_microsoft(&stored, &creds).await?
        };
        let previous = account.skin.clone();
        let mut reply = send_microsoft(&auth, &creds, change, timeout).await;
        if matches!(reply, Ok(WriteReply::Unauthorized)) {
            tracing::info!(
                uuid = %account.uuid,
                step = change.step(),
                "Minecraft 令牌被皮肤服务拒绝，走一遍令牌链后重发一次"
            );
            (account, creds) = self.renew_microsoft(&account, &creds).await?;
            reply = send_microsoft(&auth, &creds, change, timeout).await;
            if matches!(reply, Ok(WriteReply::Unauthorized)) {
                return Err(AuthError::Response {
                    context: change.step(),
                    detail: "HTTP 401".into(),
                }
                .into());
            }
        }
        let read_back = async {
            auth.active_profile_skin(minecraft_token(&creds))
                .await
                .map(Readback::Microsoft)
        };
        self.settle_skin_change(&account.uuid, change, previous, reply, read_back)
            .await
    }

    async fn change_authlib_skin(
        &self,
        stored: Account,
        creds: YggdrasilCredentials,
        change: &SkinChange,
        timeout: Duration,
    ) -> Result<SkinChangeOutcome> {
        let client = self.yggdrasil(&creds.api_root);
        let (mut account, mut creds) = if client
            .validate(&creds.access_token, Some(&creds.client_token))
            .await?
        {
            (stored, creds)
        } else {
            self.renew_authlib(&stored, &creds).await?
        };
        // 站点随时可能改设置，能不能传以此刻的档案为准。清除皮肤规范没有限制，不查。
        if matches!(change, SkinChange::Upload { .. })
            && !uploadable_of(client.session_profile(&account.uuid).await?).skin
        {
            return Err(AuthError::TextureUploadNotAllowed { texture: "skin" }.into());
        }
        let previous = account.skin.clone();
        let mut reply = send_authlib(&client, &creds, &account.uuid, change, timeout).await;
        if matches!(reply, Ok(WriteReply::Unauthorized)) {
            if client
                .validate(&creds.access_token, Some(&creds.client_token))
                .await?
            {
                return Err(token_refused(change));
            }
            tracing::info!(
                uuid = %account.uuid,
                step = change.step(),
                "外置令牌已失效，刷新后重发一次"
            );
            (account, creds) = self.renew_authlib(&account, &creds).await?;
            reply = send_authlib(&client, &creds, &account.uuid, change, timeout).await;
            if matches!(reply, Ok(WriteReply::Unauthorized)) {
                return Err(token_refused(change));
            }
        }
        let read_back = async {
            client
                .session_profile(&account.uuid)
                .await
                .map(Readback::Authlib)
        };
        self.settle_skin_change(&account.uuid, change, previous, reply, read_back)
            .await
    }

    /// 走一遍微软令牌链，交回写回之后的账户与它的凭据。要重新登录时账户已落成失效、报 ReloginRequired。
    async fn renew_microsoft(
        &self,
        account: &Account,
        creds: &MicrosoftCredentials,
    ) -> Result<(Account, MicrosoftCredentials)> {
        let fresh = self
            .refresh_microsoft(account, &creds.refresh_token)
            .await?;
        let creds = match &fresh.credentials {
            AccountCredentials::Microsoft(creds) => creds.clone(),
            other => unreachable!("令牌链写回的总是微软凭据，得到 {:?}", other.account_type()),
        };
        Ok((fresh, creds))
    }

    /// 刷新外置令牌，交回写回之后的账户与它的凭据。落樱正在退出时报 Cancelled，旧令牌原样留着。
    async fn renew_authlib(
        &self,
        account: &Account,
        creds: &YggdrasilCredentials,
    ) -> Result<(Account, YggdrasilCredentials)> {
        let fresh = self.refresh_authlib(account, creds).await?;
        let creds = match &fresh.credentials {
            AccountCredentials::AuthlibInjector(creds) => creds.clone(),
            other => unreachable!(
                "外置刷新写回的总是外置凭据，得到 {:?}",
                other.account_type()
            ),
        };
        Ok((fresh, creds))
    }

    /// 按回音判定换没换上，换上了就写回账户记录。
    ///
    /// 回音是档案（正版）时直接用它；服务器只说收下了时读回档案。超时或断开时服务器可能已经收下，读回确认换上了就算
    /// 成功，确认不了才报网络错误。服务器接受了、读回却还不是新皮肤时报成功并带 `stale`，记录里的皮肤不动：
    /// 有的站点档案要过一会儿才更新，拿旧档案盖掉记录只会让界面换回旧图。
    async fn settle_skin_change(
        &self,
        uuid: &str,
        change: &SkinChange,
        previous: Option<SkinRef>,
        reply: petalfall_auth::Result<WriteReply>,
        read_back: impl Future<Output = petalfall_auth::Result<Readback>>,
    ) -> Result<SkinChangeOutcome> {
        let (readback, unconfirmed) = match reply {
            Ok(WriteReply::Profile(profile)) => {
                (Some(Readback::Microsoft(profile.textures.skin)), None)
            }
            Ok(WriteReply::Accepted) => (read_back_or_warn(uuid, change, read_back).await, None),
            Ok(WriteReply::Unauthorized) => {
                unreachable!("401 在发请求那一步已换过令牌重发并处理")
            }
            Err(AuthError::Http { source, .. }) => {
                tracing::warn!(
                    uuid,
                    step = change.step(),
                    error = %source,
                    "写请求超时或断开，读回档案确认是否已经生效"
                );
                (
                    read_back_or_warn(uuid, change, read_back).await,
                    Some(source),
                )
            }
            Err(err) => return Err(err.into()),
        };
        let applied = match &readback {
            Some(readback) => {
                self.took_effect(change, previous.as_ref(), readback.skin())
                    .await
            }
            None => false,
        };
        if let (Some(readback), true) = (readback, applied) {
            let account = self.write_back(uuid, readback).await?;
            return Ok(SkinChangeOutcome {
                account,
                previous,
                stale: false,
            });
        }
        if let Some(source) = unconfirmed {
            return Err(AuthError::Http {
                context: change.unconfirmed(),
                source,
            }
            .into());
        }
        tracing::info!(
            uuid,
            step = change.step(),
            "服务器接受了，读回的档案还不是新皮肤，账户记录里的皮肤不动"
        );
        let lookup = uuid.to_owned();
        let account = self
            .blocking(move |petalfall| petalfall.find_account(&lookup))
            .await?;
        Ok(SkinChangeOutcome {
            account,
            previous,
            stale: true,
        })
    }

    /// 读回的皮肤是不是这次要的：上传要地址变了，或地址没变但就是同一张图；恢复默认要没有皮肤了，或地址变了。
    async fn took_effect(
        &self,
        change: &SkinChange,
        previous: Option<&SkinRef>,
        now: Option<&SkinRef>,
    ) -> bool {
        let previous_url = previous.map(|skin| skin.url.as_str());
        match (change, now) {
            (SkinChange::Reset, None) => true,
            (SkinChange::Reset, Some(now)) => previous_url != Some(now.url.as_str()),
            (SkinChange::Upload { .. }, None) => false,
            (SkinChange::Upload { png, .. }, Some(now)) => match previous {
                Some(previous) if previous.url == now.url => self.same_pixels(png, previous).await,
                _ => true,
            },
        }
    }

    /// 传的这张与换之前那张是不是同一张图：材质地址按图片内容取名，传同一张图地址不变。只读皮肤缓存，不下载。
    async fn same_pixels(&self, png: &[u8], previous: &SkinRef) -> bool {
        let Some(cached) = self.texture_service().cached_skin_pixels(previous).await else {
            return false;
        };
        crate::art::skin_pixels(png).is_some_and(|uploaded| uploaded == cached)
    }

    /// 把读回的档案写进账户记录。账户在等回音期间被删了就不写，不能写出一个复活的账户。
    async fn write_back(&self, uuid: &str, readback: Readback) -> Result<Option<Account>> {
        let target = uuid.to_owned();
        let written = self
            .blocking(move |petalfall| {
                petalfall.update_credential_account(&target, |stored| readback.apply(stored))
            })
            .await;
        match written {
            Ok(account) => Ok(Some(account)),
            Err(CoreError::Auth(AuthError::AccountNotFound(_))) => {
                tracing::info!(uuid, "皮肤已经换上，账户在等回音期间被删除，没有写回");
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }
}

// ---- 以下涉及凭据库（DPAPI），只在 Windows 上跑 ----

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::auth::{AuthServerInfo, authlib_account};
    use petalfall_auth::GameProfile;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    const MS_UUID: &str = "0123456789abcdef0123456789abcdef";
    const HERO: &str = "1111111111111111aaaaaaaaaaaaaaaa";
    const SKINS: &str = "/minecraft/profile/skins";
    const ACTIVE_SKIN: &str = "/minecraft/profile/skins/active";
    const PROFILE: &str = "/minecraft/profile";
    /// 以它为时限的写请求，遇上 2 秒才回的端点必然超时。
    const SHORT: Duration = Duration::from_millis(300);

    fn petalfall_at(data_dir: &std::path::Path) -> Petalfall {
        Petalfall::for_test(
            crate::config::PetalfallConfig {
                msa_client_id: Some("test-client-id".into()),
                ..crate::config::PetalfallConfig::default()
            },
            data_dir.to_path_buf(),
            data_dir.to_path_buf(),
        )
    }

    fn endpoints(oauth: &MockServer, rest: &MockServer) -> petalfall_auth::MsaEndpoints {
        petalfall_auth::MsaEndpoints {
            oauth_base: oauth.uri(),
            xbl_authenticate: format!("{}/xbl", rest.uri()),
            xsts_authorize: format!("{}/xsts", rest.uri()),
            minecraft_base: rest.uri(),
        }
    }

    /// 一个门面：数据目录在 `tmp`，微软各端点都指向 `server`。
    fn facade(tmp: &tempfile::TempDir, server: &MockServer) -> Petalfall {
        petalfall_at(tmp.path()).with_msa_endpoints(endpoints(server, server))
    }

    fn skin_at(server: &MockServer, name: &str, model: SkinModel) -> SkinRef {
        SkinRef {
            url: format!("{}/textures/{name}", server.uri()),
            model,
        }
    }

    /// 一张 64x64 的纯色皮肤，`red` 不同像素就不同。
    fn skin_png(red: u8) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(64, 64, image::Rgba([red, 80, 120, 255]));
        let mut png = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    fn upload(png: Vec<u8>, model: SkinModel) -> SkinChange {
        SkinChange::Upload {
            png: Arc::new(png),
            model,
        }
    }

    /// 让材质服务把 `skin` 下进皮肤缓存（mock 上那个地址回 `png`），换之前那张才有像素可比。
    async fn cache_skin(petalfall: &Petalfall, server: &MockServer, skin: &SkinRef, png: Vec<u8>) {
        let at = skin.url.strip_prefix(&server.uri()).unwrap().to_owned();
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_raw(png, "image/png"))
            .mount(server)
            .await;
        petalfall
            .texture_service()
            .skin_info(skin)
            .await
            .expect("换之前的皮肤下进了缓存");
    }

    /// 正版档案：启用的皮肤是 `skin`，没有为空列表（恢复默认之后）。
    fn profile_reply(skin: Option<&SkinRef>) -> ResponseTemplate {
        let skins = match skin {
            Some(skin) => json!([{
                "id": "s", "state": "ACTIVE", "url": skin.url,
                "variant": match skin.model { SkinModel::Wide => "CLASSIC", SkinModel::Slim => "SLIM" }
            }]),
            None => json!([]),
        };
        ResponseTemplate::new(200).set_body_json(json!({
            "id": MS_UUID, "name": "PetalPlayer", "skins": skins
        }))
    }

    /// 令牌链里令牌端点之后的几步：XBL、XSTS、换出 Minecraft 令牌 MC-NEW，档案里是 `skin`。
    async fn mount_xbox_chain(server: &MockServer, skin: &SkinRef) {
        Mock::given(method("POST"))
            .and(path("/xbl"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "Token": "xbl", "DisplayClaims": { "xui": [ { "uhs": "theuhs" } ] }
            })))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/xsts"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "Token": "xsts", "DisplayClaims": { "xui": [ { "uhs": "theuhs", "xid": "2535" } ] }
            })))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/authentication/login_with_xbox"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "MC-NEW", "expires_in": 86400
            })))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path(PROFILE))
            .respond_with(profile_reply(Some(skin)))
            .mount(server)
            .await;
    }

    fn rotated_token() -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "rotated-refresh", "expires_in": 3600
        }))
    }

    /// 整条令牌链都在 `server` 上。
    async fn mount_token_chain(server: &MockServer, skin: &SkinRef) {
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(rotated_token())
            .mount(server)
            .await;
        mount_xbox_chain(server, skin).await;
    }

    /// 存一个微软账户：Minecraft 令牌 MC-OLD 还有一小时（`valid`）或早已过期，皮肤是 `skin`。
    fn store_microsoft(petalfall: &Petalfall, valid: bool, skin: Option<SkinRef>) -> Account {
        let expires_at = if valid {
            unix_millis() / 1000 + 3600
        } else {
            1
        };
        let account = Account {
            skin,
            ..Account::new(
                MS_UUID,
                "PetalPlayer",
                AccountCredentials::Microsoft(MicrosoftCredentials {
                    refresh_token: "old-refresh".into(),
                    minecraft_token: Some("MC-OLD".into()),
                    minecraft_expires_at: Some(expires_at),
                }),
            )
        };
        petalfall.store_login(account).unwrap()
    }

    async fn requests(server: &MockServer, verb: &str, endpoint: &str) -> Vec<Request> {
        server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.method.as_str() == verb && r.url.path() == endpoint)
            .collect()
    }

    fn bearer(request: &Request) -> &str {
        request
            .headers
            .get("authorization")
            .expect("写请求带 Authorization")
            .to_str()
            .unwrap()
    }

    fn stored(tmp: &tempfile::TempDir, uuid: &str) -> Option<Account> {
        petalfall_at(tmp.path()).find_account(uuid).unwrap()
    }

    /// 把响应扣在 mock 里，请求一到先报到，等用例放行才答：按事件排先后，不靠响应延迟凑窗口。扣着的时候这台 mock
    /// 的服务线程停在这里，`received_requests` 也拿不到锁，所以到没到看 [`ReplyGate::arrived`]。
    struct HeldReply {
        reply: ResponseTemplate,
        arrived: tokio::sync::mpsc::UnboundedSender<()>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl wiremock::Respond for HeldReply {
        fn respond(&self, _request: &Request) -> ResponseTemplate {
            // 两处出错都只说明用例已经失败退出、闸被丢掉了，这时放开服务线程，mock 才收得了尾。
            let _ = self.arrived.send(());
            let _ = self.release.lock().unwrap().recv();
            self.reply.clone()
        }
    }

    /// 用例手里的那一头。声明在 `MockServer` 之后：用例中途失败时它先丢，服务线程先放开。
    struct ReplyGate {
        arrived: tokio::sync::mpsc::UnboundedReceiver<()>,
        release: std::sync::mpsc::Sender<()>,
    }

    impl ReplyGate {
        async fn arrived(&mut self) {
            tokio::time::timeout(Duration::from_secs(15), self.arrived.recv())
                .await
                .expect("15 秒内没等到要扣下的请求")
                .expect("应答器不会先于用例消失");
        }

        fn release(&self) {
            self.release.send(()).expect("应答器不会先于用例消失");
        }
    }

    fn hold(reply: ResponseTemplate) -> (HeldReply, ReplyGate) {
        let (arrived_tx, arrived_rx) = tokio::sync::mpsc::unbounded_channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        (
            HeldReply {
                reply,
                arrived: arrived_tx,
                release: Mutex::new(release_rx),
            },
            ReplyGate {
                arrived: arrived_rx,
                release: release_tx,
            },
        )
    }

    /// 回包就是换完的档案：直接写回，不再读一遍档案；`previous` 是换之前的皮肤，令牌还有效就不续期。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn microsoft_upload_writes_back_the_profile_in_the_reply() {
        let server = MockServer::start().await;
        let old = skin_at(&server, "old", SkinModel::Wide);
        let new = skin_at(&server, "new", SkinModel::Slim);
        Mock::given(method("POST"))
            .and(path(SKINS))
            .respond_with(profile_reply(Some(&new)))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(PROFILE))
            .respond_with(profile_reply(Some(&new)))
            .expect(0)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        store_microsoft(&petalfall, true, Some(old.clone()));

        let outcome = petalfall
            .change_skin(MS_UUID, upload(skin_png(1), SkinModel::Slim))
            .await
            .unwrap();

        assert_eq!(outcome.previous, Some(old));
        assert!(!outcome.stale);
        assert_eq!(outcome.account.unwrap().skin, Some(new.clone()));
        assert_eq!(stored(&tmp, MS_UUID).unwrap().skin, Some(new));
        let uploads = requests(&server, "POST", SKINS).await;
        assert_eq!(bearer(&uploads[0]), "Bearer MC-OLD");
        assert!(requests(&server, "POST", "/token").await.is_empty());
    }

    /// 令牌过期：先走一遍令牌链，拿新令牌上传；续出来的凭据落盘，`previous` 是续期之后库里的那份。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn expired_microsoft_token_is_renewed_before_uploading() {
        let server = MockServer::start().await;
        let old = skin_at(&server, "old", SkinModel::Wide);
        let new = skin_at(&server, "new", SkinModel::Slim);
        mount_token_chain(&server, &old).await;
        Mock::given(method("POST"))
            .and(path(SKINS))
            .respond_with(profile_reply(Some(&new)))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        store_microsoft(&petalfall, false, None);

        let outcome = petalfall
            .change_skin(MS_UUID, upload(skin_png(1), SkinModel::Slim))
            .await
            .unwrap();

        assert_eq!(outcome.previous, Some(old));
        assert_eq!(requests(&server, "POST", "/token").await.len(), 1);
        let uploads = requests(&server, "POST", SKINS).await;
        assert_eq!(bearer(&uploads[0]), "Bearer MC-NEW");
        let kept = stored(&tmp, MS_UUID).unwrap();
        assert_eq!(kept.skin, Some(new));
        match &kept.credentials {
            AccountCredentials::Microsoft(creds) => {
                assert_eq!(creds.refresh_token, "rotated-refresh");
                assert_eq!(creds.minecraft_token.as_deref(), Some("MC-NEW"));
            }
            other => panic!("期望微软凭据，得到 {other:?}"),
        }
    }

    /// 401：走一遍令牌链后重发一次，只重发一次。换过令牌仍是 401 就报错，不再发第三次。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_401_renews_the_token_and_resends_once() {
        let server = MockServer::start().await;
        let old = skin_at(&server, "old", SkinModel::Wide);
        let new = skin_at(&server, "new", SkinModel::Slim);
        mount_token_chain(&server, &old).await;
        Mock::given(method("POST"))
            .and(path(SKINS))
            .respond_with(ResponseTemplate::new(401))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(SKINS))
            .respond_with(profile_reply(Some(&new)))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        store_microsoft(&petalfall, true, Some(old));

        let outcome = petalfall
            .change_skin(MS_UUID, upload(skin_png(1), SkinModel::Slim))
            .await
            .unwrap();
        assert_eq!(outcome.account.unwrap().skin, Some(new));
        let uploads = requests(&server, "POST", SKINS).await;
        let tokens: Vec<_> = uploads.iter().map(bearer).collect();
        assert_eq!(tokens, ["Bearer MC-OLD", "Bearer MC-NEW"]);
        assert_eq!(requests(&server, "POST", "/token").await.len(), 1);

        server.reset().await;
        mount_token_chain(&server, &skin_at(&server, "old", SkinModel::Wide)).await;
        Mock::given(method("POST"))
            .and(path(SKINS))
            .respond_with(ResponseTemplate::new(401))
            .expect(2)
            .mount(&server)
            .await;
        let err = petalfall
            .change_skin(MS_UUID, upload(skin_png(1), SkinModel::Slim))
            .await
            .unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::Auth(AuthError::Response { context: "更换皮肤", detail })
                    if detail == "HTTP 401"
            ),
            "{err:?}"
        );
        assert_eq!(requests(&server, "POST", "/token").await.len(), 1);
    }

    /// 429 不重试，之后这个账户进冷却：冷却期内上传与恢复默认都不发请求，报出剩余秒数。服务器给了 Retry-After
    /// 按它冷却，没给按默认的 120 秒。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rate_limited_write_cools_the_account_down() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(SKINS))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "90"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path(ACTIVE_SKIN))
            .respond_with(profile_reply(None))
            .expect(0)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        store_microsoft(&petalfall, true, None);

        let err = petalfall
            .change_skin(MS_UUID, upload(skin_png(1), SkinModel::Wide))
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::Auth(AuthError::RateLimited {
                    step: "更换皮肤",
                    retry_after: Some(90)
                })
            ),
            "{err:?}"
        );
        for change in [upload(skin_png(1), SkinModel::Wide), SkinChange::Reset] {
            let err = petalfall.change_skin(MS_UUID, change).await.unwrap_err();
            assert!(
                matches!(
                    err,
                    CoreError::Auth(AuthError::RateLimited { retry_after: Some(left), .. })
                        if (89..=90).contains(&left)
                ),
                "{err:?}"
            );
        }
        assert_eq!(requests(&server, "POST", SKINS).await.len(), 1);

        let quiet = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(SKINS))
            .respond_with(ResponseTemplate::new(429))
            .expect(1)
            .mount(&quiet)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &quiet);
        store_microsoft(&petalfall, true, None);
        let err = petalfall
            .change_skin(MS_UUID, upload(skin_png(1), SkinModel::Wide))
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::Auth(AuthError::RateLimited {
                    retry_after: None,
                    ..
                })
            ),
            "{err:?}"
        );
        let err = petalfall
            .change_skin(MS_UUID, upload(skin_png(1), SkinModel::Wide))
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::Auth(AuthError::RateLimited { retry_after: Some(left), .. })
                    if (119..=120).contains(&left)
            ),
            "{err:?}"
        );
    }

    /// 上传端点 2 秒才回，以 300 毫秒时限上传 `png` 必然超时；读回的档案里地址变了（`moved`）或还是 OLD。换之前的
    /// 皮肤 OLD 已在缓存里，像素是 `skin_png(1)`。读回只发一次。
    async fn upload_timing_out(
        png: Vec<u8>,
        moved: bool,
    ) -> (Result<SkinChangeOutcome>, MockServer, tempfile::TempDir) {
        let server = MockServer::start().await;
        let old = skin_at(&server, "old", SkinModel::Wide);
        let new = skin_at(&server, "new", SkinModel::Slim);
        Mock::given(method("POST"))
            .and(path(SKINS))
            .respond_with(profile_reply(Some(&new)).set_delay(Duration::from_secs(2)))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(PROFILE))
            .respond_with(profile_reply(Some(if moved { &new } else { &old })))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        store_microsoft(&petalfall, true, Some(old.clone()));
        cache_skin(&petalfall, &server, &old, skin_png(1)).await;

        let outcome = petalfall
            .change_skin_within(MS_UUID, upload(png, SkinModel::Slim), SHORT)
            .await;
        (outcome, server, tmp)
    }

    /// 超时：服务器可能已经收下了，读回档案判定。地址变了算换上；地址没变但传的就是原来那张也算；都不是就确认
    /// 不了，报网络错误并说明已经读过档案。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn timed_out_upload_is_judged_by_reading_the_profile_back() {
        let (outcome, server, tmp) = upload_timing_out(skin_png(2), true).await;
        let outcome = outcome.unwrap();
        assert!(!outcome.stale);
        let new = skin_at(&server, "new", SkinModel::Slim);
        assert_eq!(stored(&tmp, MS_UUID).unwrap().skin, Some(new));

        let (outcome, server, tmp) = upload_timing_out(skin_png(1), false).await;
        assert!(!outcome.unwrap().stale);
        let old = skin_at(&server, "old", SkinModel::Wide);
        assert_eq!(stored(&tmp, MS_UUID).unwrap().skin, Some(old));

        let (outcome, server, tmp) = upload_timing_out(skin_png(2), false).await;
        match outcome {
            Err(CoreError::Auth(AuthError::Http { context, source })) => {
                assert_eq!(context, "更换皮肤：未能确认是否已更换，已重新读取档案");
                assert!(source.is_timeout(), "{source:?}");
            }
            other => panic!("期望确认不了的网络错误，得到 {other:?}"),
        }
        let old = skin_at(&server, "old", SkinModel::Wide);
        assert_eq!(stored(&tmp, MS_UUID).unwrap().skin, Some(old));
    }

    /// 恢复默认：回包是档案时只发一次 DELETE，不再读档案；回包为空时补读一次。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reset_reads_back_only_when_the_reply_is_not_a_profile() {
        let server = MockServer::start().await;
        let old = skin_at(&server, "old", SkinModel::Slim);
        Mock::given(method("DELETE"))
            .and(path(ACTIVE_SKIN))
            .respond_with(profile_reply(None))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(PROFILE))
            .respond_with(profile_reply(None))
            .expect(0)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        store_microsoft(&petalfall, true, Some(old.clone()));

        let outcome = petalfall
            .change_skin(MS_UUID, SkinChange::Reset)
            .await
            .unwrap();
        assert_eq!(outcome.previous, Some(old.clone()));
        assert!(!outcome.stale);
        assert_eq!(outcome.account.unwrap().skin, None);
        assert_eq!(stored(&tmp, MS_UUID).unwrap().skin, None);
        server.verify().await;

        server.reset().await;
        Mock::given(method("DELETE"))
            .and(path(ACTIVE_SKIN))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(PROFILE))
            .respond_with(profile_reply(None))
            .expect(1)
            .mount(&server)
            .await;
        store_microsoft(&petalfall, true, Some(old.clone()));
        let outcome = petalfall
            .change_skin(MS_UUID, SkinChange::Reset)
            .await
            .unwrap();
        assert_eq!(outcome.previous, Some(old));
        assert!(!outcome.stale);
        assert_eq!(stored(&tmp, MS_UUID).unwrap().skin, None);
    }

    /// 服务器接受了，档案里的地址却没变：传的不是原来那张就当档案还没更新，报成功带 stale，记录里的皮肤不动；
    /// 传的就是原来那张，地址本该不变，算换上了。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unchanged_address_is_stale_unless_the_pixels_match() {
        let server = MockServer::start().await;
        let old = skin_at(&server, "old", SkinModel::Wide);
        Mock::given(method("POST"))
            .and(path(SKINS))
            .respond_with(profile_reply(Some(&old)))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        store_microsoft(&petalfall, true, Some(old.clone()));
        cache_skin(&petalfall, &server, &old, skin_png(1)).await;

        let outcome = petalfall
            .change_skin(MS_UUID, upload(skin_png(2), SkinModel::Slim))
            .await
            .unwrap();
        assert!(outcome.stale);
        assert_eq!(outcome.previous, Some(old.clone()));
        assert_eq!(outcome.account.unwrap().skin, Some(old.clone()));

        let outcome = petalfall
            .change_skin(MS_UUID, upload(skin_png(1), SkinModel::Wide))
            .await
            .unwrap();
        assert!(!outcome.stale);
        assert_eq!(stored(&tmp, MS_UUID).unwrap().skin, Some(old));
    }

    /// 上传与一次正在进行的续期排同一把闸：续期落盘之前不发写请求，之后用续出来的令牌。没有闸的话，换皮肤会拿着
    /// 库里的旧令牌先发出去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn upload_queues_behind_a_renewal_in_progress() {
        let oauth = MockServer::start().await;
        let server = MockServer::start().await;
        let old = skin_at(&server, "old", SkinModel::Wide);
        let new = skin_at(&server, "new", SkinModel::Slim);
        let (reply, mut renewal) = hold(rotated_token());
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(reply)
            .mount(&oauth)
            .await;
        mount_xbox_chain(&server, &old).await;
        Mock::given(method("POST"))
            .and(path(SKINS))
            .respond_with(profile_reply(Some(&new)))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(endpoints(&oauth, &server));
        store_microsoft(&petalfall, true, Some(old));

        let refreshing = {
            let petalfall = petalfall.clone();
            tokio::spawn(async move { petalfall.refresh_account(MS_UUID).await })
        };
        renewal.arrived().await;
        let changing = {
            let petalfall = petalfall.clone();
            tokio::spawn(async move {
                petalfall
                    .change_skin(MS_UUID, upload(skin_png(1), SkinModel::Slim))
                    .await
            })
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            requests(&server, "POST", SKINS).await.is_empty(),
            "续期还没落盘，换皮肤不该先发"
        );
        renewal.release();

        refreshing.await.unwrap().unwrap();
        let outcome = changing.await.unwrap().unwrap();
        assert_eq!(outcome.account.unwrap().skin, Some(new));
        let uploads = requests(&server, "POST", SKINS).await;
        assert_eq!(bearer(&uploads[0]), "Bearer MC-NEW");
    }

    /// 等回音期间账户被删了：服务器上已经换上，结局里没有账户，也不报错；库里不会被写出一个复活的账户。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn account_removed_while_uploading_is_not_brought_back() {
        let server = MockServer::start().await;
        let old = skin_at(&server, "old", SkinModel::Wide);
        let new = skin_at(&server, "new", SkinModel::Slim);
        let (reply, mut gate) = hold(profile_reply(Some(&new)));
        Mock::given(method("POST"))
            .and(path(SKINS))
            .respond_with(reply)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        store_microsoft(&petalfall, true, Some(old.clone()));

        let changing = {
            let petalfall = petalfall.clone();
            tokio::spawn(async move {
                petalfall
                    .change_skin(MS_UUID, upload(skin_png(1), SkinModel::Slim))
                    .await
            })
        };
        gate.arrived().await;
        petalfall.remove_account(MS_UUID).unwrap();
        gate.release();

        let outcome = changing.await.unwrap().unwrap();
        assert_eq!(outcome.account, None);
        assert_eq!(outcome.previous, Some(old));
        assert!(!outcome.stale);
        assert_eq!(stored(&tmp, MS_UUID), None);
    }

    /// 换皮肤失败不留给排在后面的启动沿用：启动拿到闸后照常自己续期。把写请求的失败记进后台续期的失败表，这里的
    /// 启动会不联网就沿用它。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failed_upload_is_not_reused_by_a_queued_launch() {
        let server = MockServer::start().await;
        let old = skin_at(&server, "old", SkinModel::Wide);
        mount_token_chain(&server, &old).await;
        let (reply, mut gate) = hold(ResponseTemplate::new(503));
        Mock::given(method("POST"))
            .and(path(SKINS))
            .respond_with(reply)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        store_microsoft(&petalfall, true, Some(old));

        let changing = {
            let petalfall = petalfall.clone();
            tokio::spawn(async move {
                petalfall
                    .change_skin(MS_UUID, upload(skin_png(1), SkinModel::Slim))
                    .await
            })
        };
        gate.arrived().await;
        // 换皮肤还拿着闸：令牌改成过期，排在后面的启动拿到闸后就得自己续期。
        let expired = petalfall
            .update_credential_account(MS_UUID, |stored| {
                if let AccountCredentials::Microsoft(creds) = &mut stored.credentials {
                    creds.minecraft_expires_at = Some(1);
                }
            })
            .unwrap();
        let launching = {
            let petalfall = petalfall.clone();
            tokio::spawn(async move { petalfall.ensure_account_fresh_timed(&expired).await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        gate.release();

        let err = changing.await.unwrap().unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::Auth(AuthError::ServiceUnavailable { status: 503, .. })
            ),
            "{err:?}"
        );
        let (fresh, timing) = launching.await.unwrap();
        fresh.unwrap();
        assert!(
            timing.queued > Duration::ZERO,
            "启动没排在换皮肤后面：{timing:?}"
        );
        assert!(!timing.reused_failure, "{timing:?}");
        assert!(timing.online.is_some(), "{timing:?}");
    }

    /// 离线账户、已失效账户：换皮肤与查能传什么都拒，一个请求都不发；账户不存在报 AccountNotFound。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn offline_and_expired_accounts_are_refused_without_requests() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        let offline = petalfall.add_offline_account("Steve", None).unwrap();
        petalfall
            .store_login(Account {
                status: AccountStatus::Expired,
                ..store_microsoft(&petalfall, true, None)
            })
            .unwrap();

        for (uuid, reason) in [
            (offline.uuid.as_str(), SkinChangeRefusal::OfflineAccount),
            (MS_UUID, SkinChangeRefusal::Expired),
        ] {
            let refusals = [
                petalfall
                    .change_skin(uuid, upload(skin_png(1), SkinModel::Wide))
                    .await
                    .unwrap_err(),
                petalfall
                    .change_skin(uuid, SkinChange::Reset)
                    .await
                    .unwrap_err(),
                petalfall.skin_upload_options(uuid).await.unwrap_err(),
            ];
            for err in refusals {
                assert!(
                    matches!(
                        &err,
                        CoreError::SkinChangeRefused { uuid: refused, reason: got }
                            if refused == uuid && *got == reason
                    ),
                    "{err:?}"
                );
            }
        }
        let missing = "ffffffffffffffffffffffffffffffff";
        let err = petalfall
            .change_skin(missing, SkinChange::Reset)
            .await
            .unwrap_err();
        assert!(
            matches!(err, CoreError::Auth(AuthError::AccountNotFound(_))),
            "{err:?}"
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    fn session_path() -> String {
        format!("/sessionserver/session/minecraft/profile/{HERO}")
    }

    fn texture_path() -> String {
        format!("/api/user/profile/{HERO}/skin")
    }

    /// 外置会话档案：名字 `name`、皮肤 `skin`，`uploadable` 为 uploadableTextures 的值（None 为没有这一项）。
    fn session_profile(
        name: &str,
        skin: Option<&SkinRef>,
        uploadable: Option<&str>,
    ) -> ResponseTemplate {
        let mut properties = Vec::new();
        if let Some(skin) = skin {
            let mut entry = json!({ "url": skin.url });
            if skin.model == SkinModel::Slim {
                entry["metadata"] = json!({ "model": "slim" });
            }
            let textures = base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                json!({ "textures": { "SKIN": entry } }).to_string(),
            );
            properties.push(json!({ "name": "textures", "value": textures }));
        }
        if let Some(value) = uploadable {
            properties.push(json!({ "name": "uploadableTextures", "value": value }));
        }
        ResponseTemplate::new(200).set_body_json(json!({
            "id": HERO, "name": name, "properties": properties
        }))
    }

    /// 前 `times` 次档案请求回 `first`，之后回 `then`。
    async fn mount_profiles(
        server: &MockServer,
        times: u64,
        first: ResponseTemplate,
        then: ResponseTemplate,
    ) {
        Mock::given(method("GET"))
            .and(path(session_path()))
            .respond_with(first)
            .up_to_n_times(times)
            .with_priority(1)
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path(session_path()))
            .respond_with(then)
            .mount(server)
            .await;
    }

    async fn mount_validate(server: &MockServer, valid: bool) {
        let reply = if valid {
            ResponseTemplate::new(204)
        } else {
            ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
            }))
        };
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(reply)
            .mount(server)
            .await;
    }

    /// 存一个外置账户：令牌 acc，名字 Hero，皮肤 `skin`。
    fn store_authlib(petalfall: &Petalfall, server: &MockServer, skin: Option<SkinRef>) -> Account {
        let info = AuthServerInfo {
            api_root: format!("{}/", server.uri()),
            server_name: "Petal Skin".into(),
            host: "127.0.0.1".into(),
        };
        petalfall
            .store_login(authlib_account(
                &info,
                "hero@example.com",
                "acc".into(),
                "cli".into(),
                GameProfile {
                    id: HERO.into(),
                    name: "Hero".into(),
                },
                skin,
            ))
            .unwrap()
    }

    /// 外置上传：先校验令牌，查过档案允许传皮肤才 PUT；204 之后读回会话档案，皮肤与名字一并写回。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn authlib_upload_validates_then_writes_back_the_profile_read_afterwards() {
        let server = MockServer::start().await;
        let old = skin_at(&server, "old", SkinModel::Wide);
        let new = skin_at(&server, "new", SkinModel::Slim);
        mount_validate(&server, true).await;
        mount_profiles(
            &server,
            1,
            session_profile("Hero", Some(&old), Some("skin,cape")),
            session_profile("HeroRenamed", Some(&new), Some("skin,cape")),
        )
        .await;
        Mock::given(method("PUT"))
            .and(path(texture_path()))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        store_authlib(&petalfall, &server, Some(old.clone()));

        let outcome = petalfall
            .change_skin(HERO, upload(skin_png(1), SkinModel::Slim))
            .await
            .unwrap();

        assert_eq!(outcome.previous, Some(old));
        assert!(!outcome.stale);
        let kept = stored(&tmp, HERO).unwrap();
        assert_eq!(kept.skin, Some(new));
        assert_eq!(kept.name, "HeroRenamed");
        assert_eq!(kept.status, AccountStatus::Ok);
        let order: Vec<_> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| format!("{} {}", r.method, r.url.path()))
            .collect();
        assert_eq!(
            order,
            [
                "POST /authserver/validate".to_owned(),
                format!("GET {}", session_path()),
                format!("PUT {}", texture_path()),
                format!("GET {}", session_path()),
            ]
        );
        let puts = requests(&server, "PUT", &texture_path()).await;
        assert_eq!(bearer(&puts[0]), "Bearer acc");
    }

    /// 外置令牌失效时先刷新再上传，刷新经过令牌轮换的闸：落樱正在退出时报取消，一个刷新请求都不发，旧令牌原样留着；
    /// 重新开闸后用刷新出来的令牌上传。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn expired_authlib_token_is_refreshed_first_unless_quitting() {
        let server = MockServer::start().await;
        let old = skin_at(&server, "old", SkinModel::Wide);
        let new = skin_at(&server, "new", SkinModel::Slim);
        mount_validate(&server, false).await;
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "accessToken": "rotated", "clientToken": "cli",
                "selectedProfile": { "id": HERO, "name": "Hero" }
            })))
            .mount(&server)
            .await;
        // 刷新之后同步档案、上传前查能不能传，各读一次旧档案；上传之后读回新档案。
        mount_profiles(
            &server,
            2,
            session_profile("Hero", Some(&old), Some("skin")),
            session_profile("Hero", Some(&new), Some("skin")),
        )
        .await;
        Mock::given(method("PUT"))
            .and(path(texture_path()))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        store_authlib(&petalfall, &server, Some(old.clone()));

        let gate = petalfall.rotation_gate();
        gate.stop(Duration::from_secs(1)).await;
        let err = petalfall
            .change_skin(HERO, upload(skin_png(1), SkinModel::Slim))
            .await
            .unwrap_err();
        assert!(err.is_cancelled(), "{err:?}");
        assert!(
            requests(&server, "POST", "/authserver/refresh")
                .await
                .is_empty()
        );
        assert!(requests(&server, "PUT", &texture_path()).await.is_empty());
        match &stored(&tmp, HERO).unwrap().credentials {
            AccountCredentials::AuthlibInjector(creds) => assert_eq!(creds.access_token, "acc"),
            other => panic!("期望外置凭据，得到 {other:?}"),
        }

        gate.resume();
        let outcome = petalfall
            .change_skin(HERO, upload(skin_png(1), SkinModel::Slim))
            .await
            .unwrap();
        assert_eq!(outcome.previous, Some(old));
        assert_eq!(stored(&tmp, HERO).unwrap().skin, Some(new));
        let puts = requests(&server, "PUT", &texture_path()).await;
        assert_eq!(bearer(&puts[0]), "Bearer rotated");
    }

    /// 服务器的 uploadableTextures 不含 skin：上传报不允许、不发 PUT，查能传什么照实回答；清除皮肤不看这一项。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn authlib_upload_needs_the_server_to_allow_skins() {
        let server = MockServer::start().await;
        let old = skin_at(&server, "old", SkinModel::Wide);
        mount_validate(&server, true).await;
        // 上传前的检查与查能传什么各读一次；清除之后读回的档案已没有皮肤。
        mount_profiles(
            &server,
            2,
            session_profile("Hero", Some(&old), Some("cape")),
            session_profile("Hero", None, Some("cape")),
        )
        .await;
        Mock::given(method("PUT"))
            .and(path(texture_path()))
            .respond_with(ResponseTemplate::new(204))
            .expect(0)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path(texture_path()))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        store_authlib(&petalfall, &server, Some(old.clone()));

        let err = petalfall
            .change_skin(HERO, upload(skin_png(1), SkinModel::Wide))
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::Auth(AuthError::TextureUploadNotAllowed { texture: "skin" })
            ),
            "{err:?}"
        );
        assert_eq!(
            petalfall.skin_upload_options(HERO).await.unwrap(),
            UploadableTextures {
                skin: false,
                cape: true
            }
        );

        let outcome = petalfall
            .change_skin(HERO, SkinChange::Reset)
            .await
            .unwrap();
        assert_eq!(outcome.previous, Some(old));
        assert!(!outcome.stale);
        assert_eq!(stored(&tmp, HERO).unwrap().skin, None);
    }

    /// 上传回 403 ForbiddenOperationException（皮肤站积分不够也回它）：原样报出，账户仍是正常、令牌不动。上传路径要是
    /// 照续期的规矩把它判成令牌失效，账户会被标成要重新登录，本用例即挂。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn forbidden_authlib_upload_keeps_the_account_usable() {
        let server = MockServer::start().await;
        mount_validate(&server, true).await;
        mount_profiles(
            &server,
            1,
            session_profile("Hero", None, Some("skin")),
            session_profile("Hero", None, Some("skin")),
        )
        .await;
        Mock::given(method("PUT"))
            .and(path(texture_path()))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException", "errorMessage": "积分不足"
            })))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        let before = store_authlib(&petalfall, &server, None);

        let err = petalfall
            .change_skin(HERO, upload(skin_png(1), SkinModel::Wide))
            .await
            .unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::Auth(AuthError::Yggdrasil { error, error_message })
                    if error == "ForbiddenOperationException" && error_message == "积分不足"
            ),
            "{err:?}"
        );
        let kept = stored(&tmp, HERO).unwrap();
        assert_eq!(kept.status, AccountStatus::Ok);
        assert_eq!(kept.credentials, before.credentials);
    }

    /// 查能传什么：正版恒为只能传皮肤、不联网；外置照会话档案说的，角色不存在就什么都不能传。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn upload_options_follow_the_account_kind() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = facade(&tmp, &server);
        store_microsoft(&petalfall, false, None);
        assert_eq!(
            petalfall.skin_upload_options(MS_UUID).await.unwrap(),
            UploadableTextures {
                skin: true,
                cape: false
            }
        );
        assert!(server.received_requests().await.unwrap().is_empty());

        mount_profiles(
            &server,
            1,
            session_profile("Hero", None, Some("skin")),
            ResponseTemplate::new(204),
        )
        .await;
        store_authlib(&petalfall, &server, None);
        assert_eq!(
            petalfall.skin_upload_options(HERO).await.unwrap(),
            UploadableTextures {
                skin: true,
                cape: false
            }
        );
        assert_eq!(
            petalfall.skin_upload_options(HERO).await.unwrap(),
            UploadableTextures::default()
        );
    }
}
