//! 微软正版登录链（OAuth2 设备码流）。
//!
//! 令牌链：`devicecode` -> 轮询 `token` -> XBL（user.auth.xboxlive.com）->
//! XSTS（xsts.auth.xboxlive.com，RelyingParty `rp://api.minecraftservices.com/`）->
//! `login_with_xbox`（api.minecraftservices.com）-> `minecraft/profile`。
//!
//! - `client_id` 由上层注入（默认值与环境变量覆盖的取舍归上层）。
//! - 各端点 URL 通过 [`MsaEndpoints`] 可注入，便于本地 mock 测试；默认指向微软生产地址。
//! - XSTS 六个错误码逐一映射为带中文说明的错误变体（见 [`map_xerr`]）。
//! - 令牌刷新失败区分“需重登”（[`AuthError::ReloginRequired`]，见 `REFRESH_NEEDS_RELOGIN`）与瞬时网络失败
//!   （[`AuthError::Http`]，交由 `retry_async` 重试）。
//! - 任一步收到 5xx 或 429 都报 [`AuthError::ServiceUnavailable`]（可重试），且在解析响应体之前判定：
//!   故障页多半是 HTML，先解析只会得到误导性的解析错误，把微软的故障说成启动器的问题。
//!   令牌端点回 `temporarily_unavailable` 时同样报它，不论状态码。
//! - 挂上取消令牌（[`MicrosoftAuth::with_cancel`]）后，设备码请求、轮询与令牌链任一步都会在令牌
//!   触发时立刻以 [`AuthError::Cancelled`] 返回；设备码有效期长达十几分钟，用户关掉登录弹窗时
//!   不能让后台继续轮询到过期。

use std::time::{Duration, Instant};

use petalfall_base::error_with_causes;
use petalfall_base::retry::{RetryPolicy, retry_async, retry_async_notify};
use reqwest::StatusCode;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio_util::sync::CancellationToken;

use crate::account::{CapeRef, GameProfile, ProfileTextures, SkinModel, SkinRef};
use crate::error::{AuthError, Result};
use crate::texture::{SKIN_FILE_NAME, WriteReply, png_part, retry_after_secs};

/// 设备码流请求的 OAuth scope。
const SCOPE: &str = "XboxLive.signin offline_access";
/// 设备码授权的 grant_type。
const DEVICE_CODE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// 轮询间隔下限。服务端给 0 时若照办，循环会退化成不停打令牌端点的紧循环。
const MIN_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// 刷新时只能靠重新登录补救的 OAuth 错误。微软令牌端点对 `interaction_required`（要补一步验证）
/// 与 `consent_required`（要重新同意）给的处理办法都是把用户送回授权页，refresh token 自己换不出令牌。
const REFRESH_NEEDS_RELOGIN: [&str; 3] =
    ["invalid_grant", "interaction_required", "consent_required"];
/// OAuth 端点表示「服务器暂时太忙」的错误名，官方给的处理办法是稍等后重试。
const OAUTH_TEMPORARILY_UNAVAILABLE: &str = "temporarily_unavailable";
/// 档案 `capes[].state` 的两种取值：正穿着与拥有但没穿。
const CAPE_ACTIVE: &str = "ACTIVE";
const CAPE_INACTIVE: &str = "INACTIVE";

/// 微软登录链各端点地址。默认指向生产环境；测试可整体替换为本地 mock 服务。
#[derive(Debug, Clone)]
pub struct MsaEndpoints {
    /// OAuth 基址，其下拼接 `/devicecode` 与 `/token`。
    pub oauth_base: String,
    /// Xbox Live 用户认证端点（完整 URL）。
    pub xbl_authenticate: String,
    /// XSTS 授权端点（完整 URL）。
    pub xsts_authorize: String,
    /// Minecraft 服务基址，其下拼接 `/authentication/login_with_xbox` 与 `/minecraft/profile`。
    pub minecraft_base: String,
}

impl Default for MsaEndpoints {
    fn default() -> Self {
        Self {
            oauth_base: "https://login.microsoftonline.com/consumers/oauth2/v2.0".into(),
            xbl_authenticate: "https://user.auth.xboxlive.com/user/authenticate".into(),
            xsts_authorize: "https://xsts.auth.xboxlive.com/xsts/authorize".into(),
            minecraft_base: "https://api.minecraftservices.com".into(),
        }
    }
}

/// 微软登录客户端：持有 HTTP 客户端、注入的 `client_id`、端点表与重试策略。
pub struct MicrosoftAuth {
    client: reqwest::Client,
    client_id: String,
    endpoints: MsaEndpoints,
    retry: RetryPolicy,
    cancel: Option<CancellationToken>,
}

/// 设备码请求响应（供 UI 展示 user_code / 验证网址）。
#[derive(Debug, Clone, serde::Deserialize)]
pub struct DeviceCodeResponse {
    /// 后台轮询用的设备码（不展示给用户）。
    pub device_code: String,
    /// 展示给用户在验证网页输入的短码。
    pub user_code: String,
    /// 用户需打开的验证网址。
    pub verification_uri: String,
    /// 设备码有效期（秒）。
    pub expires_in: u64,
    /// 轮询间隔（秒）。
    pub interval: u64,
    /// 面向用户的完整提示文案。
    #[serde(default)]
    pub message: String,
}

/// 微软 OAuth 令牌（access + 轮换后的 refresh）。
#[derive(Debug, Clone)]
pub struct MsaToken {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: u64,
}

/// 完成整条令牌链后得到的会话：游戏档案 + Minecraft 短期令牌 + 轮换后的 refresh token。
#[derive(Debug, Clone)]
pub struct MicrosoftSession {
    pub profile: GameProfile,
    pub minecraft_token: String,
    /// Minecraft 令牌到期的 Unix 秒。
    pub minecraft_expires_at: u64,
    /// 轮换后的 refresh token（须回写覆盖旧值）。
    pub refresh_token: String,
    /// 档案里当前启用的皮肤；档案没有可识别的启用皮肤时为 None。
    pub skin: Option<SkinRef>,
    /// 档案里当前启用的披风，没有时为 None。
    pub cape: Option<CapeRef>,
    /// XSTS 声明里的 Xbox 用户 id（`xid`）；响应没带时为 None。
    pub xuid: Option<String>,
}

/// 账户拥有的一件披风（档案 `capes[]` 的一项）。不落盘。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedCape {
    /// 切换时原样发回：`PUT capes/active {"capeId": id}`。
    pub id: String,
    /// 披风名（档案的 alias）；没给时为 None。
    pub alias: Option<String>,
    pub url: String,
    /// 档案里 state 为 ACTIVE。
    pub active: bool,
}

/// 一份完整的 Minecraft 档案：GET /minecraft/profile，或换皮肤、换披风的回包。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinecraftProfile {
    pub profile: GameProfile,
    pub textures: ProfileTextures,
    pub capes: Vec<OwnedCape>,
}

/// 单次轮询设备码令牌的结果。
enum PollOutcome {
    /// 用户已授权，拿到令牌。
    Token(MsaToken),
    /// 用户尚未完成授权，按 interval 继续等待。
    Pending,
    /// 服务端要求放缓轮询频率。
    SlowDown,
}

impl MicrosoftAuth {
    /// 用注入的 `client_id` 构造（端点与重试取默认）。
    pub fn new(client: reqwest::Client, client_id: impl Into<String>) -> Self {
        Self {
            client,
            client_id: client_id.into(),
            endpoints: MsaEndpoints::default(),
            retry: RetryPolicy::default(),
            cancel: None,
        }
    }

    /// 挂上取消令牌：之后的每个联网步骤都会在令牌触发时立刻以 [`AuthError::Cancelled`] 返回。
    pub fn with_cancel(mut self, token: CancellationToken) -> Self {
        self.cancel = Some(token);
        self
    }

    /// 覆盖端点表（测试注入 mock 地址）。
    pub fn with_endpoints(mut self, endpoints: MsaEndpoints) -> Self {
        self.endpoints = endpoints;
        self
    }

    /// 覆盖重试策略（测试可关重试以求确定与快速）。
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// 在取消令牌之下运行一步：令牌触发时丢弃这一步的 future 并报取消。
    ///
    /// 被丢弃的只有 HTTP 请求与计时等待，它们没有落盘副作用，半途丢弃是安全的。
    async fn cancellable<T>(&self, step: impl Future<Output = Result<T>>) -> Result<T> {
        match &self.cancel {
            None => step.await,
            Some(token) => match token.run_until_cancelled(step).await {
                Some(result) => result,
                None => Err(AuthError::Cancelled),
            },
        }
    }

    /// 发起设备码请求（第一步，返回 user_code 等供 UI 展示）。
    pub async fn begin_device_code(&self) -> Result<DeviceCodeResponse> {
        self.cancellable(self.begin_device_code_inner()).await
    }

    async fn begin_device_code_inner(&self) -> Result<DeviceCodeResponse> {
        let url = format!("{}/devicecode", self.endpoints.oauth_base);
        let params = [("client_id", self.client_id.as_str()), ("scope", SCOPE)];
        retry_async(&self.retry, || async {
            let (status, text) = self.send_form(&url, &params, "请求设备码").await?;
            if let Some(err) = service_unavailable(status, "请求设备码") {
                return Err(err);
            }
            if !status.is_success() {
                let err: OAuthErrorBody = parse(&text, "请求设备码")?;
                return Err(err.into_error(status, "请求设备码"));
            }
            parse::<DeviceCodeResponse>(&text, "请求设备码")
        })
        .await
    }

    /// 轮询令牌端点直至用户完成授权、拒绝、设备码过期或被取消。
    ///
    /// 循环自身按 `interval` 计时（下限 [`MIN_POLL_INTERVAL`]）；仅瞬时网络故障交由 `retry_async`
    /// 重试，`authorization_pending` 属正常等待（非错误），不触发退避。
    pub async fn poll_device_code(&self, device: &DeviceCodeResponse) -> Result<MsaToken> {
        self.cancellable(self.poll_device_code_inner(device)).await
    }

    async fn poll_device_code_inner(&self, device: &DeviceCodeResponse) -> Result<MsaToken> {
        let deadline = Instant::now() + Duration::from_secs(device.expires_in);
        let mut interval = Duration::from_secs(device.interval).max(MIN_POLL_INTERVAL);
        loop {
            if Instant::now() >= deadline {
                return Err(AuthError::DeviceCodeExpired);
            }
            match retry_async(&self.retry, || self.poll_once(&device.device_code)).await? {
                PollOutcome::Token(token) => return Ok(token),
                PollOutcome::Pending => tokio::time::sleep(interval).await,
                PollOutcome::SlowDown => {
                    // 规范要求收到 slow_down 后将间隔增加 5 秒。
                    interval = interval.saturating_add(Duration::from_secs(5));
                    tokio::time::sleep(interval).await;
                }
            }
        }
    }

    async fn poll_once(&self, device_code: &str) -> Result<PollOutcome> {
        let url = format!("{}/token", self.endpoints.oauth_base);
        let params = [
            ("client_id", self.client_id.as_str()),
            ("device_code", device_code),
            ("grant_type", DEVICE_CODE_GRANT),
        ];
        let (status, text) = self.send_form(&url, &params, "轮询设备码令牌").await?;
        if let Some(err) = service_unavailable(status, "轮询设备码令牌") {
            return Err(err);
        }
        if status.is_success() {
            let body: MsaTokenBody = parse(&text, "轮询设备码令牌")?;
            return Ok(PollOutcome::Token(body.into()));
        }
        let err: OAuthErrorBody = parse(&text, "轮询设备码令牌")?;
        match err.error.as_str() {
            "authorization_pending" => Ok(PollOutcome::Pending),
            "slow_down" => Ok(PollOutcome::SlowDown),
            "authorization_declined" => Err(AuthError::AuthorizationDeclined),
            "expired_token" => Err(AuthError::DeviceCodeExpired),
            _ => Err(err.into_error(status, "轮询设备码令牌")),
        }
    }

    /// 用 refresh token 换取新令牌（轮换）。`REFRESH_NEEDS_RELOGIN` 里的错误判定为需重登。
    pub async fn refresh(&self, refresh_token: &str) -> Result<MsaToken> {
        self.cancellable(self.refresh_inner(refresh_token)).await
    }

    async fn refresh_inner(&self, refresh_token: &str) -> Result<MsaToken> {
        let url = format!("{}/token", self.endpoints.oauth_base);
        let params = [
            ("client_id", self.client_id.as_str()),
            ("refresh_token", refresh_token),
            ("grant_type", "refresh_token"),
            ("scope", SCOPE),
        ];
        self.chain_step("刷新令牌", || async {
            let (status, text) = self.send_form(&url, &params, "刷新令牌").await?;
            // invalid_grant 走的是 400，不会落进这里，仍归「需重登」。
            if let Some(err) = service_unavailable(status, "刷新令牌") {
                return Err(err);
            }
            if status.is_success() {
                let body: MsaTokenBody = parse(&text, "刷新令牌")?;
                return Ok(body.into());
            }
            let err: OAuthErrorBody = parse(&text, "刷新令牌")?;
            if REFRESH_NEEDS_RELOGIN.contains(&err.error.as_str()) {
                // refresh token 已失效/被撤销，或要求用户回授权页补验证：必须重新走完整登录，
                // 区别于可重试的网络失败。
                return Err(AuthError::ReloginRequired);
            }
            Err(err.into_error(status, "刷新令牌"))
        })
        .await
    }

    /// 从微软 OAuth 令牌走完 XBL/XSTS/Minecraft/profile，得到完整会话。
    pub async fn complete_login(&self, msa: &MsaToken) -> Result<MicrosoftSession> {
        self.cancellable(self.complete_login_inner(msa)).await
    }

    async fn complete_login_inner(&self, msa: &MsaToken) -> Result<MicrosoftSession> {
        let xbl = self
            .chain_step("XBL 认证", || self.xbl_authenticate(&msa.access_token))
            .await?;
        let xsts = self
            .chain_step("XSTS 授权", || self.xsts_authorize(&xbl.token))
            .await?;
        let minecraft = self
            .chain_step("Minecraft 登录", || {
                self.login_with_xbox(&xsts.uhs, &xsts.token)
            })
            .await?;
        let MinecraftProfile {
            profile, textures, ..
        } = self
            .chain_step("获取游戏档案", || {
                self.fetch_profile(&minecraft.access_token)
            })
            .await?;
        Ok(MicrosoftSession {
            profile,
            minecraft_expires_at: now_unix().saturating_add(minecraft.expires_in),
            minecraft_token: minecraft.access_token,
            refresh_token: msa.refresh_token.clone(),
            skin: textures.skin,
            cape: textures.cape,
            xuid: xsts.xid,
        })
    }

    /// 按重试策略跑令牌链的一步：要退避重试的失败记 warn，走完记这一步的用时与尝试次数。
    ///
    /// 令牌链是串行的几次 HTTPS 往返，网络慢时启动开局的几秒都耗在这里，只有逐步的记录才分得清
    /// 是哪一步慢、是慢还是在重试。`retry_async` 自己的重试日志是 debug，下载等处也共用它，不能在那里
    /// 统一提级。要不要重试由重试机制回调告知，这里不另判。日志里只有步骤名、次数、用时与错误说明，不含令牌。
    async fn chain_step<T, Fut>(&self, step: &'static str, mut op: impl FnMut() -> Fut) -> Result<T>
    where
        Fut: Future<Output = Result<T>>,
    {
        let started = Instant::now();
        let mut attempts = 0u32;
        let result = retry_async_notify(
            &self.retry,
            || {
                attempts += 1;
                op()
            },
            |err, notice| {
                tracing::warn!(
                    step,
                    attempt = notice.attempt,
                    max = notice.max,
                    delay_ms = notice.delay.as_millis() as u64,
                    error = %error_with_causes(err),
                    "令牌链这一步失败，退避后重试"
                );
            },
        )
        .await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        match &result {
            Ok(_) => tracing::info!(step, attempts, elapsed_ms, "令牌链这一步完成"),
            Err(err) => tracing::warn!(
                step,
                attempts,
                elapsed_ms,
                error = %error_with_causes(err),
                "令牌链这一步失败"
            ),
        }
        result
    }

    async fn xbl_authenticate(&self, msa_access_token: &str) -> Result<XblToken> {
        let body = XblRequest {
            properties: XblProperties {
                auth_method: "RPS".into(),
                site_name: "user.auth.xboxlive.com".into(),
                rps_ticket: format!("d={msa_access_token}"),
            },
            relying_party: "http://auth.xboxlive.com".into(),
            token_type: "JWT".into(),
        };
        let (status, text) = self
            .send_json(&self.endpoints.xbl_authenticate, &body, "XBL 认证")
            .await?;
        if let Some(err) = service_unavailable(status, "XBL 认证") {
            return Err(err);
        }
        if !status.is_success() {
            return Err(AuthError::Response {
                context: "XBL 认证",
                detail: format!("HTTP {status}"),
            });
        }
        // XBL 响应也含 uhs，但权威 uhs 取自后续 XSTS 响应，这里只需 token。
        let parsed: XboxAuthResponse = parse(&text, "XBL 认证")?;
        Ok(XblToken {
            token: parsed.token,
        })
    }

    async fn xsts_authorize(&self, xbl_token: &str) -> Result<XstsToken> {
        let body = XstsRequest {
            properties: XstsProperties {
                sandbox_id: "RETAIL".into(),
                user_tokens: vec![xbl_token.to_owned()],
            },
            relying_party: "rp://api.minecraftservices.com/".into(),
            token_type: "JWT".into(),
        };
        let (status, text) = self
            .send_json(&self.endpoints.xsts_authorize, &body, "XSTS 授权")
            .await?;
        if let Some(err) = service_unavailable(status, "XSTS 授权") {
            return Err(err);
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            let err: XstsErrorBody = parse(&text, "XSTS 授权")?;
            return Err(map_xerr(err.xerr));
        }
        if !status.is_success() {
            return Err(AuthError::Response {
                context: "XSTS 授权",
                detail: format!("HTTP {status}"),
            });
        }
        let parsed: XboxAuthResponse = parse(&text, "XSTS 授权")?;
        let uhs = parsed.first_uhs("XSTS 授权")?;
        let xid = parsed
            .display_claims
            .xui
            .first()
            .and_then(|x| x.xid.clone());
        Ok(XstsToken {
            token: parsed.token,
            uhs,
            xid,
        })
    }

    async fn login_with_xbox(&self, uhs: &str, xsts_token: &str) -> Result<MinecraftToken> {
        let url = format!(
            "{}/authentication/login_with_xbox",
            self.endpoints.minecraft_base
        );
        let body = LoginWithXboxRequest {
            identity_token: format!("XBL3.0 x={uhs};{xsts_token}"),
        };
        let (status, text) = self.send_json(&url, &body, "Minecraft 登录").await?;
        if let Some(err) = service_unavailable(status, "Minecraft 登录") {
            return Err(err);
        }
        // 官方没有公开这个拒绝的响应体结构，只按原文子串认，不依赖 JSON 字段名。
        if status == StatusCode::FORBIDDEN
            && text
                .to_ascii_lowercase()
                .contains("invalid app registration")
        {
            return Err(AuthError::AppNotApproved);
        }
        if !status.is_success() {
            return Err(AuthError::Response {
                context: "Minecraft 登录",
                detail: format!("HTTP {status}"),
            });
        }
        let body: MinecraftTokenBody = parse(&text, "Minecraft 登录")?;
        Ok(MinecraftToken {
            access_token: body.access_token,
            expires_in: body.expires_in,
        })
    }

    async fn fetch_profile(&self, minecraft_token: &str) -> Result<MinecraftProfile> {
        let url = format!("{}/minecraft/profile", self.endpoints.minecraft_base);
        let resp = self
            .client
            .get(url)
            .bearer_auth(minecraft_token)
            .send()
            .await
            .map_err(|source| AuthError::Http {
                context: "获取游戏档案",
                source,
            })?;
        let status = resp.status();
        // 无档案：账户未拥有 Minecraft（未购买或未创建档案）。
        if status == StatusCode::NOT_FOUND {
            return Err(AuthError::MinecraftProfileNotFound);
        }
        if let Some(err) = service_unavailable(status, "获取游戏档案") {
            return Err(err);
        }
        let text = resp.text().await.map_err(|source| AuthError::Http {
            context: "获取游戏档案",
            source,
        })?;
        if !status.is_success() {
            return Err(AuthError::Response {
                context: "获取游戏档案",
                detail: format!("HTTP {status}"),
            });
        }
        let body: ProfileBody = parse(&text, "获取游戏档案")?;
        Ok(body.into())
    }

    async fn send_form(
        &self,
        url: &str,
        params: &[(&str, &str)],
        context: &'static str,
    ) -> Result<(StatusCode, String)> {
        let resp = self
            .client
            .post(url)
            .form(params)
            .send()
            .await
            .map_err(|source| AuthError::Http { context, source })?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|source| AuthError::Http { context, source })?;
        Ok((status, text))
    }

    async fn send_json<B: Serialize>(
        &self,
        url: &str,
        body: &B,
        context: &'static str,
    ) -> Result<(StatusCode, String)> {
        let resp = self
            .client
            .post(url)
            .json(body)
            .send()
            .await
            .map_err(|source| AuthError::Http { context, source })?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|source| AuthError::Http { context, source })?;
        Ok((status, text))
    }
}

/// 体型到 Mojang 写接口 variant 的映射，与 `active_skin` 的读法互逆（读时不分大小写，写时用小写）。
pub fn skin_variant(model: SkinModel) -> &'static str {
    match model {
        SkinModel::Wide => "classic",
        SkinModel::Slim => "slim",
    }
}

impl MicrosoftAuth {
    /// 上传皮肤：POST {minecraft_base}/minecraft/profile/skins，multipart 两段：variant（classic / slim）
    /// 与 file（PNG，文件名 skin.png，image/png），Bearer 为 Minecraft 令牌。只发一次、不经重试策略；
    /// `timeout` 是这一次请求的整体时限。
    pub async fn upload_skin(
        &self,
        minecraft_token: &str,
        png: Vec<u8>,
        model: SkinModel,
        timeout: Duration,
    ) -> Result<WriteReply> {
        let url = format!("{}/minecraft/profile/skins", self.endpoints.minecraft_base);
        let form = reqwest::multipart::Form::new()
            .text("variant", skin_variant(model))
            .part("file", png_part(png, SKIN_FILE_NAME));
        let request = self.client.post(url).multipart(form);
        self.send_skin_write(request, minecraft_token, timeout, "更换皮肤")
            .await
    }

    /// 恢复默认皮肤：DELETE {minecraft_base}/minecraft/profile/skins/active。只发一次。
    pub async fn reset_skin(&self, minecraft_token: &str, timeout: Duration) -> Result<WriteReply> {
        let url = format!(
            "{}/minecraft/profile/skins/active",
            self.endpoints.minecraft_base
        );
        let request = self.client.delete(url);
        self.send_skin_write(request, minecraft_token, timeout, "恢复默认皮肤")
            .await
    }

    /// 读一次完整档案（名字、当前皮肤与披风、拥有的全部披风）。只读，按重试策略重试，与令牌链的「获取游戏档案」
    /// 同一请求与错误映射：404 报 MinecraftProfileNotFound，5xx 与 429 报 ServiceUnavailable。
    pub async fn fetch_minecraft_profile(&self, minecraft_token: &str) -> Result<MinecraftProfile> {
        let read = self.chain_step("获取游戏档案", || self.fetch_profile(minecraft_token));
        self.cancellable(read).await
    }

    /// 显示一件拥有的披风：PUT {minecraft_base}/minecraft/profile/capes/active，JSON `{"capeId": cape_id}`，
    /// Bearer 为 Minecraft 令牌。只发一次、不经重试策略，回音与错误映射同 [`MicrosoftAuth::upload_skin`]；
    /// `timeout` 是这一次请求的整体时限。
    pub async fn show_cape(
        &self,
        minecraft_token: &str,
        cape_id: &str,
        timeout: Duration,
    ) -> Result<WriteReply> {
        let request = self
            .client
            .put(self.active_cape_url())
            .json(&CapeSelection { cape_id });
        self.send_skin_write(request, minecraft_token, timeout, "更换披风")
            .await
    }

    /// 不显示披风：DELETE {minecraft_base}/minecraft/profile/capes/active。其余同 [`MicrosoftAuth::show_cape`]。
    pub async fn hide_cape(&self, minecraft_token: &str, timeout: Duration) -> Result<WriteReply> {
        let request = self.client.delete(self.active_cape_url());
        self.send_skin_write(request, minecraft_token, timeout, "隐藏披风")
            .await
    }

    fn active_cape_url(&self) -> String {
        format!(
            "{}/minecraft/profile/capes/active",
            self.endpoints.minecraft_base
        )
    }

    /// 发一次换皮肤或换披风的写请求并把回音翻成 [`WriteReply`]。请求的方法、地址与正文由调用方拼好。
    ///
    /// 不经重试策略：写请求重发一次就可能多换一次，或在限流时把账户推向更长的封禁；401 之后换不换令牌、
    /// 超时之后读不读回由调用方决定。也不挂取消令牌：请求发出后半途丢弃，服务器那边换没换就无从得知。
    async fn send_skin_write(
        &self,
        request: reqwest::RequestBuilder,
        minecraft_token: &str,
        timeout: Duration,
        step: &'static str,
    ) -> Result<WriteReply> {
        let started = Instant::now();
        let resp = request
            .bearer_auth(minecraft_token)
            .timeout(timeout)
            .send()
            .await
            .map_err(|source| AuthError::Http {
                context: step,
                source,
            })?;
        let status = resp.status();
        tracing::info!(
            step,
            status = status.as_u16(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "换材质的写请求已回应"
        );
        if status == StatusCode::UNAUTHORIZED {
            return Ok(WriteReply::Unauthorized);
        }
        // 429 要单独报：service_unavailable 把它与 5xx 归在一起，而这里 429 不重试、要按 Retry-After 冷却。
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(AuthError::RateLimited {
                step,
                retry_after: retry_after_secs(resp.headers()),
            });
        }
        if let Some(err) = service_unavailable(status, step) {
            return Err(err);
        }
        let text = resp.text().await.map_err(|source| AuthError::Http {
            context: step,
            source,
        })?;
        // 与 login_with_xbox 同一认法：拒绝未获批准的应用时回包结构没有公开，只按原文子串认。
        if status == StatusCode::FORBIDDEN
            && text
                .to_ascii_lowercase()
                .contains("invalid app registration")
        {
            return Err(AuthError::AppNotApproved);
        }
        if status.is_success() {
            // 成功回包按文档是整份档案；空正文或别的形状只说明服务器收下了，此刻的皮肤与披风要调用方读回。
            return Ok(match serde_json::from_str::<ProfileBody>(&text) {
                Ok(body) => WriteReply::Profile(body.into()),
                Err(_) => WriteReply::Accepted,
            });
        }
        Err(write_rejection(status, &text, step))
    }
}

/// 写接口非 2xx（已排除 401、429、5xx 与未获批准）的报错：正文带 `errorMessage` 或 `error` 时把服务器原文
/// 交给玩家（尺寸不对、图片不合规这类只有服务器说得清），都没有时只报状态码。
fn write_rejection(status: StatusCode, text: &str, step: &'static str) -> AuthError {
    let body = serde_json::from_str::<WriteErrorBody>(text).ok();
    match body {
        Some(WriteErrorBody {
            error,
            error_message: Some(message),
        }) => AuthError::TextureRejected {
            status: status.as_u16(),
            error,
            message,
        },
        Some(WriteErrorBody {
            error: Some(error),
            error_message: None,
        }) => AuthError::TextureRejected {
            status: status.as_u16(),
            message: error.clone(),
            error: Some(error),
        },
        _ => AuthError::Response {
            context: step,
            detail: format!("HTTP {status}"),
        },
    }
}

/// 5xx 与 429 判为服务端故障。各端点在故障或限流时的响应体没有文档，只能按状态码类别认。
/// Yggdrasil 客户端同样用它：皮肤站故障时回的多半也是 HTML 故障页。
pub(crate) fn service_unavailable(status: StatusCode, step: &'static str) -> Option<AuthError> {
    (status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS).then(|| {
        AuthError::ServiceUnavailable {
            step,
            status: status.as_u16(),
        }
    })
}

/// 把 XSTS 的 XErr 错误码映射为带中文说明的错误变体。
fn map_xerr(xerr: i64) -> AuthError {
    match xerr {
        2148916227 => AuthError::XstsBanned,
        2148916233 => AuthError::XstsNoXboxAccount,
        2148916235 => AuthError::XstsRegionUnavailable,
        2148916236 | 2148916237 => AuthError::XstsAdultVerificationRequired(xerr),
        2148916238 => AuthError::XstsChildAccount,
        other => AuthError::XstsUnknown(other),
    }
}

/// 从档案皮肤列表里取当前启用（`state == "ACTIVE"`）的一张。
///
/// 模型名只认 `CLASSIC` 与 `SLIM`；认不出的模型按「没有可用皮肤」处理并记 warn，
/// 界面随之回落，而不是猜一个体型画错。
fn active_skin(skins: &[SkinBody]) -> Option<SkinRef> {
    let active = skins.iter().find(|s| s.state == "ACTIVE")?;
    let model = match active.variant.as_deref() {
        Some(v) if v.eq_ignore_ascii_case("CLASSIC") => SkinModel::Wide,
        Some(v) if v.eq_ignore_ascii_case("SLIM") => SkinModel::Slim,
        other => {
            tracing::warn!(variant = ?other, url = %active.url, "档案皮肤的模型名无法识别，不使用这张皮肤");
            return None;
        }
    };
    Some(SkinRef {
        url: active.url.clone(),
        model,
    })
}

/// 从档案披风列表里取当前启用（`state == "ACTIVE"`）的一件；没有时为 None。
fn active_cape(capes: &[CapeBody]) -> Option<CapeRef> {
    capes
        .iter()
        .find(|c| c.state == CAPE_ACTIVE)
        .map(|active| CapeRef {
            url: active.url.clone(),
        })
}

/// 档案里拥有的全部披风，顺序照档案。state 认不出的照样列出、算作没在穿，并记 warn：
/// 列表是给玩家挑的，漏掉一件比多列一件更糟。
fn owned_capes(capes: &[CapeBody]) -> Vec<OwnedCape> {
    capes
        .iter()
        .map(|cape| {
            if cape.state != CAPE_ACTIVE && cape.state != CAPE_INACTIVE {
                tracing::warn!(state = %cape.state, id = %cape.id, "档案披风的状态无法识别，按没在穿列出");
            }
            OwnedCape {
                id: cape.id.clone(),
                alias: cape.alias.clone(),
                url: cape.url.clone(),
                active: cape.state == CAPE_ACTIVE,
            }
        })
        .collect()
}

impl From<ProfileBody> for MinecraftProfile {
    fn from(body: ProfileBody) -> Self {
        Self {
            textures: ProfileTextures {
                skin: active_skin(&body.skins),
                cape: active_cape(&body.capes),
            },
            capes: owned_capes(&body.capes),
            profile: GameProfile {
                id: body.id,
                name: body.name,
            },
        }
    }
}

/// 当前 Unix 秒。
fn now_unix() -> u64 {
    // duration_since 仅在系统时钟早于 1970 时出错（不可能场景）；退化为 0 会使令牌被视为已过期，
    // 触发一次无害的刷新，属安全兜底而非掩盖业务错误。
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn parse<T: DeserializeOwned>(text: &str, context: &'static str) -> Result<T> {
    serde_json::from_str(text).map_err(|source| AuthError::Parse { context, source })
}

// --- 令牌链中间产物 ---

struct XblToken {
    token: String,
}

struct XstsToken {
    token: String,
    uhs: String,
    xid: Option<String>,
}

struct MinecraftToken {
    access_token: String,
    expires_in: u64,
}

// --- 请求/响应 serde 结构（字段只保留实际读取的部分，未知字段默认忽略）---

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct XblRequest {
    properties: XblProperties,
    relying_party: String,
    token_type: String,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct XblProperties {
    auth_method: String,
    site_name: String,
    rps_ticket: String,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct XstsRequest {
    properties: XstsProperties,
    relying_party: String,
    token_type: String,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct XstsProperties {
    sandbox_id: String,
    user_tokens: Vec<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct XboxAuthResponse {
    token: String,
    display_claims: DisplayClaims,
}

impl XboxAuthResponse {
    fn first_uhs(&self, context: &'static str) -> Result<String> {
        self.display_claims
            .xui
            .first()
            .map(|x| x.uhs.clone())
            .ok_or(AuthError::Response {
                context,
                detail: "响应缺少 uhs 声明".into(),
            })
    }
}

#[derive(serde::Deserialize)]
struct DisplayClaims {
    xui: Vec<Xui>,
}

#[derive(serde::Deserialize)]
struct Xui {
    uhs: String,
    #[serde(default)]
    xid: Option<String>,
}

#[derive(serde::Deserialize)]
struct XstsErrorBody {
    #[serde(rename = "XErr")]
    xerr: i64,
}

#[derive(Serialize)]
struct LoginWithXboxRequest {
    #[serde(rename = "identityToken")]
    identity_token: String,
}

#[derive(serde::Deserialize)]
struct MinecraftTokenBody {
    access_token: String,
    expires_in: u64,
}

#[derive(serde::Deserialize)]
struct ProfileBody {
    id: String,
    name: String,
    #[serde(default)]
    skins: Vec<SkinBody>,
    #[serde(default)]
    capes: Vec<CapeBody>,
}

#[derive(serde::Deserialize)]
struct SkinBody {
    state: String,
    url: String,
    #[serde(default)]
    variant: Option<String>,
}

#[derive(serde::Deserialize)]
struct CapeBody {
    id: String,
    state: String,
    url: String,
    #[serde(default)]
    alias: Option<String>,
}

/// 切换披风的请求体。
#[derive(Serialize)]
struct CapeSelection<'a> {
    #[serde(rename = "capeId")]
    cape_id: &'a str,
}

/// 写接口错误回包里读得到的两项；别的字段不读。
#[derive(serde::Deserialize)]
struct WriteErrorBody {
    #[serde(default)]
    error: Option<String>,
    #[serde(default, rename = "errorMessage")]
    error_message: Option<String>,
}

#[derive(serde::Deserialize)]
struct MsaTokenBody {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
}

impl From<MsaTokenBody> for MsaToken {
    fn from(body: MsaTokenBody) -> Self {
        Self {
            access_token: body.access_token,
            refresh_token: body.refresh_token,
            expires_in: body.expires_in,
        }
    }
}

#[derive(serde::Deserialize)]
struct OAuthErrorBody {
    error: String,
    #[serde(default)]
    error_description: String,
}

impl OAuthErrorBody {
    /// 翻成错误。`temporarily_unavailable` 是令牌端点在说自己太忙，与 5xx 是一回事，只是可能走 4xx，
    /// 只能认错误名；退避用完仍是它时要报服务故障，落成 OAuth 的话续期给不出对应的失败码。
    fn into_error(self, status: StatusCode, step: &'static str) -> AuthError {
        if self.error == OAUTH_TEMPORARILY_UNAVAILABLE {
            return AuthError::ServiceUnavailable {
                step,
                status: status.as_u16(),
            };
        }
        AuthError::OAuth {
            error: self.error,
            description: self.error_description,
        }
    }
}

#[cfg(test)]
mod tests;
