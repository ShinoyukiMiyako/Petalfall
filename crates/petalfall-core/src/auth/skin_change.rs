//! 换皮肤与披风：与续期排同一把闸，写请求只发一次，读回确认后写回账户记录的皮肤与披风。
//!
//! 皮肤可以上传与恢复默认；披风正版只能在拥有的几件里切换或不显示（没有上传接口），外置只能上传与清除。
//!
//! 写请求要用此刻有效的令牌，换令牌又会轮换凭据，所以和启动前的续期、账户页的刷新排同一把闸，排在后面的一方
//! 以库里刚续出的凭据为准。写请求不经重试策略：皮肤服务没有事务，重发可能换两次，外置站点还可能扣两次积分。
//! 401 只说明令牌被拒，换过令牌至多再发一次；429 之后这个账户在冷却期内不再发（只在内存），皮肤与披风共用
//! 一格：限流是按账户算的。超时或断开时不知道服务器收没收下，读回档案判定。上传路径上的错误都不判凭据失效：
//! 外置站点积分不够也回 403 ForbiddenOperationException，判成失效就会把能用的账户标成要重新登录。

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use petalfall_auth::yggdrasil::SessionProfile;
use petalfall_auth::{
    Account, AccountCredentials, AccountStatus, AuthError, CapeRef, MicrosoftAuth,
    MicrosoftCredentials, MinecraftProfile, OwnedCape, ProfileTextures, SKIN_WRITE_TIMEOUT,
    SkinModel, SkinRef, UploadableTextures, WriteReply, YggdrasilClient, YggdrasilCredentials,
    unix_millis,
};

use super::{GateKey, apply_session_profile};
use crate::art::TexResponse;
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

/// 换披风的请求。正版只能在拥有的披风里选一件或不显示，外置只能上传或清除。
#[derive(Clone)]
enum CapeChange {
    /// 正版：显示拥有的这一件，值是档案 `capes[]` 里的 id。
    Show(String),
    /// 正版：不显示披风。
    Hide,
    /// 外置：上传一张 64 × 32 的 PNG，字节由外壳从材质服务的草稿表里取出。
    Upload(Arc<Vec<u8>>),
    /// 外置：清除披风。
    Clear,
}

// 手写：理由同 SkinChange。
impl fmt::Debug for CapeChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CapeChange::Show(id) => f.debug_tuple("Show").field(id).finish(),
            CapeChange::Hide => f.write_str("Hide"),
            CapeChange::Upload(png) => f
                .debug_struct("Upload")
                .field("png_bytes", &png.len())
                .finish(),
            CapeChange::Clear => f.write_str("Clear"),
        }
    }
}

/// 一次写请求要换的材质。
#[derive(Clone, Debug)]
enum TextureChange {
    Skin(SkinChange),
    Cape(CapeChange),
}

impl TextureChange {
    /// 报错与日志里这一步的名字，与认证层写请求报错时用的一致。
    fn step(&self) -> &'static str {
        match self {
            TextureChange::Skin(change) => change.step(),
            TextureChange::Cape(CapeChange::Show(_) | CapeChange::Upload(_)) => "更换披风",
            TextureChange::Cape(CapeChange::Hide) => "隐藏披风",
            TextureChange::Cape(CapeChange::Clear) => "清除披风",
        }
    }

    fn unconfirmed(&self) -> &'static str {
        match self {
            TextureChange::Skin(change) => change.unconfirmed(),
            TextureChange::Cape(CapeChange::Show(_) | CapeChange::Upload(_)) => {
                "更换披风：未能确认是否已更换，已重新读取档案"
            }
            TextureChange::Cape(CapeChange::Hide) => "隐藏披风：未能确认是否已隐藏，已重新读取档案",
            TextureChange::Cape(CapeChange::Clear) => {
                "清除披风：未能确认是否已清除，已重新读取档案"
            }
        }
    }

    /// 这类账户有没有对应的写接口：正版没有上传、清除披风的接口，外置没有「拥有的披风」可选。
    fn fits(&self, credentials: &AccountCredentials) -> bool {
        matches!(
            (self, credentials),
            (TextureChange::Skin(_), _)
                | (
                    TextureChange::Cape(CapeChange::Show(_) | CapeChange::Hide),
                    AccountCredentials::Microsoft(_),
                )
                | (
                    TextureChange::Cape(CapeChange::Upload(_) | CapeChange::Clear),
                    AccountCredentials::AuthlibInjector(_),
                )
        )
    }

    /// 上传类的写请求：外置站点用 uploadableTextures 限制的只有上传，清除规范没有限制。
    fn is_upload(&self) -> bool {
        matches!(
            self,
            TextureChange::Skin(SkinChange::Upload { .. })
                | TextureChange::Cape(CapeChange::Upload(_))
        )
    }

    /// 规范里的材质种类名，报「不允许上传」时带上。
    fn texture(&self) -> &'static str {
        match self {
            TextureChange::Skin(_) => "skin",
            TextureChange::Cape(_) => "cape",
        }
    }

    fn allowed_by(&self, uploadable: UploadableTextures) -> bool {
        match self {
            TextureChange::Skin(_) => uploadable.skin,
            TextureChange::Cape(_) => uploadable.cape,
        }
    }
}

/// 换完的结局，换皮肤与换披风共用。
#[derive(Debug, Clone, PartialEq)]
pub struct SkinChangeOutcome {
    /// 写回之后的账户；等回音期间账户被删时为 None（服务器上已经生效，只是没处写回）。
    pub account: Option<Account>,
    /// 换之前档案里的皮肤（进闸并确保令牌之后库里的那份）；之前没有皮肤为 None。换披风不动皮肤，这一项就是
    /// 此刻的皮肤。
    pub previous: Option<SkinRef>,
    /// 服务器接受了，但读回的档案还不是这次要的样子（新皮肤或新披风的地址没变且像素不同、切换的不是所选那件，
    /// 隐藏或清除后仍有披风，或读不回来）。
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

/// 账户记录里此刻的皮肤与披风，换之前留一份供判定与回报。
fn textures_of(account: &Account) -> ProfileTextures {
    ProfileTextures {
        skin: account.skin.clone(),
        cape: account.cape.clone(),
    }
}

/// 令牌有效或刚走完令牌链的凭据里的 Minecraft 令牌。
fn minecraft_token(creds: &MicrosoftCredentials) -> &str {
    creds
        .minecraft_token
        .as_deref()
        .expect("令牌有效或刚走完令牌链，凭据里一定有 Minecraft 令牌")
}

/// 外置站点回 401、校验又说令牌有效时报的错。不刷新：刷新会让旧令牌当场作废，白白轮换一次。
fn token_refused(change: &TextureChange) -> CoreError {
    AuthError::Response {
        context: change.step(),
        detail: "验证服务器拒绝了令牌（HTTP 401）".into(),
    }
    .into()
}

/// 换完之后读到的档案：正版是整份 Minecraft 档案（切换披风要按 id 认是不是所选那件）；外置是整份会话档案，
/// 写回时名字一并更新，角色已不存在为 None。
enum Readback {
    Microsoft(MinecraftProfile),
    Authlib(Option<SessionProfile>),
}

impl Readback {
    fn skin(&self) -> Option<&SkinRef> {
        match self {
            Readback::Microsoft(profile) => profile.textures.skin.as_ref(),
            Readback::Authlib(profile) => profile.as_ref().and_then(|p| p.skin.as_ref()),
        }
    }

    fn cape(&self) -> Option<&CapeRef> {
        match self {
            Readback::Microsoft(profile) => profile.textures.cape.as_ref(),
            Readback::Authlib(profile) => profile.as_ref().and_then(|p| p.cape.as_ref()),
        }
    }

    /// 正版档案里此刻启用的那件披风的 id；外置档案里的披风没有 id。
    fn active_cape_id(&self) -> Option<&str> {
        match self {
            Readback::Microsoft(profile) => profile
                .capes
                .iter()
                .find(|cape| cape.active)
                .map(|cape| cape.id.as_str()),
            Readback::Authlib(_) => None,
        }
    }

    /// 皮肤与披风都以读到的为准：两样同在一份档案里，只写一样会让另一样停在旧值上，直到下次续期。
    fn apply(self, stored: &mut Account) {
        match self {
            Readback::Microsoft(profile) => {
                stored.skin = profile.textures.skin;
                stored.cape = profile.textures.cape;
            }
            Readback::Authlib(profile) => apply_session_profile(stored, profile),
        }
    }
}

async fn send_microsoft(
    auth: &MicrosoftAuth,
    creds: &MicrosoftCredentials,
    change: &TextureChange,
    timeout: Duration,
) -> petalfall_auth::Result<WriteReply> {
    let token = minecraft_token(creds);
    match change {
        TextureChange::Skin(SkinChange::Upload { png, model }) => {
            auth.upload_skin(token, png.to_vec(), *model, timeout).await
        }
        TextureChange::Skin(SkinChange::Reset) => auth.reset_skin(token, timeout).await,
        TextureChange::Cape(CapeChange::Show(id)) => auth.show_cape(token, id, timeout).await,
        TextureChange::Cape(CapeChange::Hide) => auth.hide_cape(token, timeout).await,
        TextureChange::Cape(CapeChange::Upload(_) | CapeChange::Clear) => {
            unreachable!("进闸读库后已按 TextureChange::fits 拒掉正版账户上传、清除披风")
        }
    }
}

async fn send_authlib(
    client: &YggdrasilClient,
    creds: &YggdrasilCredentials,
    profile_id: &str,
    change: &TextureChange,
    timeout: Duration,
) -> petalfall_auth::Result<WriteReply> {
    let token = &creds.access_token;
    match change {
        TextureChange::Skin(SkinChange::Upload { png, model }) => {
            client
                .upload_skin(token, profile_id, png.to_vec(), *model, timeout)
                .await
        }
        TextureChange::Skin(SkinChange::Reset) => {
            client.clear_skin(token, profile_id, timeout).await
        }
        TextureChange::Cape(CapeChange::Upload(png)) => {
            client
                .upload_cape(token, profile_id, png.to_vec(), timeout)
                .await
        }
        TextureChange::Cape(CapeChange::Clear) => {
            client.clear_cape(token, profile_id, timeout).await
        }
        TextureChange::Cape(CapeChange::Show(_) | CapeChange::Hide) => {
            unreachable!("进闸读库后已按 TextureChange::fits 拒掉外置账户切换、隐藏披风")
        }
    }
}

/// 读回档案；读不回来只记 warn，调用方按「没能确认」处理。
async fn read_back_or_warn(
    uuid: &str,
    change: &TextureChange,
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
                "换材质之后没能读回档案"
            );
            None
        }
    }
}

impl Petalfall {
    /// 这个账户能从落樱传哪几种材质：正版恒为 skin = true、cape = false，不联网；外置读一次会话档案，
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
            // 正版写接口只认 Minecraft 令牌，档案里没有能不能传的说法；披风没有上传接口，只能在拥有的几件里切换。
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
        self.change_texture_within(uuid, TextureChange::Skin(change), SKIN_WRITE_TIMEOUT)
            .await
    }

    /// 正版账户拥有的全部披风。只读一次档案、不写回账户：账户上的披风仍由续期与刷新更新。令牌过期时先经
    /// [`Petalfall::ensure_account_fresh`] 续期。离线、已失效账户报 SkinChangeRefused；外置账户没有拥有的披风
    /// 可列，同样报 SkinChangeRefused（原因为 UnsupportedAccount）；账户不存在报 AccountNotFound。
    pub async fn list_owned_capes(&self, uuid: &str) -> Result<Vec<OwnedCape>> {
        let account = self.stored_account(uuid).await?;
        match &account.credentials {
            AccountCredentials::Offline => {
                return Err(refused(&account, SkinChangeRefusal::OfflineAccount));
            }
            _ if account.status == AccountStatus::Expired => {
                return Err(refused(&account, SkinChangeRefusal::Expired));
            }
            AccountCredentials::Microsoft(_) => {}
            AccountCredentials::AuthlibInjector(_) => {
                return Err(refused(&account, SkinChangeRefusal::UnsupportedAccount));
            }
        }
        let fresh = self.ensure_account_fresh(&account).await?;
        let AccountCredentials::Microsoft(creds) = &fresh.credentials else {
            unreachable!("续期不改账户类型，得到 {:?}", fresh.account_type)
        };
        let profile = self
            .microsoft_auth()?
            .fetch_minecraft_profile(minecraft_token(creds))
            .await?;
        Ok(profile.capes)
    }

    /// 正版：显示拥有的 `cape_id` 这一件，None 为不显示披风。流程同 [`Petalfall::change_skin`]，冷却与换皮肤共用
    /// 一格。超时或断开后读回档案：此刻启用的那件就是所选的（隐藏时没有启用的披风）才算已生效。外置账户报
    /// SkinChangeRefused（原因为 UnsupportedAccount）。
    pub async fn set_cape(&self, uuid: &str, cape_id: Option<String>) -> Result<SkinChangeOutcome> {
        let change = match cape_id {
            Some(id) => CapeChange::Show(id),
            None => CapeChange::Hide,
        };
        self.change_texture_within(uuid, TextureChange::Cape(change), SKIN_WRITE_TIMEOUT)
            .await
    }

    /// 外置：上传一张 64 × 32 的披风。进闸后现查会话档案的 uploadableTextures，不含 cape 就报
    /// TextureUploadNotAllowed、一个写请求都不发；成功后读回会话档案写回。读回的披风地址没变、像素又与这张不同时
    /// 带 stale，记录不动。正版账户报 SkinChangeRefused（原因为 UnsupportedAccount）。
    pub async fn upload_cape(&self, uuid: &str, png: Arc<Vec<u8>>) -> Result<SkinChangeOutcome> {
        self.change_texture_within(
            uuid,
            TextureChange::Cape(CapeChange::Upload(png)),
            SKIN_WRITE_TIMEOUT,
        )
        .await
    }

    /// 外置：清除披风，成功后读回会话档案写回；读回仍有披风时带 stale。正版账户报 SkinChangeRefused（原因为
    /// UnsupportedAccount）。
    pub async fn reset_cape(&self, uuid: &str) -> Result<SkinChangeOutcome> {
        self.change_texture_within(
            uuid,
            TextureChange::Cape(CapeChange::Clear),
            SKIN_WRITE_TIMEOUT,
        )
        .await
    }

    /// 换一样材质，写请求的整体时限由调用方给（测试用几百毫秒）。
    ///
    /// 跑在独立任务里：写请求一发出，服务器那边就可能已经换上，回音只在这一程里；调用方被取消时照样读回、写回。
    async fn change_texture_within(
        &self,
        uuid: &str,
        change: TextureChange,
        timeout: Duration,
    ) -> Result<SkinChangeOutcome> {
        let target = uuid.to_owned();
        self.renew_detached(uuid, move |petalfall| async move {
            petalfall.change_texture_now(&target, change, timeout).await
        })
        .await
    }

    async fn change_texture_now(
        &self,
        uuid: &str,
        change: TextureChange,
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
                "这个账户换材质的请求刚被限流，冷却期内不再发"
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
            credentials if !change.fits(credentials) => {
                Err(refused(&account, SkinChangeRefusal::UnsupportedAccount))
            }
            AccountCredentials::Microsoft(creds) => {
                let creds = creds.clone();
                self.change_microsoft(account, creds, &change, timeout)
                    .await
            }
            AccountCredentials::AuthlibInjector(creds) => {
                let creds = creds.clone();
                self.change_authlib(account, creds, &change, timeout).await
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

    async fn change_microsoft(
        &self,
        stored: Account,
        creds: MicrosoftCredentials,
        change: &TextureChange,
        timeout: Duration,
    ) -> Result<SkinChangeOutcome> {
        let auth = self.msa_client()?;
        let (mut account, mut creds) = if creds.minecraft_token_valid_at(unix_millis() / 1000) {
            (stored, creds)
        } else {
            self.renew_microsoft(&stored, &creds).await?
        };
        let before = textures_of(&account);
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
            auth.fetch_minecraft_profile(minecraft_token(&creds))
                .await
                .map(Readback::Microsoft)
        };
        self.settle_change(&account.uuid, change, before, reply, read_back)
            .await
    }

    async fn change_authlib(
        &self,
        stored: Account,
        creds: YggdrasilCredentials,
        change: &TextureChange,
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
        let mut before = textures_of(&account);
        // 站点随时可能改设置，能不能传以此刻的档案为准。清除规范没有限制，不查。
        if change.is_upload() {
            let current = client.session_profile(&account.uuid).await?;
            // 上传披风换没换上，要和服务器此刻穿着的那件比：库里记的披风可能为空或已过时，拿它比会把读回的旧披风
            // 当成新换上的。
            if let TextureChange::Cape(_) = change {
                before.cape = current.as_ref().and_then(|profile| profile.cape.clone());
            }
            if !change.allowed_by(uploadable_of(current)) {
                return Err(AuthError::TextureUploadNotAllowed {
                    texture: change.texture(),
                }
                .into());
            }
        }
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
        self.settle_change(&account.uuid, change, before, reply, read_back)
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

    /// 按回音判定换没换上，换上了就写回账户记录。`before` 是换之前库里的皮肤与披风；外置上传披风时披风取自发请求
    /// 之前刚读到的会话档案。
    ///
    /// 回音是档案（正版）时直接用它；服务器只说收下了时读回档案。超时或断开时服务器可能已经收下，读回确认换上了就算
    /// 成功，确认不了才报网络错误。服务器接受了、读回却还不是这次要的样子时报成功并带 `stale`，记录不动：
    /// 有的站点档案要过一会儿才更新，拿旧档案盖掉记录只会让界面换回旧图。
    async fn settle_change(
        &self,
        uuid: &str,
        change: &TextureChange,
        before: ProfileTextures,
        reply: petalfall_auth::Result<WriteReply>,
        read_back: impl Future<Output = petalfall_auth::Result<Readback>>,
    ) -> Result<SkinChangeOutcome> {
        let (readback, unconfirmed) = match reply {
            Ok(WriteReply::Profile(profile)) => (Some(Readback::Microsoft(profile)), None),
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
            Some(readback) => self.took_effect(change, &before, readback).await,
            None => false,
        };
        if let (Some(readback), true) = (readback, applied) {
            let account = self.write_back(uuid, readback).await?;
            return Ok(SkinChangeOutcome {
                account,
                previous: before.skin,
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
            "服务器接受了，读回的档案还不是这次要的样子，账户记录不动"
        );
        let lookup = uuid.to_owned();
        let account = self
            .blocking(move |petalfall| petalfall.find_account(&lookup))
            .await?;
        Ok(SkinChangeOutcome {
            account,
            previous: before.skin,
            stale: true,
        })
    }

    /// 读回的档案是不是这次要的样子。
    async fn took_effect(
        &self,
        change: &TextureChange,
        before: &ProfileTextures,
        readback: &Readback,
    ) -> bool {
        match change {
            TextureChange::Skin(change) => {
                self.skin_took_effect(change, before.skin.as_ref(), readback.skin())
                    .await
            }
            TextureChange::Cape(CapeChange::Show(id)) => {
                readback.active_cape_id() == Some(id.as_str())
            }
            TextureChange::Cape(CapeChange::Hide | CapeChange::Clear) => readback.cape().is_none(),
            TextureChange::Cape(CapeChange::Upload(png)) => match (&before.cape, readback.cape()) {
                (_, None) => false,
                (Some(previous), Some(now)) if previous.url == now.url => {
                    self.same_cape_pixels(png, previous).await
                }
                _ => true,
            },
        }
    }

    /// 读回的皮肤是不是这次要的：上传要地址变了，或地址没变但就是同一张图；恢复默认要没有皮肤了，或地址变了。
    async fn skin_took_effect(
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

    /// 同 [`Petalfall::same_pixels`]，比的是披风。旧披风在缓存里就不联网，不在时按旧地址下一次：地址按内容取名，
    /// 旧地址下的仍是旧图。披风同为 64 × 32，按皮肤的规则解得出像素。
    async fn same_cape_pixels(&self, png: &[u8], previous: &CapeRef) -> bool {
        let textures = self.texture_service();
        let Some(info) = textures.cape_info(previous).await else {
            return false;
        };
        let path = format!("/cape/{}.png", info.sha1);
        let TexResponse::Found { body, .. } = textures.respond(&path, None).await else {
            return false;
        };
        match (crate::art::skin_pixels(png), crate::art::skin_pixels(&body)) {
            (Some(uploaded), Some(cached)) => uploaded == cached,
            _ => false,
        }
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
                tracing::info!(uuid, "材质已经换上，账户在等回音期间被删除，没有写回");
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }
}

// ---- 以下涉及凭据库（DPAPI），只在 Windows 上跑 ----

#[cfg(all(test, windows))]
mod tests;
