use super::*;
use crate::auth::{AuthServerInfo, authlib_account};
use petalfall_auth::GameProfile;
use serde_json::json;
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const MS_UUID: &str = "0123456789abcdef0123456789abcdef";
const HERO: &str = "1111111111111111aaaaaaaaaaaaaaaa";
const SKINS: &str = "/minecraft/profile/skins";
const ACTIVE_SKIN: &str = "/minecraft/profile/skins/active";
const ACTIVE_CAPE: &str = "/minecraft/profile/capes/active";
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
fn profile_body(skin: Option<&SkinRef>) -> serde_json::Value {
    let skins = match skin {
        Some(skin) => json!([{
            "id": "s", "state": "ACTIVE", "url": skin.url,
            "variant": match skin.model { SkinModel::Wide => "CLASSIC", SkinModel::Slim => "SLIM" }
        }]),
        None => json!([]),
    };
    json!({ "id": MS_UUID, "name": "PetalPlayer", "skins": skins })
}

fn profile_reply(skin: Option<&SkinRef>) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(profile_body(skin))
}

fn cape_at(server: &MockServer, name: &str) -> CapeRef {
    CapeRef {
        url: format!("{}/textures/{name}", server.uri()),
    }
}

/// 一张 64x32 的纯色披风，`red` 不同像素就不同。
fn cape_png(red: u8) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(64, 32, image::Rgba([red, 40, 90, 255]));
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    png
}

/// 正版档案：启用的皮肤是 `skin`，拥有 `capes` 这几件（id 与地址），id 为 `active` 的那件启用，None 为都不启用。
fn profile_with_capes(
    skin: Option<&SkinRef>,
    capes: &[(&str, &CapeRef)],
    active: Option<&str>,
) -> ResponseTemplate {
    let owned: Vec<_> = capes
        .iter()
        .map(|(id, cape)| {
            json!({
                "id": id,
                "state": if Some(*id) == active { "ACTIVE" } else { "INACTIVE" },
                "url": cape.url,
                "alias": format!("Cape {id}"),
            })
        })
        .collect();
    let mut body = profile_body(skin);
    body["capes"] = json!(owned);
    ResponseTemplate::new(200).set_body_json(body)
}

/// mock 上 `cape` 那个地址回 `png`，读回地址没变时才有旧图可比。
async fn serve_cape(server: &MockServer, cape: &CapeRef, png: Vec<u8>) {
    let at = cape.url.strip_prefix(&server.uri()).unwrap().to_owned();
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(ResponseTemplate::new(200).set_body_raw(png, "image/png"))
        .mount(server)
        .await;
}

fn set_stored_cape(petalfall: &Petalfall, uuid: &str, cape: Option<CapeRef>) {
    petalfall
        .update_credential_account(uuid, |stored| stored.cape = cape)
        .unwrap();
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
        .change_texture_within(
            MS_UUID,
            TextureChange::Skin(upload(png, SkinModel::Slim)),
            SHORT,
        )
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

fn cape_path() -> String {
    format!("/api/user/profile/{HERO}/cape")
}

/// 外置会话档案：名字 `name`、皮肤 `skin`，`uploadable` 为 uploadableTextures 的值（None 为没有这一项）。
fn session_profile(
    name: &str,
    skin: Option<&SkinRef>,
    uploadable: Option<&str>,
) -> ResponseTemplate {
    session_profile_with(name, skin, None, uploadable)
}

/// 同 [`session_profile`]，另带披风 `cape`。
fn session_profile_with(
    name: &str,
    skin: Option<&SkinRef>,
    cape: Option<&CapeRef>,
    uploadable: Option<&str>,
) -> ResponseTemplate {
    let mut properties = Vec::new();
    let mut textures = serde_json::Map::new();
    if let Some(skin) = skin {
        let mut entry = json!({ "url": skin.url });
        if skin.model == SkinModel::Slim {
            entry["metadata"] = json!({ "model": "slim" });
        }
        textures.insert("SKIN".to_owned(), entry);
    }
    if let Some(cape) = cape {
        textures.insert("CAPE".to_owned(), json!({ "url": cape.url }));
    }
    if !textures.is_empty() {
        let textures = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            json!({ "textures": textures }).to_string(),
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

/// 上传回 403 ForbiddenOperationException（皮肤站积分不够也回它）：原样报出，账户仍是正常、令牌不动，皮肤与
/// 披风一样。上传路径要是照续期的规矩把它判成令牌失效，账户会被标成要重新登录，本用例即挂。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forbidden_authlib_upload_keeps_the_account_usable() {
    let server = MockServer::start().await;
    mount_validate(&server, true).await;
    mount_profiles(
        &server,
        1,
        session_profile("Hero", None, Some("skin,cape")),
        session_profile("Hero", None, Some("skin,cape")),
    )
    .await;
    for texture in [texture_path(), cape_path()] {
        Mock::given(method("PUT"))
            .and(path(texture))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException", "errorMessage": "积分不足"
            })))
            .expect(1)
            .mount(&server)
            .await;
    }
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = facade(&tmp, &server);
    let before = store_authlib(&petalfall, &server, None);

    let errors = [
        petalfall
            .change_skin(HERO, upload(skin_png(1), SkinModel::Wide))
            .await
            .unwrap_err(),
        petalfall
            .upload_cape(HERO, Arc::new(cape_png(1)))
            .await
            .unwrap_err(),
    ];
    for err in errors {
        assert!(
            matches!(
                &err,
                CoreError::Auth(AuthError::Yggdrasil { error, error_message })
                    if error == "ForbiddenOperationException" && error_message == "积分不足"
            ),
            "{err:?}"
        );
    }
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

// ---- 披风 ----

/// 正版切换与隐藏：PUT 只带所选那件的 id，DELETE 隐藏；回包就是档案，直接写回皮肤与披风，不再读一遍档案。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switching_and_hiding_capes_write_back_the_profile_in_the_reply() {
    let server = MockServer::start().await;
    let skin = skin_at(&server, "skin", SkinModel::Wide);
    let first = cape_at(&server, "first");
    let second = cape_at(&server, "second");
    let owned = [("c1", &first), ("c2", &second)];
    Mock::given(method("PUT"))
        .and(path(ACTIVE_CAPE))
        .and(body_json(json!({ "capeId": "c2" })))
        .respond_with(profile_with_capes(Some(&skin), &owned, Some("c2")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(ACTIVE_CAPE))
        .respond_with(profile_with_capes(Some(&skin), &owned, None))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(PROFILE))
        .respond_with(profile_reply(Some(&skin)))
        .expect(0)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = facade(&tmp, &server);
    store_microsoft(&petalfall, true, Some(skin.clone()));
    set_stored_cape(&petalfall, MS_UUID, Some(first));

    let shown = petalfall
        .set_cape(MS_UUID, Some("c2".into()))
        .await
        .unwrap();
    assert!(!shown.stale);
    assert_eq!(shown.previous, Some(skin.clone()));
    assert_eq!(shown.account.unwrap().cape, Some(second.clone()));
    assert_eq!(stored(&tmp, MS_UUID).unwrap().cape, Some(second));
    let puts = requests(&server, "PUT", ACTIVE_CAPE).await;
    assert_eq!(bearer(&puts[0]), "Bearer MC-OLD");

    let hidden = petalfall.set_cape(MS_UUID, None).await.unwrap();
    assert!(!hidden.stale);
    let kept = stored(&tmp, MS_UUID).unwrap();
    assert_eq!(kept.cape, None);
    assert_eq!(kept.skin, Some(skin));
}

/// 切换的 PUT 2 秒才回，以 300 毫秒时限必然超时；读回的档案里启用的是 `active_after`。换之前启用的是 c1。
async fn cape_switch_timing_out(
    active_after: &str,
) -> (Result<SkinChangeOutcome>, MockServer, tempfile::TempDir) {
    let server = MockServer::start().await;
    let first = cape_at(&server, "first");
    let second = cape_at(&server, "second");
    let owned = [("c1", &first), ("c2", &second)];
    Mock::given(method("PUT"))
        .and(path(ACTIVE_CAPE))
        .respond_with(
            profile_with_capes(None, &owned, Some("c2")).set_delay(Duration::from_secs(2)),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(PROFILE))
        .respond_with(profile_with_capes(None, &owned, Some(active_after)))
        .expect(1)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = facade(&tmp, &server);
    store_microsoft(&petalfall, true, None);
    set_stored_cape(&petalfall, MS_UUID, Some(first));

    let outcome = petalfall
        .change_texture_within(
            MS_UUID,
            TextureChange::Cape(CapeChange::Show("c2".into())),
            SHORT,
        )
        .await;
    (outcome, server, tmp)
}

/// 切换超时：读回档案，启用的正是所选那件才算换上并写回；启用的还是原来那件就确认不了，报网络错误，记录不动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timed_out_cape_switch_is_judged_by_the_active_cape_id() {
    let (outcome, server, tmp) = cape_switch_timing_out("c2").await;
    assert!(!outcome.unwrap().stale);
    assert_eq!(
        stored(&tmp, MS_UUID).unwrap().cape,
        Some(cape_at(&server, "second"))
    );

    let (outcome, server, tmp) = cape_switch_timing_out("c1").await;
    match outcome {
        Err(CoreError::Auth(AuthError::Http { context, source })) => {
            assert_eq!(context, "更换披风：未能确认是否已更换，已重新读取档案");
            assert!(source.is_timeout(), "{source:?}");
        }
        other => panic!("期望确认不了的网络错误，得到 {other:?}"),
    }
    assert_eq!(
        stored(&tmp, MS_UUID).unwrap().cape,
        Some(cape_at(&server, "first"))
    );
}

/// 切换披风与一次正在进行的续期排同一把闸：续期落盘之前不发写请求，之后用续出来的令牌。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cape_switch_queues_behind_a_renewal_in_progress() {
    let oauth = MockServer::start().await;
    let server = MockServer::start().await;
    let skin = skin_at(&server, "skin", SkinModel::Wide);
    let cape = cape_at(&server, "cape");
    let (reply, mut renewal) = hold(rotated_token());
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(reply)
        .mount(&oauth)
        .await;
    mount_xbox_chain(&server, &skin).await;
    Mock::given(method("PUT"))
        .and(path(ACTIVE_CAPE))
        .respond_with(profile_with_capes(
            Some(&skin),
            &[("c1", &cape)],
            Some("c1"),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(endpoints(&oauth, &server));
    store_microsoft(&petalfall, true, Some(skin));

    let refreshing = {
        let petalfall = petalfall.clone();
        tokio::spawn(async move { petalfall.refresh_account(MS_UUID).await })
    };
    renewal.arrived().await;
    let switching = {
        let petalfall = petalfall.clone();
        tokio::spawn(async move { petalfall.set_cape(MS_UUID, Some("c1".into())).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        requests(&server, "PUT", ACTIVE_CAPE).await.is_empty(),
        "续期还没落盘，切换披风不该先发"
    );
    renewal.release();

    refreshing.await.unwrap().unwrap();
    let outcome = switching.await.unwrap().unwrap();
    assert_eq!(outcome.account.unwrap().cape, Some(cape));
    let puts = requests(&server, "PUT", ACTIVE_CAPE).await;
    assert_eq!(bearer(&puts[0]), "Bearer MC-NEW");
}

/// 列拥有的披风：令牌有效时直接读一次档案，全部列出；只读，不把档案里启用的那件写回账户。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owned_capes_are_read_from_the_profile_without_writing_back() {
    let server = MockServer::start().await;
    let first = cape_at(&server, "first");
    let second = cape_at(&server, "second");
    Mock::given(method("GET"))
        .and(path(PROFILE))
        .respond_with(profile_with_capes(
            None,
            &[("c1", &first), ("c2", &second)],
            Some("c1"),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = facade(&tmp, &server);
    store_microsoft(&petalfall, true, None);

    let capes = petalfall.list_owned_capes(MS_UUID).await.unwrap();
    assert_eq!(
        capes,
        [
            OwnedCape {
                id: "c1".into(),
                alias: Some("Cape c1".into()),
                url: first.url,
                active: true,
            },
            OwnedCape {
                id: "c2".into(),
                alias: Some("Cape c2".into()),
                url: second.url,
                active: false,
            },
        ]
    );
    assert_eq!(
        stored(&tmp, MS_UUID).unwrap().cape,
        None,
        "只读档案，不写回"
    );
    let reads = requests(&server, "GET", PROFILE).await;
    assert_eq!(bearer(&reads[0]), "Bearer MC-OLD");
    assert!(requests(&server, "POST", "/token").await.is_empty());
}

/// 令牌过期时先续期再列：读档案用续出来的令牌。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listing_capes_renews_an_expired_token_first() {
    let server = MockServer::start().await;
    mount_token_chain(&server, &skin_at(&server, "skin", SkinModel::Wide)).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = facade(&tmp, &server);
    store_microsoft(&petalfall, false, None);

    let capes = petalfall.list_owned_capes(MS_UUID).await.unwrap();
    assert!(capes.is_empty(), "{capes:?}");
    assert_eq!(requests(&server, "POST", "/token").await.len(), 1);
    let reads = requests(&server, "GET", PROFILE).await;
    assert_eq!(reads.len(), 2, "续期一次、列披风一次");
    assert!(reads.iter().all(|read| bearer(read) == "Bearer MC-NEW"));
}

/// 服务器的 uploadableTextures 不含 cape：上传披风报不允许，上传端点一个请求都没收到。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authlib_cape_upload_needs_the_server_to_allow_capes() {
    let server = MockServer::start().await;
    mount_validate(&server, true).await;
    Mock::given(method("GET"))
        .and(path(session_path()))
        .respond_with(session_profile("Hero", None, Some("skin")))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(cape_path()))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = facade(&tmp, &server);
    store_authlib(&petalfall, &server, None);

    let err = petalfall
        .upload_cape(HERO, Arc::new(cape_png(1)))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CoreError::Auth(AuthError::TextureUploadNotAllowed { texture: "cape" })
        ),
        "{err:?}"
    );
}

/// 外置上传披风：允许传披风才 PUT，204 之后读回会话档案，地址变了就写回。读回的地址没变：传的不是原来那张就带
/// stale、记录不动；传的就是原来那张，地址本该不变，算换上了。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authlib_cape_upload_writes_back_or_flags_an_unchanged_address() {
    let server = MockServer::start().await;
    let old = cape_at(&server, "old");
    let new = cape_at(&server, "new");
    mount_validate(&server, true).await;
    mount_profiles(
        &server,
        1,
        session_profile_with("Hero", None, Some(&old), Some("skin,cape")),
        session_profile_with("Hero", None, Some(&new), Some("skin,cape")),
    )
    .await;
    Mock::given(method("PUT"))
        .and(path(cape_path()))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = facade(&tmp, &server);
    store_authlib(&petalfall, &server, None);
    set_stored_cape(&petalfall, HERO, Some(old.clone()));

    let png = cape_png(2);
    let outcome = petalfall
        .upload_cape(HERO, Arc::new(png.clone()))
        .await
        .unwrap();
    assert!(!outcome.stale);
    assert_eq!(outcome.account.unwrap().cape, Some(new.clone()));
    assert_eq!(stored(&tmp, HERO).unwrap().cape, Some(new));
    let puts = requests(&server, "PUT", &cape_path()).await;
    assert_eq!(bearer(&puts[0]), "Bearer acc");
    assert!(puts[0].body.windows(png.len()).any(|window| window == png));

    server.reset().await;
    mount_validate(&server, true).await;
    serve_cape(&server, &old, cape_png(1)).await;
    Mock::given(method("GET"))
        .and(path(session_path()))
        .respond_with(session_profile_with(
            "Hero",
            None,
            Some(&old),
            Some("skin,cape"),
        ))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(cape_path()))
        .respond_with(ResponseTemplate::new(204))
        .expect(2)
        .mount(&server)
        .await;
    set_stored_cape(&petalfall, HERO, Some(old.clone()));

    let outcome = petalfall
        .upload_cape(HERO, Arc::new(cape_png(2)))
        .await
        .unwrap();
    assert!(outcome.stale);
    assert_eq!(stored(&tmp, HERO).unwrap().cape, Some(old.clone()));

    let outcome = petalfall
        .upload_cape(HERO, Arc::new(cape_png(1)))
        .await
        .unwrap();
    assert!(!outcome.stale);
    assert_eq!(stored(&tmp, HERO).unwrap().cape, Some(old));
}

/// 库里没记披风、服务器上其实穿着一件：上传另一张后站点档案还是那件旧的，要按服务器上的那件比出 stale，不能把
/// 旧披风当成新换上的写进记录；写请求超时时同样确认不了，报网络错误。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authlib_cape_upload_compares_with_the_cape_the_server_wears() {
    let server = MockServer::start().await;
    let worn = cape_at(&server, "worn");
    mount_validate(&server, true).await;
    serve_cape(&server, &worn, cape_png(1)).await;
    Mock::given(method("GET"))
        .and(path(session_path()))
        .respond_with(session_profile_with(
            "Hero",
            None,
            Some(&worn),
            Some("cape"),
        ))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(cape_path()))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = facade(&tmp, &server);
    store_authlib(&petalfall, &server, None);

    let outcome = petalfall
        .upload_cape(HERO, Arc::new(cape_png(2)))
        .await
        .unwrap();
    assert!(outcome.stale);
    assert_eq!(outcome.account.unwrap().cape, None);
    assert_eq!(stored(&tmp, HERO).unwrap().cape, None);

    server.reset().await;
    mount_validate(&server, true).await;
    serve_cape(&server, &worn, cape_png(1)).await;
    Mock::given(method("GET"))
        .and(path(session_path()))
        .respond_with(session_profile_with(
            "Hero",
            None,
            Some(&worn),
            Some("cape"),
        ))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(cape_path()))
        .respond_with(ResponseTemplate::new(204).set_delay(Duration::from_secs(2)))
        .expect(1)
        .mount(&server)
        .await;

    let outcome = petalfall
        .change_texture_within(
            HERO,
            TextureChange::Cape(CapeChange::Upload(Arc::new(cape_png(2)))),
            SHORT,
        )
        .await;
    match outcome {
        Err(CoreError::Auth(AuthError::Http { context, source })) => {
            assert_eq!(context, "更换披风：未能确认是否已更换，已重新读取档案");
            assert!(source.is_timeout(), "{source:?}");
        }
        other => panic!("期望确认不了的网络错误，得到 {other:?}"),
    }
    assert_eq!(stored(&tmp, HERO).unwrap().cape, None);
}

/// 上传披风等回音期间账户被删了：服务器上已经换上，结局里没有账户，也不报错；库里不会被写出一个复活的账户。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn account_removed_while_uploading_a_cape_is_not_brought_back() {
    let server = MockServer::start().await;
    let new = cape_at(&server, "new");
    mount_validate(&server, true).await;
    mount_profiles(
        &server,
        1,
        session_profile("Hero", None, Some("cape")),
        session_profile_with("Hero", None, Some(&new), Some("cape")),
    )
    .await;
    let (reply, mut gate) = hold(ResponseTemplate::new(204));
    Mock::given(method("PUT"))
        .and(path(cape_path()))
        .respond_with(reply)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = facade(&tmp, &server);
    store_authlib(&petalfall, &server, None);

    let uploading = {
        let petalfall = petalfall.clone();
        tokio::spawn(async move { petalfall.upload_cape(HERO, Arc::new(cape_png(1))).await })
    };
    gate.arrived().await;
    petalfall.remove_account(HERO).unwrap();
    gate.release();

    let outcome = uploading.await.unwrap().unwrap();
    assert_eq!(outcome.account, None);
    assert!(!outcome.stale);
    assert_eq!(stored(&tmp, HERO), None);
}

/// 外置清除披风：不看 uploadableTextures，DELETE 之后读回会话档案，没有披风了就写回；读回仍有披风时带 stale、
/// 记录不动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clearing_a_cape_reads_back_and_flags_a_cape_still_there() {
    let server = MockServer::start().await;
    let old = cape_at(&server, "old");
    mount_validate(&server, true).await;
    Mock::given(method("GET"))
        .and(path(session_path()))
        .respond_with(session_profile("Hero", None, None))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(cape_path()))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = facade(&tmp, &server);
    store_authlib(&petalfall, &server, None);
    set_stored_cape(&petalfall, HERO, Some(old.clone()));

    let outcome = petalfall.reset_cape(HERO).await.unwrap();
    assert!(!outcome.stale);
    assert_eq!(stored(&tmp, HERO).unwrap().cape, None);

    server.reset().await;
    mount_validate(&server, true).await;
    Mock::given(method("GET"))
        .and(path(session_path()))
        .respond_with(session_profile_with("Hero", None, Some(&old), None))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(cape_path()))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    set_stored_cape(&petalfall, HERO, Some(old.clone()));

    let outcome = petalfall.reset_cape(HERO).await.unwrap();
    assert!(outcome.stale);
    assert_eq!(stored(&tmp, HERO).unwrap().cape, Some(old));
}

/// 换披风撞上 429：冷却按账户算、与皮肤共用一格，冷却期内这个账户换皮肤也一个请求都不发。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rate_limited_cape_switch_cools_skin_uploads_down_too() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path(ACTIVE_CAPE))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "90"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(SKINS))
        .respond_with(profile_reply(None))
        .expect(0)
        .mount(&server)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = facade(&tmp, &server);
    store_microsoft(&petalfall, true, None);

    let err = petalfall
        .set_cape(MS_UUID, Some("c1".into()))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CoreError::Auth(AuthError::RateLimited {
                step: "更换披风",
                retry_after: Some(90)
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
            CoreError::Auth(AuthError::RateLimited { step: "更换皮肤", retry_after: Some(left) })
                if (89..=90).contains(&left)
        ),
        "{err:?}"
    );
}

/// 账户类型对不上的披风操作都报 UnsupportedAccount、一个请求都不发：正版没有上传、清除披风的接口，外置没有拥有的
/// 披风可列可选。离线、已失效账户照换皮肤的规矩拒。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cape_changes_that_do_not_fit_the_account_send_nothing() {
    let server = MockServer::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = facade(&tmp, &server);
    store_microsoft(&petalfall, true, None);
    store_authlib(&petalfall, &server, None);

    let mismatched = [
        petalfall
            .upload_cape(MS_UUID, Arc::new(cape_png(1)))
            .await
            .unwrap_err(),
        petalfall.reset_cape(MS_UUID).await.unwrap_err(),
        petalfall
            .set_cape(HERO, Some("c1".into()))
            .await
            .unwrap_err(),
        petalfall.set_cape(HERO, None).await.unwrap_err(),
        petalfall.list_owned_capes(HERO).await.unwrap_err(),
    ];
    for (err, uuid) in mismatched
        .into_iter()
        .zip([MS_UUID, MS_UUID, HERO, HERO, HERO])
    {
        assert!(
            matches!(
                &err,
                CoreError::SkinChangeRefused {
                    uuid: refused,
                    reason: SkinChangeRefusal::UnsupportedAccount,
                } if refused == uuid
            ),
            "{err:?}"
        );
    }

    let offline = petalfall.add_offline_account("Steve", None).unwrap();
    petalfall
        .update_credential_account(MS_UUID, |stored| stored.status = AccountStatus::Expired)
        .unwrap();
    for (uuid, reason) in [
        (offline.uuid.as_str(), SkinChangeRefusal::OfflineAccount),
        (MS_UUID, SkinChangeRefusal::Expired),
    ] {
        let refusals = [
            petalfall
                .set_cape(uuid, Some("c1".into()))
                .await
                .unwrap_err(),
            petalfall.list_owned_capes(uuid).await.unwrap_err(),
            petalfall
                .upload_cape(uuid, Arc::new(cape_png(1)))
                .await
                .unwrap_err(),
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
    assert!(server.received_requests().await.unwrap().is_empty());
}
