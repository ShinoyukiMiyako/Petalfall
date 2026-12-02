//! Authlib-Injector（Yggdrasil）客户端与 ALI 元数据预取。
//!
//! - Yggdrasil 认证：`authserver/authenticate`、`refresh`、`validate`、`invalidate`，
//!   请求/响应字段与错误格式遵循 authlib-injector 的 Yggdrasil 服务端技术规范。
//! - ALI 元数据预取：GET 用户填写的服务器地址，按 `X-Authlib-Injector-API-Location` 头解析出
//!   真正的 API 根地址，再 GET 该根地址取元数据 JSON 并 Base64 编码（供 petalfall-launch 拼装
//!   `-Dauthlibinjector.yggdrasil.prefetched`）。javaagent 参数本身的拼装归 petalfall-launch。
//! - 角色皮肤与披风：会话服务器 `sessionserver/session/minecraft/profile/{uuid}` 返回的 `textures`
//!   属性（Base64 JSON）里的 `SKIN.url` 与 `metadata.model`、`CAPE.url`。
//! - 换皮肤与披风：`api/user/profile/{uuid}/{skin|cape}` 的 PUT（multipart 上传）与 DELETE（清除），各只发一次。
//!
//! 「是不是 Yggdrasil 服务器」只看一件事：API 根地址返回的 JSON 里有 `meta` 对象（规范要求的
//! 字段，内容任意）。连得上、但给的是网页或别的 JSON，一律报 [`AuthError::NotYggdrasilServer`]，
//! 好让界面区分「地址写错了」与「网络不通」。

use std::time::{Duration, Instant};

use base64::Engine as _;
use petalfall_base::retry::{RetryPolicy, retry_async};
use reqwest::StatusCode;
use reqwest::multipart::Form;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::account::{CapeRef, GameProfile, ProfileTextures, SkinModel, SkinRef};
use crate::error::{AuthError, Result};
use crate::microsoft::service_unavailable;
use crate::texture::{
    CAPE_FILE_NAME, SKIN_FILE_NAME, UploadableTextures, WriteReply, png_part, retry_after_secs,
};

/// authlib-injector 用于指示真正 API 根地址的响应头。
const API_LOCATION_HEADER: &str = "x-authlib-injector-api-location";

/// 规范里「凭据无效 / 令牌无效」共用的错误名。
pub const FORBIDDEN_OPERATION: &str = "ForbiddenOperationException";

/// 读验证服务器元数据这一步在服务故障原文里的名字。
const METADATA_STEP: &str = "读取验证服务器信息";

/// Yggdrasil 认证客户端。`api_root` 以 `/` 结尾，其下拼接各 `authserver/*` 端点。
pub struct YggdrasilClient {
    client: reqwest::Client,
    api_root: String,
    retry: RetryPolicy,
}

/// `authenticate` 的结果：令牌对 + 可选角色列表 + 当前选中角色。
#[derive(Debug, Clone)]
pub struct AuthenticateResponse {
    pub access_token: String,
    pub client_token: String,
    /// 账号下可选的角色档案（多角色账号会有多个，供 UI 选择）。
    pub available_profiles: Vec<GameProfile>,
    /// 已绑定/选中的角色（无绑定时为 None）。
    pub selected_profile: Option<GameProfile>,
}

/// `refresh` 的结果：轮换后的令牌对 + 选中角色。
#[derive(Debug, Clone)]
pub struct RefreshResponse {
    pub access_token: String,
    pub client_token: String,
    pub selected_profile: Option<GameProfile>,
}

/// 会话服务器上的角色档案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionProfile {
    /// 角色名；服务器没写时为 None。
    pub name: Option<String>,
    /// 当前启用的皮肤；没有自定义皮肤时为 None。
    pub skin: Option<SkinRef>,
    /// 当前启用的披风；没有时为 None。
    pub cape: Option<CapeRef>,
    /// 会话档案的 uploadableTextures；属性不存在时两项都是 false（规范：没有这一项就什么都不能传）。
    pub uploadable: UploadableTextures,
}

/// ALI 元数据预取结果。
#[derive(Debug, Clone)]
pub struct AliMetadata {
    /// 解析出的真正 API 根地址（以 `/` 结尾）。
    pub api_root: String,
    /// 元数据 JSON 的 Base64 编码（原样字节，供 `-Dauthlibinjector.yggdrasil.prefetched`）。
    pub prefetched: String,
    /// 解析后的元数据。
    pub metadata: YggdrasilMetadata,
}

/// Yggdrasil API 根元数据（GET API 根地址返回）。
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YggdrasilMetadata {
    /// 服务端自定义元信息（服务器名称、注册地址等），结构因服务器而异，原样保留。
    #[serde(default)]
    pub meta: serde_json::Value,
    /// 皮肤域名白名单。
    #[serde(default)]
    pub skin_domains: Vec<String>,
    /// 用于校验材质签名的 RSA 公钥（PEM）。部分服务器可能不提供。
    #[serde(default)]
    pub signature_publickey: String,
}

impl YggdrasilMetadata {
    /// 元数据里的服务器名（`meta.serverName`）；缺失或为空时为 None，由调用方决定回落成什么。
    pub fn server_name(&self) -> Option<&str> {
        self.meta
            .get("serverName")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
    }
}

impl YggdrasilClient {
    /// 用 API 根地址构造（自动补足结尾 `/`）。
    pub fn new(client: reqwest::Client, api_root: impl AsRef<str>) -> Self {
        Self {
            client,
            api_root: ensure_trailing_slash(api_root.as_ref()),
            retry: RetryPolicy::default(),
        }
    }

    /// 覆盖重试策略（测试可关重试）。
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// 用户名 + 密码认证。多角色账号会在 `available_profiles` 返回全部角色供选择。
    pub async fn authenticate(
        &self,
        username: &str,
        password: &str,
        client_token: Option<&str>,
    ) -> Result<AuthenticateResponse> {
        let payload = AuthenticatePayload {
            agent: Agent {
                name: "Minecraft",
                version: 1,
            },
            username,
            password,
            client_token,
            request_user: false,
        };
        retry_async(&self.retry, || async {
            let (status, text) = self
                .post("authserver/authenticate", &payload, "Yggdrasil 认证")
                .await?;
            // 限流时服务器多半会用错误体说明白，登录弹窗要原位显示这句话；带着密码再试几轮只会把限流
            // 拖长。启动续期那几个端点不走这里：那边要的是落成服务故障，好给出离线进单人。
            if status == StatusCode::TOO_MANY_REQUESTS
                && let err @ AuthError::Yggdrasil { .. } = yggdrasil_error(&text, "Yggdrasil 认证")
            {
                return Err(err);
            }
            if let Some(err) = service_unavailable(status, "Yggdrasil 认证") {
                return Err(err);
            }
            if !status.is_success() {
                return Err(yggdrasil_error(&text, "Yggdrasil 认证"));
            }
            let body: AuthenticateBody = parse(&text, "Yggdrasil 认证")?;
            Ok(body.into())
        })
        .await
    }

    /// 刷新令牌（轮换）。传入 `selected_profile` 可在刷新时切换角色（更换角色）。
    pub async fn refresh(
        &self,
        access_token: &str,
        client_token: Option<&str>,
        selected_profile: Option<&GameProfile>,
    ) -> Result<RefreshResponse> {
        let payload = RefreshPayload {
            access_token,
            client_token,
            selected_profile: selected_profile.map(|p| ProfileRef {
                id: &p.id,
                name: &p.name,
            }),
            request_user: false,
        };
        retry_async(&self.retry, || async {
            let (status, text) = self
                .post("authserver/refresh", &payload, "Yggdrasil 刷新")
                .await?;
            if let Some(err) = service_unavailable(status, "Yggdrasil 刷新") {
                return Err(err);
            }
            if !status.is_success() {
                return Err(yggdrasil_error(&text, "Yggdrasil 刷新"));
            }
            let body: RefreshBody = parse(&text, "Yggdrasil 刷新")?;
            Ok(body.into())
        })
        .await
    }

    /// 校验令牌是否仍然有效。204 视为有效，403 视为失效，其它状态报错。
    pub async fn validate(&self, access_token: &str, client_token: Option<&str>) -> Result<bool> {
        let payload = ValidatePayload {
            access_token,
            client_token,
        };
        retry_async(&self.retry, || async {
            let (status, text) = self
                .post("authserver/validate", &payload, "Yggdrasil 校验")
                .await?;
            if status.is_success() {
                return Ok(true);
            }
            if let Some(err) = service_unavailable(status, "Yggdrasil 校验") {
                return Err(err);
            }
            if status == StatusCode::FORBIDDEN {
                return Ok(false);
            }
            Err(yggdrasil_error(&text, "Yggdrasil 校验"))
        })
        .await
    }

    /// 使令牌失效（登出）。规范上无论令牌是否存在都返回 204。
    pub async fn invalidate(&self, access_token: &str, client_token: Option<&str>) -> Result<()> {
        let payload = ValidatePayload {
            access_token,
            client_token,
        };
        retry_async(&self.retry, || async {
            let (status, text) = self
                .post("authserver/invalidate", &payload, "Yggdrasil 登出")
                .await?;
            if status.is_success() {
                return Ok(());
            }
            if let Some(err) = service_unavailable(status, "Yggdrasil 登出") {
                return Err(err);
            }
            Err(yggdrasil_error(&text, "Yggdrasil 登出"))
        })
        .await
    }

    /// 查询角色当前的皮肤：会话服务器档案里 `textures` 属性的 `SKIN`。
    ///
    /// 角色不存在（规范规定回 204）、档案没有 `textures` 属性或属性里没有 `SKIN` 时为 `Ok(None)`。
    pub async fn profile_skin(&self, profile_id: &str) -> Result<Option<SkinRef>> {
        Ok(self
            .session_profile(profile_id)
            .await?
            .and_then(|profile| profile.skin))
    }

    /// 查询角色在会话服务器上的档案：角色名、当前皮肤与披风、能传的材质。角色不存在（规范规定回 204）时为 `Ok(None)`。
    ///
    /// 只读，不碰令牌：令牌仍有效时更新角色名与皮肤用它，不必为此轮换令牌。
    pub async fn session_profile(&self, profile_id: &str) -> Result<Option<SessionProfile>> {
        const CONTEXT: &str = "查询角色档案";
        let url = format!(
            "{}sessionserver/session/minecraft/profile/{profile_id}?unsigned=true",
            self.api_root
        );
        retry_async(&self.retry, || async {
            let resp = self
                .client
                .get(&url)
                .send()
                .await
                .map_err(|source| AuthError::Http {
                    context: CONTEXT,
                    source,
                })?;
            let status = resp.status();
            if status == StatusCode::NO_CONTENT {
                return Ok(None);
            }
            let text = resp.text().await.map_err(|source| AuthError::Http {
                context: CONTEXT,
                source,
            })?;
            if !status.is_success() {
                return Err(AuthError::Response {
                    context: CONTEXT,
                    detail: format!("HTTP {status}"),
                });
            }
            let body: SessionProfileBody = parse(&text, CONTEXT)?;
            let textures = match body.properties.iter().find(|p| p.name == "textures") {
                Some(property) => parse_textures_property(&property.value)?,
                None => ProfileTextures::default(),
            };
            // 规范把「没有这一项」定义为什么材质都不能从启动器传，取默认值就是这个意思，不是在掩盖缺失。
            let uploadable = body
                .properties
                .iter()
                .find(|p| p.name == "uploadableTextures")
                .map(|p| UploadableTextures::parse(&p.value))
                .unwrap_or_default();
            Ok(Some(SessionProfile {
                name: body.name,
                skin: textures.skin,
                cape: textures.cape,
                uploadable,
            }))
        })
        .await
    }

    async fn post<B: Serialize>(
        &self,
        path: &str,
        body: &B,
        context: &'static str,
    ) -> Result<(StatusCode, String)> {
        let url = format!("{}{}", self.api_root, path);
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

impl YggdrasilClient {
    /// 上传皮肤：PUT {api_root}api/user/profile/{profile_id}/skin，multipart 两段：model（slim 或空串）
    /// 与 file（PNG，文件名 skin.png，image/png），Bearer 为 access token。只发一次、不经重试策略。
    pub async fn upload_skin(
        &self,
        access_token: &str,
        profile_id: &str,
        png: Vec<u8>,
        model: SkinModel,
        timeout: Duration,
    ) -> Result<WriteReply> {
        // 规范里 model 只有 slim 与空串两种写法，空串就是宽臂。
        let model = match model {
            SkinModel::Slim => "slim",
            SkinModel::Wide => "",
        };
        let form = Form::new()
            .text("model", model)
            .part("file", png_part(png, SKIN_FILE_NAME));
        let request = self
            .client
            .put(self.texture_url(profile_id, "skin"))
            .multipart(form);
        send_skin_write(request, access_token, timeout, "更换皮肤").await
    }

    /// 清除皮肤：DELETE 同一路径。只发一次。
    pub async fn clear_skin(
        &self,
        access_token: &str,
        profile_id: &str,
        timeout: Duration,
    ) -> Result<WriteReply> {
        let request = self.client.delete(self.texture_url(profile_id, "skin"));
        send_skin_write(request, access_token, timeout, "清除皮肤").await
    }

    /// 上传披风：PUT {api_root}api/user/profile/{profile_id}/cape，multipart 只有 file 一段（PNG，文件名 cape.png，
    /// image/png），Bearer 为 access token；规范规定成功回 204。只发一次、不经重试策略，回音与错误映射同
    /// [`YggdrasilClient::upload_skin`]。
    pub async fn upload_cape(
        &self,
        access_token: &str,
        profile_id: &str,
        png: Vec<u8>,
        timeout: Duration,
    ) -> Result<WriteReply> {
        let form = Form::new().part("file", png_part(png, CAPE_FILE_NAME));
        let request = self
            .client
            .put(self.texture_url(profile_id, "cape"))
            .multipart(form);
        send_skin_write(request, access_token, timeout, "更换披风").await
    }

    /// 清除披风：DELETE 同一路径。只发一次。
    pub async fn clear_cape(
        &self,
        access_token: &str,
        profile_id: &str,
        timeout: Duration,
    ) -> Result<WriteReply> {
        let request = self.client.delete(self.texture_url(profile_id, "cape"));
        send_skin_write(request, access_token, timeout, "清除披风").await
    }

    /// 材质写接口的地址；`texture` 是规范里的材质种类 `skin` 或 `cape`。
    fn texture_url(&self, profile_id: &str, texture: &str) -> String {
        format!("{}api/user/profile/{profile_id}/{texture}", self.api_root)
    }
}

/// 发一次换皮肤或换披风的写请求并认回音。写请求不经重试策略：服务器可能已经收下了却没来得及回话，照着退避
/// 再发几遍只会更快撞上限流；要不要再发、发之前读不读回档案，由调用方决定。
async fn send_skin_write(
    request: reqwest::RequestBuilder,
    access_token: &str,
    timeout: Duration,
    step: &'static str,
) -> Result<WriteReply> {
    let resp = request
        .bearer_auth(access_token)
        .timeout(timeout)
        .send()
        .await
        .map_err(|source| AuthError::Http {
            context: step,
            source,
        })?;
    let status = resp.status();
    // 规范写的是 204；任何 2xx 都算收下。外置的回包里没有档案，新皮肤由调用方读回会话档案确认。
    if status.is_success() {
        return Ok(WriteReply::Accepted);
    }
    if status == StatusCode::UNAUTHORIZED {
        return Ok(WriteReply::Unauthorized);
    }
    // service_unavailable 把 429 也算作服务故障，限流要单独认出来进冷却，所以先判。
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
    Err(skin_write_error(status, &text, step))
}

/// 写接口其余非 2xx 的回音：正文是 Yggdrasil 错误格式就报服务器的原话（皮肤站积分不够时就这样回），
/// 不是（网页、空正文）就只报状态码。规范没定义写接口在 204 以外回什么，读不懂的正文不算解析失败，
/// 所以不用把它报成 Parse 的 [`yggdrasil_error`]。
fn skin_write_error(status: StatusCode, text: &str, context: &'static str) -> AuthError {
    match serde_json::from_str::<YggdrasilErrorBody>(text) {
        Ok(body) => AuthError::Yggdrasil {
            error: body.error,
            error_message: body.error_message,
        },
        Err(_) => AuthError::Response {
            context,
            detail: format!("HTTP {status}"),
        },
    }
}

/// 解码 `textures` 属性（Base64 编码的 JSON），取出 `SKIN` 的地址与模型、`CAPE` 的地址。
///
/// `metadata.model` 为 `slim` 时是细臂模型，其余（`default` 或没有 metadata）都是宽臂模型。
/// 属性里没有 `SKIN` 表示角色没有自定义皮肤，皮肤为 None；`CAPE` 没有时披风为 None。
pub fn parse_textures_property(value: &str) -> Result<ProfileTextures> {
    const CONTEXT: &str = "解析角色材质属性";
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(value.trim())
        .map_err(|e| AuthError::Response {
            context: CONTEXT,
            detail: format!("textures 属性不是合法的 Base64：{e}"),
        })?;
    let text = std::str::from_utf8(&decoded).map_err(|e| AuthError::Response {
        context: CONTEXT,
        detail: format!("textures 属性解码后不是 UTF-8：{e}"),
    })?;
    let TexturesBody { skin, cape } = parse::<TexturesPayload>(text, CONTEXT)?.textures;
    Ok(ProfileTextures {
        skin: skin.map(|skin| SkinRef {
            url: skin.url,
            model: match skin.metadata.and_then(|m| m.model).as_deref() {
                Some("slim") => SkinModel::Slim,
                _ => SkinModel::Wide,
            },
        }),
        cape: cape.map(|cape| CapeRef { url: cape.url }),
    })
}

/// 距截止时刻还剩多少时间，用作单次请求的超时；已过期时给 1 ms，让请求立刻以超时失败。
fn remaining(deadline: Instant) -> Duration {
    deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(1))
}

/// 解析用户填写的服务器地址，得到真正的 API 根地址（以 `/` 结尾）。
///
/// GET 该地址，若响应带 `X-Authlib-Injector-API-Location` 头，则以其为准（可为绝对或相对 URL，
/// 相对 URL 以响应 URL 为基准解析）；否则用（重定向后的）响应 URL 本身。`timeout` 是这一次请求的
/// 总时限，超时报 [`AuthError::Http`]。
pub async fn resolve_api_root(
    client: &reqwest::Client,
    server_url: &str,
    timeout: Duration,
) -> Result<String> {
    let resp = client
        .get(server_url)
        .timeout(timeout)
        .send()
        .await
        .map_err(|source| AuthError::Http {
            context: "解析 ALI 地址",
            source,
        })?;
    let final_url = resp.url().clone();
    if let Some(value) = resp.headers().get(API_LOCATION_HEADER) {
        let loc = value.to_str().map_err(|_| AuthError::Response {
            context: "解析 ALI 地址",
            detail: "X-Authlib-Injector-API-Location 头包含非法字符".into(),
        })?;
        let resolved = final_url.join(loc).map_err(|e| AuthError::Response {
            context: "解析 ALI 地址",
            detail: format!("无法解析 API 地址 {loc}: {e}"),
        })?;
        return Ok(ensure_trailing_slash(resolved.as_str()));
    }
    Ok(ensure_trailing_slash(final_url.as_str()))
}

/// 预取 ALI 元数据：解析 API 根地址后 GET 之，返回根地址、Base64 明文与解析后的元数据。
///
/// `timeout` 是两次请求合计的时限。网络失败与超时报 [`AuthError::Http`]；回 5xx、429 报
/// [`AuthError::ServiceUnavailable`]：启动时这个地址刚通过校验，错的不是地址；连上了但对方不是
/// Yggdrasil 验证服务器（其余非 2xx、不是 JSON、没有 `meta` 对象）报 [`AuthError::NotYggdrasilServer`]。
pub async fn prefetch_metadata(
    client: &reqwest::Client,
    server_url: &str,
    timeout: Duration,
) -> Result<AliMetadata> {
    const CONTEXT: &str = "预取 ALI 元数据";
    let deadline = Instant::now() + timeout;
    let api_root = resolve_api_root(client, server_url, timeout).await?;
    let resp = client
        .get(&api_root)
        .timeout(remaining(deadline))
        .send()
        .await
        .map_err(|source| AuthError::Http {
            context: CONTEXT,
            source,
        })?;
    let status = resp.status();
    let text = resp.text().await.map_err(|source| AuthError::Http {
        context: CONTEXT,
        source,
    })?;
    if let Some(err) = service_unavailable(status, METADATA_STEP) {
        return Err(err);
    }
    let not_yggdrasil = |detail: String| AuthError::NotYggdrasilServer {
        url: api_root.clone(),
        detail,
    };
    if !status.is_success() {
        return Err(not_yggdrasil(format!("API 根地址返回 HTTP {status}")));
    }
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| not_yggdrasil(format!("API 根地址返回的不是 JSON：{e}")))?;
    if !value.get("meta").is_some_and(serde_json::Value::is_object) {
        return Err(not_yggdrasil("返回的 JSON 中缺少 meta 对象".to_owned()));
    }
    let metadata: YggdrasilMetadata = serde_json::from_value(value)
        .map_err(|e| not_yggdrasil(format!("元数据字段类型不符：{e}")))?;
    // 按规范对原样响应字节做 Base64；不重新序列化，避免字段顺序/空白变化。
    let prefetched = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    Ok(AliMetadata {
        api_root,
        prefetched,
        metadata,
    })
}

fn ensure_trailing_slash(url: &str) -> String {
    if url.ends_with('/') {
        url.to_owned()
    } else {
        format!("{url}/")
    }
}

fn parse<T: DeserializeOwned>(text: &str, context: &'static str) -> Result<T> {
    serde_json::from_str(text).map_err(|source| AuthError::Parse { context, source })
}

/// 把 Yggdrasil 错误响应体映射为错误变体；响应体不符合错误格式时归为解析错误。
fn yggdrasil_error(text: &str, context: &'static str) -> AuthError {
    match serde_json::from_str::<YggdrasilErrorBody>(text) {
        Ok(body) => AuthError::Yggdrasil {
            error: body.error,
            error_message: body.error_message,
        },
        Err(source) => AuthError::Parse { context, source },
    }
}

// --- 请求 serde 结构 ---

#[derive(Serialize)]
struct Agent {
    name: &'static str,
    version: u8,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthenticatePayload<'a> {
    agent: Agent,
    username: &'a str,
    password: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_token: Option<&'a str>,
    request_user: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefreshPayload<'a> {
    access_token: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_token: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_profile: Option<ProfileRef<'a>>,
    request_user: bool,
}

#[derive(Serialize)]
struct ProfileRef<'a> {
    id: &'a str,
    name: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ValidatePayload<'a> {
    access_token: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_token: Option<&'a str>,
}

// --- 响应 serde 结构 ---

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthenticateBody {
    access_token: String,
    client_token: String,
    #[serde(default)]
    available_profiles: Vec<ProfileBody>,
    selected_profile: Option<ProfileBody>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshBody {
    access_token: String,
    client_token: String,
    selected_profile: Option<ProfileBody>,
}

#[derive(serde::Deserialize)]
struct ProfileBody {
    id: String,
    name: String,
}

impl From<ProfileBody> for GameProfile {
    fn from(p: ProfileBody) -> Self {
        GameProfile {
            id: p.id,
            name: p.name,
        }
    }
}

impl From<AuthenticateBody> for AuthenticateResponse {
    fn from(b: AuthenticateBody) -> Self {
        Self {
            access_token: b.access_token,
            client_token: b.client_token,
            available_profiles: b.available_profiles.into_iter().map(Into::into).collect(),
            selected_profile: b.selected_profile.map(Into::into),
        }
    }
}

impl From<RefreshBody> for RefreshResponse {
    fn from(b: RefreshBody) -> Self {
        Self {
            access_token: b.access_token,
            client_token: b.client_token,
            selected_profile: b.selected_profile.map(Into::into),
        }
    }
}

#[derive(serde::Deserialize)]
struct SessionProfileBody {
    /// 规范要求有；个别服务器不写时如实为 None，只查皮肤的调用不因此失败。
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    properties: Vec<PropertyBody>,
}

#[derive(serde::Deserialize)]
struct PropertyBody {
    name: String,
    value: String,
}

#[derive(serde::Deserialize)]
struct TexturesPayload {
    textures: TexturesBody,
}

#[derive(serde::Deserialize)]
struct TexturesBody {
    #[serde(rename = "SKIN", default)]
    skin: Option<TextureBody>,
    /// 披风的 metadata 不读。
    #[serde(rename = "CAPE", default)]
    cape: Option<TextureBody>,
}

#[derive(serde::Deserialize)]
struct TextureBody {
    url: String,
    #[serde(default)]
    metadata: Option<TextureMetadata>,
}

#[derive(serde::Deserialize)]
struct TextureMetadata {
    #[serde(default)]
    model: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct YggdrasilErrorBody {
    error: String,
    #[serde(default)]
    error_message: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;
    use wiremock::matchers::{bearer_token, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn no_retry() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 1,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(1),
            multiplier: 1.0,
            jitter: false,
        }
    }

    fn client_for(server: &MockServer) -> YggdrasilClient {
        let http = petalfall_base::http::build_client().expect("构建客户端");
        YggdrasilClient::new(http, format!("{}/", server.uri())).with_retry(no_retry())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn authenticate_parses_profiles() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/authenticate"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "accessToken": "acc-tok",
                "clientToken": "cli-tok",
                "availableProfiles": [
                    { "id": "1111111111111111aaaaaaaaaaaaaaaa", "name": "Hero" },
                    { "id": "2222222222222222bbbbbbbbbbbbbbbb", "name": "Alt" }
                ],
                "selectedProfile": { "id": "1111111111111111aaaaaaaaaaaaaaaa", "name": "Hero" }
            })))
            .mount(&server)
            .await;

        let resp = client_for(&server)
            .authenticate("user@example.com", "pw", None)
            .await
            .unwrap();
        assert_eq!(resp.access_token, "acc-tok");
        assert_eq!(resp.client_token, "cli-tok");
        assert_eq!(resp.available_profiles.len(), 2);
        assert_eq!(resp.available_profiles[1].name, "Alt");
        assert_eq!(resp.selected_profile.unwrap().name, "Hero");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn authenticate_403_surfaces_yggdrasil_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/authenticate"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException",
                "errorMessage": "Invalid credentials. Invalid username or password."
            })))
            .mount(&server)
            .await;

        let err = client_for(&server)
            .authenticate("user", "wrong", None)
            .await
            .unwrap_err();
        match err {
            AuthError::Yggdrasil {
                error,
                error_message,
            } => {
                assert_eq!(error, "ForbiddenOperationException");
                assert!(error_message.contains("Invalid credentials"));
            }
            other => panic!("期望 Yggdrasil 错误，得到 {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refresh_switches_profile() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "accessToken": "new-acc",
                "clientToken": "cli-tok",
                "selectedProfile": { "id": "2222222222222222bbbbbbbbbbbbbbbb", "name": "Alt" }
            })))
            .mount(&server)
            .await;

        let target = GameProfile {
            id: "2222222222222222bbbbbbbbbbbbbbbb".into(),
            name: "Alt".into(),
        };
        let resp = client_for(&server)
            .refresh("old-acc", Some("cli-tok"), Some(&target))
            .await
            .unwrap();
        assert_eq!(resp.access_token, "new-acc");
        assert_eq!(resp.selected_profile.unwrap().name, "Alt");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn validate_true_on_204_false_on_403() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        assert!(client_for(&server).validate("tok", None).await.unwrap());

        let server2 = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException",
                "errorMessage": "Invalid token."
            })))
            .mount(&server2)
            .await;
        assert!(!client_for(&server2).validate("tok", None).await.unwrap());
    }

    /// 皮肤站故障时回的是 HTML 故障页或空响应，解析不了错误体：要先按状态码认成服务故障，
    /// 否则会被当成解析失败，续期时再落成「登录已失效」。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn server_faults_are_service_unavailable_before_the_body_is_parsed() {
        let server = MockServer::start().await;
        let fault_page = "<html><body>503 Service Temporarily Unavailable</body></html>";
        for (endpoint, status) in [
            ("/authserver/authenticate", 429),
            ("/authserver/refresh", 502),
            ("/authserver/validate", 503),
            ("/authserver/invalidate", 500),
        ] {
            Mock::given(method("POST"))
                .and(path(endpoint))
                .respond_with(ResponseTemplate::new(status).set_body_string(fault_page))
                .mount(&server)
                .await;
        }
        let client = client_for(&server);
        let outcomes = [
            client.authenticate("u", "p", None).await.map(|_| ()),
            client.refresh("tok", Some("cli"), None).await.map(|_| ()),
            client.validate("tok", Some("cli")).await.map(|_| ()),
            client.invalidate("tok", Some("cli")).await,
        ];
        let seen: Vec<_> = outcomes
            .into_iter()
            .map(|outcome| match outcome.expect_err("故障响应必须报错") {
                AuthError::ServiceUnavailable { step, status } => (step, status),
                other => panic!("期望 ServiceUnavailable，得到 {other:?}"),
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("Yggdrasil 认证", 429),
                ("Yggdrasil 刷新", 502),
                ("Yggdrasil 校验", 503),
                ("Yggdrasil 登出", 500),
            ]
        );
        let message = AuthError::ServiceUnavailable {
            step: "Yggdrasil 刷新",
            status: 502,
        }
        .to_string();
        assert!(
            !message.contains("微软"),
            "外置登录的故障不能说成微软：{message}"
        );
    }

    /// 认证接口限流时服务器会用错误体说明白，登录弹窗要原位显示这句话；带着密码再试几轮只会把限流拖长。
    /// 没有错误体的 429 仍是服务故障，见上一条用例。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn throttled_login_keeps_the_servers_words_and_is_not_retried() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/authenticate"))
            .respond_with(ResponseTemplate::new(429).set_body_json(json!({
                "error": "TooManyRequests",
                "errorMessage": "请求过于频繁，请稍后再试"
            })))
            .mount(&server)
            .await;
        let client = client_for(&server).with_retry(RetryPolicy {
            max_attempts: 3,
            ..no_retry()
        });

        let err = client.authenticate("u", "p", None).await.unwrap_err();
        match err {
            AuthError::Yggdrasil {
                error,
                error_message,
            } => {
                assert_eq!(error, "TooManyRequests");
                assert_eq!(error_message, "请求过于频繁，请稍后再试");
            }
            other => panic!("期望 Yggdrasil，得到 {other:?}"),
        }
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    /// 4xx 仍按 Yggdrasil 的错误体解析，凭据错误照旧是凭据错误。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn client_errors_still_read_the_yggdrasil_error_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": "IllegalArgumentException",
                "errorMessage": "Access token already has a profile assigned."
            })))
            .mount(&server)
            .await;
        let err = client_for(&server)
            .refresh("tok", Some("cli"), None)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AuthError::Yggdrasil { error, .. } if error == "IllegalArgumentException"),
            "{err:?}"
        );
    }

    const TEST_TIMEOUT: Duration = Duration::from_secs(10);

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prefetch_follows_relative_api_location_header() {
        let server = MockServer::start().await;
        let metadata_json = json!({
            "meta": { "serverName": "Petal Test" },
            "skinDomains": ["example.com", ".littleskin.cn"],
            "signaturePublickey": "-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----"
        });
        // 根地址返回相对定位头，不含元数据主体。
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("X-Authlib-Injector-API-Location", "/api/yggdrasil"),
            )
            .mount(&server)
            .await;
        // 解析出的 API 根地址（带结尾斜杠）返回元数据。
        Mock::given(method("GET"))
            .and(path("/api/yggdrasil/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(metadata_json.clone()))
            .mount(&server)
            .await;

        let http = petalfall_base::http::build_client().unwrap();
        let ali = prefetch_metadata(&http, &server.uri(), TEST_TIMEOUT)
            .await
            .unwrap();

        assert_eq!(ali.api_root, format!("{}/api/yggdrasil/", server.uri()));
        assert_eq!(ali.metadata.server_name(), Some("Petal Test"));
        assert_eq!(
            ali.metadata.skin_domains,
            vec!["example.com".to_string(), ".littleskin.cn".to_string()]
        );
        // 预取串 Base64 解码后应是可解析回同一元数据的 JSON。
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(ali.prefetched.as_bytes())
            .unwrap();
        let roundtrip: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
        assert_eq!(roundtrip["skinDomains"][1], ".littleskin.cn");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prefetch_without_header_uses_response_url() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "meta": {},
                "skinDomains": ["direct.example"]
            })))
            .mount(&server)
            .await;

        let http = petalfall_base::http::build_client().unwrap();
        let ali = prefetch_metadata(&http, &server.uri(), TEST_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(ali.api_root, format!("{}/", server.uri()));
        assert_eq!(
            ali.metadata.skin_domains,
            vec!["direct.example".to_string()]
        );
        // meta 里没有 serverName：如实为 None，由上层回落到主机名。
        assert_eq!(ali.metadata.server_name(), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prefetch_rejects_servers_that_are_not_yggdrasil() {
        let http = petalfall_base::http::build_client().unwrap();
        // 网页、没有 meta 的 JSON、非 2xx：都能连上，但都不是验证服务器。
        let cases = [
            ResponseTemplate::new(200).set_body_string("<html>皮肤站首页</html>"),
            ResponseTemplate::new(200).set_body_json(json!({ "status": "ok" })),
            ResponseTemplate::new(200).set_body_json(json!({ "meta": "not-an-object" })),
            ResponseTemplate::new(404).set_body_string("Not Found"),
        ];
        for template in cases {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/"))
                .respond_with(template)
                .mount(&server)
                .await;
            let err = prefetch_metadata(&http, &server.uri(), TEST_TIMEOUT)
                .await
                .unwrap_err();
            match err {
                AuthError::NotYggdrasilServer { url, .. } => {
                    assert_eq!(url, format!("{}/", server.uri()))
                }
                other => panic!("期望 NotYggdrasilServer，得到 {other:?}"),
            }
        }
    }

    /// 地址是对的，只是验证服务器此刻出了故障：不能说成「不是验证服务器」，那样玩家会去改一个没写错的地址。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prefetch_reports_a_server_fault_as_an_outage_not_a_wrong_address() {
        let http = petalfall_base::http::build_client().unwrap();
        for status in [429, 500, 503] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/"))
                .respond_with(
                    ResponseTemplate::new(status).set_body_string("<html>服务维护中</html>"),
                )
                .mount(&server)
                .await;
            let err = prefetch_metadata(&http, &server.uri(), TEST_TIMEOUT)
                .await
                .unwrap_err();
            match err {
                AuthError::ServiceUnavailable { step, status: seen } => {
                    assert_eq!(step, METADATA_STEP);
                    assert_eq!(seen, status);
                }
                other => panic!("HTTP {status} 期望 ServiceUnavailable，得到 {other:?}"),
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prefetch_times_out_as_http_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "meta": {} }))
                    .set_delay(Duration::from_secs(5)),
            )
            .mount(&server)
            .await;

        let http = petalfall_base::http::build_client().unwrap();
        let started = Instant::now();
        let err = prefetch_metadata(&http, &server.uri(), Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(3), "超时没有生效");
        match err {
            AuthError::Http { source, .. } => assert!(source.is_timeout()),
            other => panic!("期望 Http 超时，得到 {other:?}"),
        }
    }

    fn encode_textures(json: serde_json::Value) -> String {
        base64::engine::general_purpose::STANDARD.encode(json.to_string())
    }

    #[test]
    fn textures_property_yields_url_and_slim_model() {
        // 结构与规范一致的夹具：timestamp / profileId / profileName / textures。
        let value = encode_textures(json!({
            "timestamp": 1_700_000_000_000_u64,
            "profileId": "1111111111111111aaaaaaaaaaaaaaaa",
            "profileName": "Hero",
            "textures": {
                "SKIN": {
                    "url": "https://littleskin.cn/textures/abc123",
                    "metadata": { "model": "slim" }
                },
                "CAPE": { "url": "https://littleskin.cn/textures/cape" }
            }
        }));
        assert_eq!(
            parse_textures_property(&value).unwrap().skin,
            Some(SkinRef {
                url: "https://littleskin.cn/textures/abc123".into(),
                model: SkinModel::Slim,
            })
        );

        // 没有 metadata 与 model 为 default 都是宽臂。
        for skin in [
            json!({ "url": "https://s/1" }),
            json!({ "url": "https://s/1", "metadata": { "model": "default" } }),
        ] {
            let value = encode_textures(json!({ "textures": { "SKIN": skin } }));
            assert_eq!(
                parse_textures_property(&value).unwrap().skin.unwrap().model,
                SkinModel::Wide
            );
        }

        // 没有 SKIN：角色没有自定义皮肤。
        let value = encode_textures(json!({ "textures": {} }));
        assert_eq!(parse_textures_property(&value).unwrap().skin, None);
    }

    #[test]
    fn textures_property_reads_the_cape_with_or_without_a_skin() {
        let skin = json!({ "url": "https://skins.example/hero.png" });
        let cape = json!({ "url": "https://skins.example/hero-cape.png" });
        let hero_skin = SkinRef {
            url: "https://skins.example/hero.png".into(),
            model: SkinModel::Wide,
        };
        let hero_cape = CapeRef {
            url: "https://skins.example/hero-cape.png".into(),
        };
        let parse = |textures: serde_json::Value| {
            parse_textures_property(&encode_textures(json!({ "textures": textures }))).unwrap()
        };

        assert_eq!(
            parse(json!({ "SKIN": skin, "CAPE": cape })),
            ProfileTextures {
                skin: Some(hero_skin.clone()),
                cape: Some(hero_cape.clone()),
            }
        );
        assert_eq!(
            parse(json!({ "SKIN": skin })),
            ProfileTextures {
                skin: Some(hero_skin),
                cape: None,
            },
            "没有 CAPE：没有披风"
        );
        assert_eq!(
            parse(json!({ "CAPE": cape })),
            ProfileTextures {
                skin: None,
                cape: Some(hero_cape),
            },
            "只有披风的角色：皮肤为空，披风照取"
        );
    }

    #[test]
    fn malformed_textures_property_is_an_error() {
        assert!(matches!(
            parse_textures_property("这不是 base64"),
            Err(AuthError::Response { .. })
        ));
        let not_json = base64::engine::general_purpose::STANDARD.encode("plain text");
        assert!(matches!(
            parse_textures_property(&not_json),
            Err(AuthError::Parse { .. })
        ));
    }

    /// 档案查询给出角色名、皮肤、披风与能传的材质；没有 textures 属性时皮肤与披风为空，没写名字时名字为空，
    /// 没有 uploadableTextures 时什么都不能传，角色不存在（204）为 None。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn session_profile_reads_name_skin_and_cape() {
        let server = MockServer::start().await;
        let textures = encode_textures(json!({
            "textures": {
                "SKIN": { "url": "https://skins.example/hero.png", "metadata": { "model": "slim" } },
                "CAPE": { "url": "https://skins.example/hero-cape.png" }
            }
        }));
        let profile_path = |id: &str| format!("/sessionserver/session/minecraft/profile/{id}");
        Mock::given(method("GET"))
            .and(path(profile_path("1111111111111111aaaaaaaaaaaaaaaa")))
            .and(query_param("unsigned", "true"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "1111111111111111aaaaaaaaaaaaaaaa",
                "name": "HeroRenamed",
                "properties": [
                    { "name": "textures", "value": textures },
                    { "name": "uploadableTextures", "value": "skin,cape" }
                ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(profile_path("5555555555555555eeeeeeeeeeeeeeee")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "5555555555555555eeeeeeeeeeeeeeee",
                "name": "CapeOnly",
                "properties": [ { "name": "uploadableTextures", "value": "cape" } ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(profile_path("3333333333333333cccccccccccccccc")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "3333333333333333cccccccccccccccc", "name": "Plain"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(profile_path("4444444444444444dddddddddddddddd")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "4444444444444444dddddddddddddddd", "properties": []
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(profile_path("2222222222222222bbbbbbbbbbbbbbbb")))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let client = client_for(&server);
        assert_eq!(
            client
                .session_profile("1111111111111111aaaaaaaaaaaaaaaa")
                .await
                .unwrap(),
            Some(SessionProfile {
                name: Some("HeroRenamed".into()),
                skin: Some(SkinRef {
                    url: "https://skins.example/hero.png".into(),
                    model: SkinModel::Slim,
                }),
                cape: Some(CapeRef {
                    url: "https://skins.example/hero-cape.png".into()
                }),
                uploadable: UploadableTextures {
                    skin: true,
                    cape: true
                },
            })
        );
        assert_eq!(
            client
                .session_profile("5555555555555555eeeeeeeeeeeeeeee")
                .await
                .unwrap(),
            Some(SessionProfile {
                name: Some("CapeOnly".into()),
                skin: None,
                cape: None,
                uploadable: UploadableTextures {
                    skin: false,
                    cape: true
                },
            })
        );
        assert_eq!(
            client
                .session_profile("3333333333333333cccccccccccccccc")
                .await
                .unwrap(),
            Some(SessionProfile {
                name: Some("Plain".into()),
                skin: None,
                cape: None,
                uploadable: UploadableTextures::default(),
            })
        );
        assert_eq!(
            client
                .session_profile("4444444444444444dddddddddddddddd")
                .await
                .unwrap(),
            Some(SessionProfile {
                name: None,
                skin: None,
                cape: None,
                uploadable: UploadableTextures::default(),
            })
        );
        assert_eq!(
            client
                .session_profile("2222222222222222bbbbbbbbbbbbbbbb")
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn profile_skin_reads_session_textures_and_204_means_none() {
        let server = MockServer::start().await;
        let textures = encode_textures(json!({
            "textures": { "SKIN": { "url": "https://skins.example/hero.png" } }
        }));
        Mock::given(method("GET"))
            .and(path(
                "/sessionserver/session/minecraft/profile/1111111111111111aaaaaaaaaaaaaaaa",
            ))
            .and(query_param("unsigned", "true"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "1111111111111111aaaaaaaaaaaaaaaa",
                "name": "Hero",
                "properties": [ { "name": "textures", "value": textures } ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(
                "/sessionserver/session/minecraft/profile/2222222222222222bbbbbbbbbbbbbbbb",
            ))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let client = client_for(&server);
        assert_eq!(
            client
                .profile_skin("1111111111111111aaaaaaaaaaaaaaaa")
                .await
                .unwrap(),
            Some(SkinRef {
                url: "https://skins.example/hero.png".into(),
                model: SkinModel::Wide,
            })
        );
        assert_eq!(
            client
                .profile_skin("2222222222222222bbbbbbbbbbbbbbbb")
                .await
                .unwrap(),
            None
        );
    }

    const PROFILE_ID: &str = "1111111111111111aaaaaaaaaaaaaaaa";
    const SKIN_PATH: &str = "/api/user/profile/1111111111111111aaaaaaaaaaaaaaaa/skin";
    const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

    /// 开着重试的客户端：写请求若误经重试策略，`expect(1)` 会挂。
    fn retrying_client_for(server: &MockServer) -> YggdrasilClient {
        client_for(server).with_retry(RetryPolicy {
            max_attempts: 3,
            ..no_retry()
        })
    }

    fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    /// 按 Content-Type 里的 boundary 切开 multipart 请求体：每段的头部文本与原始字节。
    fn multipart_parts(request: &wiremock::Request) -> Vec<(String, Vec<u8>)> {
        let content_type = request
            .headers
            .get("content-type")
            .expect("multipart 请求带 Content-Type")
            .to_str()
            .unwrap();
        let (_, boundary) = content_type
            .split_once("boundary=")
            .expect("Content-Type 带 boundary");
        let separator = format!("\r\n--{boundary}");
        let mut rest = request
            .body
            .strip_prefix(format!("--{boundary}\r\n").as_bytes())
            .expect("请求体以第一条分隔线开头");
        let mut parts = Vec::new();
        loop {
            let end = find_bytes(rest, separator.as_bytes()).expect("每段之后都有分隔线");
            let (part, tail) = rest.split_at(end);
            let head_end = find_bytes(part, b"\r\n\r\n").expect("段头与内容之间有空行");
            parts.push((
                String::from_utf8(part[..head_end].to_vec()).unwrap(),
                part[head_end + 4..].to_vec(),
            ));
            let tail = &tail[separator.len()..];
            if tail.starts_with(b"--") {
                return parts;
            }
            rest = tail.strip_prefix(b"\r\n").expect("分隔线后换行");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn upload_skin_puts_model_and_png_parts_with_bearer() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path(SKIN_PATH))
            .and(bearer_token("acc-tok"))
            .respond_with(ResponseTemplate::new(204))
            .expect(2)
            .mount(&server)
            .await;
        // 带 \r\n-- 与非 UTF-8 字节，确认文件段按原样字节发出。
        let png = b"\x89PNG\r\n\x1a\n\r\n--\x00\xff\xfe".to_vec();
        let client = retrying_client_for(&server);

        for model in [SkinModel::Slim, SkinModel::Wide] {
            let reply = client
                .upload_skin("acc-tok", PROFILE_ID, png.clone(), model, WRITE_TIMEOUT)
                .await
                .unwrap();
            assert_eq!(reply, WriteReply::Accepted);
        }

        let requests = server.received_requests().await.unwrap();
        let sent_models: Vec<Vec<u8>> = requests
            .iter()
            .map(|request| {
                let parts = multipart_parts(request);
                assert_eq!(parts.len(), 2, "恰有 model 与 file 两段");
                let (model_head, model_body) = &parts[0];
                assert_eq!(model_head, "Content-Disposition: form-data; name=\"model\"");
                let (file_head, file_body) = &parts[1];
                assert_eq!(
                    file_head,
                    "Content-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\n\
                     Content-Type: image/png"
                );
                assert_eq!(file_body, &png);
                model_body.clone()
            })
            .collect();
        assert_eq!(sent_models, [b"slim".to_vec(), Vec::new()]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn clear_skin_deletes_the_same_path_with_bearer() {
        let server = MockServer::start().await;
        Mock::given(method("DELETE"))
            .and(path(SKIN_PATH))
            .and(bearer_token("acc-tok"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let reply = retrying_client_for(&server)
            .clear_skin("acc-tok", PROFILE_ID, WRITE_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(reply, WriteReply::Accepted);
    }

    /// 每种回音都只发一次：积分不够的 403 是服务器原话，不是令牌失效；429 不按服务故障报，要带上等待秒数；
    /// 读不懂的正文只报状态码。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn skin_write_replies_are_mapped_without_retrying() {
        let not_found_page = "<html><body>404 Not Found</body></html>";
        let cases = [
            ResponseTemplate::new(403).set_body_json(json!({
                "error": FORBIDDEN_OPERATION,
                "errorMessage": "积分不足"
            })),
            ResponseTemplate::new(401),
            ResponseTemplate::new(429)
                .insert_header("Retry-After", "90")
                .set_body_json(json!({ "error": "TooManyRequests", "errorMessage": "慢一点" })),
            ResponseTemplate::new(503).set_body_string("<html>服务维护中</html>"),
            ResponseTemplate::new(404).set_body_string(not_found_page),
        ];
        let mut outcomes = Vec::new();
        for template in cases {
            let server = MockServer::start().await;
            Mock::given(method("PUT"))
                .and(path(SKIN_PATH))
                .respond_with(template)
                .expect(1)
                .mount(&server)
                .await;
            outcomes.push(
                retrying_client_for(&server)
                    .upload_skin(
                        "acc-tok",
                        PROFILE_ID,
                        b"png".to_vec(),
                        SkinModel::Wide,
                        WRITE_TIMEOUT,
                    )
                    .await,
            );
            server.verify().await;
        }

        let [forbidden, unauthorized, throttled, outage, not_found] =
            <[_; 5]>::try_from(outcomes).unwrap();
        match forbidden {
            Err(AuthError::Yggdrasil {
                error,
                error_message,
            }) => {
                assert_eq!(error, FORBIDDEN_OPERATION);
                assert_eq!(error_message, "积分不足");
            }
            other => panic!("期望 Yggdrasil，得到 {other:?}"),
        }
        assert_eq!(unauthorized.unwrap(), WriteReply::Unauthorized);
        match throttled {
            Err(AuthError::RateLimited { step, retry_after }) => {
                assert_eq!(step, "更换皮肤");
                assert_eq!(retry_after, Some(90));
            }
            other => panic!("期望 RateLimited，得到 {other:?}"),
        }
        match outage {
            Err(AuthError::ServiceUnavailable { step, status }) => {
                assert_eq!((step, status), ("更换皮肤", 503));
            }
            other => panic!("期望 ServiceUnavailable，得到 {other:?}"),
        }
        match not_found {
            Err(AuthError::Response { context, detail }) => {
                assert_eq!(context, "更换皮肤");
                assert!(detail.starts_with("HTTP 404"), "{detail}");
            }
            other => panic!("期望 Response，得到 {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn clear_skin_rate_limit_names_its_step_and_defaults_the_wait() {
        let server = MockServer::start().await;
        Mock::given(method("DELETE"))
            .and(path(SKIN_PATH))
            .respond_with(ResponseTemplate::new(429))
            .expect(1)
            .mount(&server)
            .await;

        let err = retrying_client_for(&server)
            .clear_skin("acc-tok", PROFILE_ID, WRITE_TIMEOUT)
            .await
            .unwrap_err();
        match err {
            AuthError::RateLimited { step, retry_after } => {
                assert_eq!(step, "清除皮肤");
                assert_eq!(retry_after, None);
            }
            other => panic!("期望 RateLimited，得到 {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn skin_write_timeout_is_an_http_error_and_not_retried() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path(SKIN_PATH))
            .respond_with(ResponseTemplate::new(204).set_delay(Duration::from_secs(5)))
            .expect(1)
            .mount(&server)
            .await;

        let started = Instant::now();
        let err = retrying_client_for(&server)
            .upload_skin(
                "acc-tok",
                PROFILE_ID,
                b"png".to_vec(),
                SkinModel::Slim,
                Duration::from_millis(300),
            )
            .await
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(3), "时限没有生效");
        match err {
            AuthError::Http { context, source } => {
                assert_eq!(context, "更换皮肤");
                assert!(source.is_timeout(), "{source:?}");
            }
            other => panic!("期望 Http 超时，得到 {other:?}"),
        }
    }

    // --- 披风的写接口 ---

    const CAPE_PATH: &str = "/api/user/profile/1111111111111111aaaaaaaaaaaaaaaa/cape";

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn upload_cape_puts_a_single_png_file_part_with_bearer() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path(CAPE_PATH))
            .and(bearer_token("acc-tok"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        // 带 \r\n-- 与非 UTF-8 字节，确认文件段按原样字节发出。
        let png = b"\x89PNG\r\n\x1a\n\r\n--\x00\xff\xfecape".to_vec();

        let reply = retrying_client_for(&server)
            .upload_cape("acc-tok", PROFILE_ID, png.clone(), WRITE_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(reply, WriteReply::Accepted);

        let requests = server.received_requests().await.unwrap();
        let parts = multipart_parts(&requests[0]);
        assert_eq!(parts.len(), 1, "披风只有 file 一段，没有 model");
        let (file_head, file_body) = &parts[0];
        assert_eq!(
            file_head,
            "Content-Disposition: form-data; name=\"file\"; filename=\"cape.png\"\r\n\
             Content-Type: image/png"
        );
        assert_eq!(file_body, &png);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn clear_cape_deletes_the_cape_path_once_with_bearer() {
        let server = MockServer::start().await;
        Mock::given(method("DELETE"))
            .and(path(CAPE_PATH))
            .and(bearer_token("acc-tok"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let reply = retrying_client_for(&server)
            .clear_cape("acc-tok", PROFILE_ID, WRITE_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(reply, WriteReply::Accepted);
        let requests = server.received_requests().await.unwrap();
        assert!(requests[0].body.is_empty(), "清除披风不带请求体");
    }

    /// 皮肤站不许传或清披风时回的 403 是服务器原话（积分不够、没开放披风），原样报出，不当作令牌失效。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cape_writes_forbidden_by_the_server_keep_its_words() {
        for clear in [false, true] {
            let server = MockServer::start().await;
            Mock::given(method(if clear { "DELETE" } else { "PUT" }))
                .and(path(CAPE_PATH))
                .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                    "error": FORBIDDEN_OPERATION,
                    "errorMessage": "本站不允许上传披风"
                })))
                .expect(1)
                .mount(&server)
                .await;
            let client = retrying_client_for(&server);
            let outcome = if clear {
                client
                    .clear_cape("acc-tok", PROFILE_ID, WRITE_TIMEOUT)
                    .await
            } else {
                client
                    .upload_cape("acc-tok", PROFILE_ID, b"png".to_vec(), WRITE_TIMEOUT)
                    .await
            };
            server.verify().await;
            match outcome {
                Err(AuthError::Yggdrasil {
                    error,
                    error_message,
                }) => {
                    assert_eq!(error, FORBIDDEN_OPERATION);
                    assert_eq!(error_message, "本站不允许上传披风");
                }
                other => panic!("期望 Yggdrasil，得到 {other:?}"),
            }
        }
    }
}
