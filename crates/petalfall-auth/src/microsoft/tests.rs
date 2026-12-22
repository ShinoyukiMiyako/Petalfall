use super::*;
use petalfall_base::retry::RetryableError;
use serde_json::json;
use wiremock::matchers::{body_json, header, method, path};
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

fn auth_for(server: &MockServer) -> MicrosoftAuth {
    let client = petalfall_base::http::build_client().expect("构建客户端");
    let endpoints = MsaEndpoints {
        oauth_base: server.uri(),
        xbl_authenticate: format!("{}/xbl", server.uri()),
        xsts_authorize: format!("{}/xsts", server.uri()),
        minecraft_base: server.uri(),
    };
    MicrosoftAuth::new(client, "test-client-id")
        .with_endpoints(endpoints)
        .with_retry(no_retry())
}

fn device(expires_in: u64, interval: u64) -> DeviceCodeResponse {
    DeviceCodeResponse {
        device_code: "DEV-CODE".into(),
        user_code: "ABCD-1234".into(),
        verification_uri: "https://microsoft.com/link".into(),
        expires_in,
        interval,
        message: String::new(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn begin_device_code_parses_fields() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/devicecode"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "device_code": "DEV-CODE",
            "user_code": "WXYZ-9999",
            "verification_uri": "https://microsoft.com/link",
            "expires_in": 900,
            "interval": 5,
            "message": "去网页输入 WXYZ-9999"
        })))
        .mount(&server)
        .await;

    let dc = auth_for(&server).begin_device_code().await.unwrap();
    assert_eq!(dc.user_code, "WXYZ-9999");
    assert_eq!(dc.interval, 5);
    assert_eq!(dc.expires_in, 900);
    assert!(dc.message.contains("WXYZ-9999"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn poll_returns_token_after_pending() {
    let server = MockServer::start().await;
    // wiremock 按挂载顺序取第一个仍能匹配的 mock：限一次的 pending 先挂，成功响应后挂作兜底，
    // 于是第一次轮询得 pending、第二次得令牌。
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": "authorization_pending",
            "error_description": "等待用户授权"
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT",
            "refresh_token": "RT",
            "expires_in": 3600
        })))
        .mount(&server)
        .await;

    // interval=0：间隔按下限 1 s 计，pending 之后至少等满 1 s 才发第二次轮询，
    // 不会退化成紧循环。删掉下限，这里的耗时断言即挂。
    let started = Instant::now();
    let token = auth_for(&server)
        .poll_device_code(&device(900, 0))
        .await
        .unwrap();
    assert!(
        started.elapsed() >= MIN_POLL_INTERVAL,
        "两次轮询之间只隔了 {:?}",
        started.elapsed()
    );
    assert_eq!(token.access_token, "AT");
    assert_eq!(token.refresh_token, "RT");
    assert_eq!(token.expires_in, 3600);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_during_polling_returns_cancelled_promptly() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": "authorization_pending",
            "error_description": "等待用户授权"
        })))
        .mount(&server)
        .await;

    let token = CancellationToken::new();
    let auth = auth_for(&server).with_cancel(token.clone());
    let trigger = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        trigger.cancel();
    });

    // 间隔 5 s：若取消没有打断等待，至少要 5 s 才会返回。
    let interval = Duration::from_secs(5);
    let started = Instant::now();
    let err = auth
        .poll_device_code(&device(900, interval.as_secs()))
        .await
        .unwrap_err();
    assert!(matches!(err, AuthError::Cancelled), "得到 {err:?}");
    assert!(
        started.elapsed() < interval,
        "取消后过了 {:?} 才返回",
        started.elapsed()
    );

    // 已取消的令牌：后续任何一步都不再发请求。
    let before = server.received_requests().await.unwrap().len();
    let err = auth.begin_device_code().await.unwrap_err();
    assert!(matches!(err, AuthError::Cancelled));
    assert_eq!(server.received_requests().await.unwrap().len(), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn poll_maps_declined_and_expired() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": "authorization_declined",
            "error_description": "用户拒绝"
        })))
        .mount(&server)
        .await;
    let err = auth_for(&server)
        .poll_device_code(&device(900, 0))
        .await
        .unwrap_err();
    assert!(matches!(err, AuthError::AuthorizationDeclined));

    let server2 = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": "expired_token",
            "error_description": "设备码过期"
        })))
        .mount(&server2)
        .await;
    let err = auth_for(&server2)
        .poll_device_code(&device(900, 0))
        .await
        .unwrap_err();
    assert!(matches!(err, AuthError::DeviceCodeExpired));
}

/// 挂上 XBL/XSTS/login/profile 四段 mock；login 用 body_json 断言 identityToken 由
/// XSTS 的 uhs + token 正确拼装，从而验证整条链的字段传递。
async fn mount_full_chain(server: &MockServer, uhs: &str, xsts_token: &str) {
    Mock::given(method("POST"))
        .and(path("/xbl"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "Token": "xbl-token",
            "DisplayClaims": { "xui": [ { "uhs": uhs } ] }
        })))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/xsts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "Token": xsts_token,
            "DisplayClaims": { "xui": [ { "uhs": uhs } ] }
        })))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/authentication/login_with_xbox"))
        .and(body_json(json!({
            "identityToken": format!("XBL3.0 x={uhs};{xsts_token}")
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "MC-TOKEN",
            "expires_in": 86400
        })))
        .mount(server)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn complete_login_walks_full_chain() {
    let server = MockServer::start().await;
    mount_full_chain(&server, "theuserhash", "xsts-tok").await;
    Mock::given(method("GET"))
            .and(path("/minecraft/profile"))
            .and(header("authorization", "Bearer MC-TOKEN"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "0123456789abcdef0123456789abcdef",
                "name": "PetalfallPlayer",
                "skins": [
                    { "id": "old", "state": "INACTIVE", "url": "http://textures.minecraft.net/texture/old", "variant": "CLASSIC" },
                    { "id": "new", "state": "ACTIVE", "url": "http://textures.minecraft.net/texture/new", "variant": "SLIM" }
                ],
                "capes": [
                    { "id": "cape-vanilla", "state": "INACTIVE", "url": VANILLA_CAPE_URL, "alias": "Vanilla" },
                    { "id": "cape-migrator", "state": "ACTIVE", "url": MIGRATOR_CAPE_URL, "alias": "Migrator" }
                ]
            })))
            .mount(&server)
            .await;

    let msa = MsaToken {
        access_token: "msa-access".into(),
        refresh_token: "rotated-refresh".into(),
        expires_in: 3600,
    };
    let session = auth_for(&server).complete_login(&msa).await.unwrap();
    // 披风同样只取正穿着的那件。
    assert_eq!(
        session.cape,
        Some(CapeRef {
            url: MIGRATOR_CAPE_URL.into()
        })
    );
    assert_eq!(session.profile.id, "0123456789abcdef0123456789abcdef");
    assert_eq!(session.profile.name, "PetalfallPlayer");
    assert_eq!(session.minecraft_token, "MC-TOKEN");
    assert_eq!(session.refresh_token, "rotated-refresh");
    // 到期时间应落在未来（now + 86400 附近）。
    assert!(session.minecraft_expires_at >= now_unix() + 86000);
    // 只取启用中的那张皮肤，模型 SLIM 映射为细臂。
    assert_eq!(
        session.skin,
        Some(SkinRef {
            url: "http://textures.minecraft.net/texture/new".into(),
            model: SkinModel::Slim,
        })
    );
    // 这个 XSTS 响应没有 xid：xuid 如实为 None，而不是空串。
    assert_eq!(session.xuid, None);
}

#[test]
fn active_skin_maps_models_and_rejects_unknown_variants() {
    let skin = |state: &str, variant: Option<&str>| SkinBody {
        state: state.into(),
        url: format!("http://t/{state}"),
        variant: variant.map(Into::into),
    };
    assert_eq!(
        active_skin(&[skin("ACTIVE", Some("CLASSIC"))])
            .unwrap()
            .model,
        SkinModel::Wide
    );
    assert_eq!(
        active_skin(&[skin("ACTIVE", Some("slim"))]).unwrap().model,
        SkinModel::Slim
    );
    assert_eq!(active_skin(&[skin("INACTIVE", Some("SLIM"))]), None);
    assert_eq!(active_skin(&[skin("ACTIVE", Some("GIANT"))]), None);
    assert_eq!(active_skin(&[skin("ACTIVE", None)]), None);
    assert_eq!(active_skin(&[]), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn xsts_xid_is_carried_into_the_session() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/xbl"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "Token": "xbl-token",
            "DisplayClaims": { "xui": [ { "uhs": "uhs" } ] }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/xsts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "Token": "xsts-tok",
            "DisplayClaims": { "xui": [ { "uhs": "uhs", "xid": "2535400000000001" } ] }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/authentication/login_with_xbox"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "MC-TOKEN",
            "expires_in": 86400
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/minecraft/profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "0123456789abcdef0123456789abcdef",
            "name": "PetalfallPlayer"
        })))
        .mount(&server)
        .await;

    let msa = MsaToken {
        access_token: "a".into(),
        refresh_token: "r".into(),
        expires_in: 3600,
    };
    let session = auth_for(&server).complete_login(&msa).await.unwrap();
    assert_eq!(session.xuid.as_deref(), Some("2535400000000001"));
    // 档案没有 skins 字段：没有皮肤，不报错。
    assert_eq!(session.skin, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn xsts_error_codes_map_to_variants() {
    for (code, want_child) in [(2148916233_i64, false), (2148916238_i64, true)] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/xbl"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "Token": "xbl-token",
                "DisplayClaims": { "xui": [ { "uhs": "uhs" } ] }
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/xsts"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({
                "Identity": "0",
                "XErr": code,
                "Message": ""
            })))
            .mount(&server)
            .await;

        let msa = MsaToken {
            access_token: "a".into(),
            refresh_token: "r".into(),
            expires_in: 3600,
        };
        let err = auth_for(&server).complete_login(&msa).await.unwrap_err();
        if want_child {
            assert!(matches!(err, AuthError::XstsChildAccount));
        } else {
            assert!(matches!(err, AuthError::XstsNoXboxAccount));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_minecraft_profile_maps_to_not_found() {
    let server = MockServer::start().await;
    mount_full_chain(&server, "uhs", "xsts-tok").await;
    Mock::given(method("GET"))
        .and(path("/minecraft/profile"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "path": "/minecraft/profile",
            "error": "NOT_FOUND"
        })))
        .mount(&server)
        .await;

    let msa = MsaToken {
        access_token: "a".into(),
        refresh_token: "r".into(),
        expires_in: 3600,
    };
    let err = auth_for(&server).complete_login(&msa).await.unwrap_err();
    assert!(matches!(err, AuthError::MinecraftProfileNotFound));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_rotates_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "new-access",
            "refresh_token": "new-refresh",
            "expires_in": 3600
        })))
        .mount(&server)
        .await;

    let token = auth_for(&server).refresh("old-refresh").await.unwrap();
    assert_eq!(token.access_token, "new-access");
    assert_eq!(token.refresh_token, "new-refresh");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_invalid_grant_requires_relogin() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": "invalid_grant",
            "error_description": "refresh token 已失效"
        })))
        .mount(&server)
        .await;

    let err = auth_for(&server).refresh("dead-refresh").await.unwrap_err();
    // 需重登，而非网络失败：明确区分。
    assert!(matches!(err, AuthError::ReloginRequired));
    assert!(!err.is_retryable());
}

/// 令牌端点要求用户回到授权页（补一步验证、重新同意）时，refresh token 本身再也换不出令牌，
/// 补救办法与 invalid_grant 相同：只能重新登录。别的 OAuth 错误不是凭据失效，照旧原样上报。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_rejections_that_need_user_interaction_require_relogin() {
    for error in ["interaction_required", "consent_required"] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": error,
                "error_description": "AADSTS50076: 需要额外的验证"
            })))
            .mount(&server)
            .await;
        let err = auth_for(&server)
            .refresh("stale-refresh")
            .await
            .unwrap_err();
        assert!(
            matches!(err, AuthError::ReloginRequired),
            "{error} 应判为需重登，得到 {err:?}"
        );
    }

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": "invalid_scope",
            "error_description": "AADSTS70011"
        })))
        .mount(&server)
        .await;
    let err = auth_for(&server).refresh("r").await.unwrap_err();
    assert!(
        matches!(&err, AuthError::OAuth { error, .. } if error == "invalid_scope"),
        "得到 {err:?}"
    );
}

fn three_attempts() -> RetryPolicy {
    RetryPolicy {
        max_attempts: 3,
        initial_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(1),
        multiplier: 1.0,
        jitter: false,
    }
}

fn msa() -> MsaToken {
    MsaToken {
        access_token: "a".into(),
        refresh_token: "r".into(),
        expires_in: 3600,
    }
}

async fn hits(server: &MockServer, at: &str) -> usize {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == at)
        .count()
}

async fn mount_xbl_ok(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/xbl"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "Token": "xbl-token",
            "DisplayClaims": { "xui": [ { "uhs": "uhs" } ] }
        })))
        .mount(server)
        .await;
}

async fn mount_xsts_ok(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/xsts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "Token": "xsts-tok",
            "DisplayClaims": { "xui": [ { "uhs": "uhs" } ] }
        })))
        .mount(server)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn xsts_outage_is_retried_then_reported_as_service_unavailable() {
    let server = MockServer::start().await;
    mount_xbl_ok(&server).await;
    Mock::given(method("POST"))
        .and(path("/xsts"))
        .respond_with(ResponseTemplate::new(503).set_body_string("Service Unavailable"))
        .mount(&server)
        .await;

    let err = auth_for(&server)
        .with_retry(three_attempts())
        .complete_login(&msa())
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AuthError::ServiceUnavailable {
                step: "XSTS 授权",
                status: 503
            }
        ),
        "得到 {err:?}"
    );
    assert!(err.is_retryable());
    // 按退避把三次机会用满；不可重试的话这里只有 1 次。
    assert_eq!(hits(&server, "/xsts").await, 3);
    // XBL 第一次就成功，不应被连带重试。
    assert_eq!(hits(&server, "/xbl").await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_outage_html_page_is_service_unavailable_not_parse() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(
            ResponseTemplate::new(503)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_string("<html><body><h1>Service Unavailable</h1></body></html>"),
        )
        .mount(&server)
        .await;

    let err = auth_for(&server).refresh("old-refresh").await.unwrap_err();
    assert!(!matches!(err, AuthError::Parse { .. }), "得到 {err:?}");
    assert!(
        matches!(
            err,
            AuthError::ServiceUnavailable {
                step: "刷新令牌",
                status: 503
            }
        ),
        "得到 {err:?}"
    );
}

/// 令牌端点忙（`temporarily_unavailable`）是瞬时状况，微软给的处理办法是稍等后重试：
/// 刷新与设备码轮询都该按退避策略再来一次，而不是把一次服务端抖动报成登录失败。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn temporarily_unavailable_token_endpoint_is_retried() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(503).set_body_json(json!({
            "error": "temporarily_unavailable",
            "error_description": "AADSTS90033: 服务暂时不可用"
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT2", "expires_in": 3600
        })))
        .mount(&server)
        .await;
    let two_attempts = RetryPolicy {
        max_attempts: 2,
        ..no_retry()
    };

    let token = auth_for(&server)
        .with_retry(two_attempts.clone())
        .refresh("r")
        .await
        .unwrap();
    assert_eq!(token.refresh_token, "RT2");

    // 轮询途中撞上一次同样的抖动，登录照常完成。
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(503).set_body_json(json!({
            "error": "temporarily_unavailable",
            "error_description": "AADSTS90033"
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT3", "expires_in": 3600
        })))
        .mount(&server)
        .await;
    let token = auth_for(&server)
        .with_retry(two_attempts)
        .poll_device_code(&device(900, 1))
        .await
        .unwrap();
    assert_eq!(token.refresh_token, "RT3");
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

/// 503 在解析响应体之前就判成了服务故障；令牌端点用 4xx 回 `temporarily_unavailable` 时认的是错误名，
/// 同样要按退避再来一次，不能落成一次性的 OAuth 失败。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn busy_token_endpoint_below_5xx_is_retried_by_its_error_name() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": "temporarily_unavailable",
            "error_description": "AADSTS90033"
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT2", "expires_in": 3600
        })))
        .mount(&server)
        .await;

    let token = auth_for(&server)
        .with_retry(three_attempts())
        .refresh("r")
        .await
        .unwrap();
    assert_eq!(token.refresh_token, "RT2");
    assert_eq!(hits(&server, "/token").await, 2);
}

/// 退避用完还在忙就是服务故障：启动续期靠这个错误落成 account_service_down，失败卡才给得出
/// 「以离线方式进单人」；落成 OAuth 的话账户失败记录里没有它，只剩一句原文。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn token_endpoint_that_stays_busy_is_a_service_outage() {
    let server = MockServer::start().await;
    let busy = ResponseTemplate::new(400).set_body_json(json!({
        "error": "temporarily_unavailable",
        "error_description": "AADSTS90033"
    }));
    for endpoint in ["/token", "/devicecode"] {
        Mock::given(method("POST"))
            .and(path(endpoint))
            .respond_with(busy.clone())
            .mount(&server)
            .await;
    }
    let auth = auth_for(&server).with_retry(three_attempts());

    let refresh = auth.refresh("r").await.unwrap_err();
    assert!(
        matches!(
            refresh,
            AuthError::ServiceUnavailable {
                step: "刷新令牌",
                status: 400
            }
        ),
        "得到 {refresh:?}"
    );
    assert_eq!(hits(&server, "/token").await, 3);

    let poll = auth.poll_device_code(&device(900, 1)).await.unwrap_err();
    assert!(
        matches!(
            poll,
            AuthError::ServiceUnavailable {
                step: "轮询设备码令牌",
                status: 400
            }
        ),
        "得到 {poll:?}"
    );

    let begin = auth.begin_device_code().await.unwrap_err();
    assert!(
        matches!(
            begin,
            AuthError::ServiceUnavailable {
                step: "请求设备码",
                status: 400
            }
        ),
        "得到 {begin:?}"
    );
    assert_eq!(hits(&server, "/devicecode").await, 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_code_outage_is_service_unavailable() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/devicecode"))
        .respond_with(
            ResponseTemplate::new(502)
                .insert_header("content-type", "text/html")
                .set_body_string("<html>Bad Gateway</html>"),
        )
        .mount(&server)
        .await;

    let err = auth_for(&server).begin_device_code().await.unwrap_err();
    assert!(
        matches!(
            err,
            AuthError::ServiceUnavailable {
                step: "请求设备码",
                status: 502
            }
        ),
        "得到 {err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn polling_outage_is_retried_then_reported_not_waited_out() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(
            ResponseTemplate::new(503)
                .insert_header("content-type", "application/json")
                .set_body_json(json!({
                    "error": "temporarily_unavailable",
                    "error_description": "AADSTS90033"
                })),
        )
        .mount(&server)
        .await;

    let err = auth_for(&server)
        .with_retry(three_attempts())
        .poll_device_code(&device(900, 0))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AuthError::ServiceUnavailable {
                step: "轮询设备码令牌",
                status: 503
            }
        ),
        "得到 {err:?}"
    );
    assert_eq!(hits(&server, "/token").await, 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn xbl_status_boundaries_split_outage_from_rejection() {
    // 499 与 403 是客户端一侧的拒绝，重试无益，仍按协议错误报；500 与 599 是服务端故障。
    for status in [403_u16, 499, 500, 599] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/xbl"))
            .respond_with(ResponseTemplate::new(status).set_body_string("{}"))
            .mount(&server)
            .await;

        let err = auth_for(&server)
            .with_retry(three_attempts())
            .complete_login(&msa())
            .await
            .unwrap_err();
        let attempts = hits(&server, "/xbl").await;
        if status >= 500 {
            assert!(
                matches!(err, AuthError::ServiceUnavailable { step: "XBL 认证", status: s } if s == status),
                "HTTP {status} 得到 {err:?}"
            );
            assert_eq!(attempts, 3, "HTTP {status}");
        } else {
            assert!(
                matches!(&err, AuthError::Response { context: "XBL 认证", detail } if detail.contains(&status.to_string())),
                "HTTP {status} 得到 {err:?}"
            );
            assert_eq!(attempts, 1, "HTTP {status}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn profile_throttling_is_service_unavailable_but_neighbours_are_not() {
    for (status, want_outage) in [(429_u16, true), (428, false), (430, false)] {
        let server = MockServer::start().await;
        mount_full_chain(&server, "uhs", "xsts-tok").await;
        Mock::given(method("GET"))
            .and(path("/minecraft/profile"))
            .respond_with(ResponseTemplate::new(status).set_body_string("Too Many Requests"))
            .mount(&server)
            .await;

        let err = auth_for(&server).complete_login(&msa()).await.unwrap_err();
        if want_outage {
            assert!(
                matches!(
                    err,
                    AuthError::ServiceUnavailable {
                        step: "获取游戏档案",
                        status: 429
                    }
                ),
                "HTTP {status} 得到 {err:?}"
            );
        } else {
            assert!(
                matches!(
                    err,
                    AuthError::Response {
                        context: "获取游戏档案",
                        ..
                    }
                ),
                "HTTP {status} 得到 {err:?}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn minecraft_login_server_error_is_service_unavailable() {
    let server = MockServer::start().await;
    mount_xbl_ok(&server).await;
    mount_xsts_ok(&server).await;
    Mock::given(method("POST"))
        .and(path("/authentication/login_with_xbox"))
        .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
        .mount(&server)
        .await;

    let err = auth_for(&server).complete_login(&msa()).await.unwrap_err();
    assert!(
        matches!(
            err,
            AuthError::ServiceUnavailable {
                step: "Minecraft 登录",
                status: 500
            }
        ),
        "得到 {err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_grant_and_missing_profile_keep_their_meaning() {
    // 服务端故障判定不能吞掉这两个确定性结论。
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": "invalid_grant",
            "error_description": "AADSTS70000"
        })))
        .mount(&server)
        .await;
    let err = auth_for(&server)
        .with_retry(three_attempts())
        .refresh("dead")
        .await
        .unwrap_err();
    assert!(matches!(err, AuthError::ReloginRequired), "得到 {err:?}");
    assert_eq!(hits(&server, "/token").await, 1);

    let server = MockServer::start().await;
    mount_full_chain(&server, "uhs", "xsts-tok").await;
    Mock::given(method("GET"))
        .and(path("/minecraft/profile"))
        .respond_with(ResponseTemplate::new(404).set_body_string("<html>Not Found</html>"))
        .mount(&server)
        .await;
    let err = auth_for(&server).complete_login(&msa()).await.unwrap_err();
    assert!(
        matches!(err, AuthError::MinecraftProfileNotFound),
        "得到 {err:?}"
    );
}

/// 挂上 XBL/XSTS 成功，login_with_xbox 按给定状态与响应体回应。
async fn mount_login_rejection(server: &MockServer, status: u16, body: &str) {
    mount_xbl_ok(server).await;
    mount_xsts_ok(server).await;
    Mock::given(method("POST"))
        .and(path("/authentication/login_with_xbox"))
        .respond_with(ResponseTemplate::new(status).set_body_string(body.to_owned()))
        .mount(server)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_app_registration_is_app_not_approved_and_not_retried() {
    let server = MockServer::start().await;
    mount_login_rejection(
            &server,
            403,
            r#"{"path":"/authentication/login_with_xbox","errorMessage":"Invalid app registration, see https://aka.ms/AppRegInfo for more information"}"#,
        )
        .await;

    let err = auth_for(&server)
        .with_retry(three_attempts())
        .complete_login(&msa())
        .await
        .unwrap_err();
    assert!(matches!(err, AuthError::AppNotApproved), "得到 {err:?}");
    assert!(!err.is_retryable());
    assert_eq!(hits(&server, "/authentication/login_with_xbox").await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_app_registration_is_matched_case_insensitively_in_plain_text() {
    let server = MockServer::start().await;
    mount_login_rejection(&server, 403, "Forbidden: INVALID APP REGISTRATION").await;

    let err = auth_for(&server).complete_login(&msa()).await.unwrap_err();
    assert!(matches!(err, AuthError::AppNotApproved), "得到 {err:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_login_rejections_stay_response_errors() {
    // 403 但不是应用审批问题；400 带同样字样也不算，只有 403 才是这个拒绝。
    for (status, body) in [
        (
            403_u16,
            r#"{"path":"/authentication/login_with_xbox","errorMessage":"Forbidden"}"#,
        ),
        (400, "Invalid app registration"),
    ] {
        let server = MockServer::start().await;
        mount_login_rejection(&server, status, body).await;

        let err = auth_for(&server)
            .with_retry(three_attempts())
            .complete_login(&msa())
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AuthError::Response { context: "Minecraft 登录", detail } if detail.contains(&status.to_string())),
            "HTTP {status} 得到 {err:?}"
        );
        assert_eq!(hits(&server, "/authentication/login_with_xbox").await, 1);
    }
}

#[test]
fn xerr_table_covers_all_six_codes() {
    assert!(matches!(map_xerr(2148916227), AuthError::XstsBanned));
    assert!(matches!(map_xerr(2148916233), AuthError::XstsNoXboxAccount));
    assert!(matches!(
        map_xerr(2148916235),
        AuthError::XstsRegionUnavailable
    ));
    assert!(matches!(
        map_xerr(2148916236),
        AuthError::XstsAdultVerificationRequired(2148916236)
    ));
    assert!(matches!(
        map_xerr(2148916237),
        AuthError::XstsAdultVerificationRequired(2148916237)
    ));
    assert!(matches!(map_xerr(2148916238), AuthError::XstsChildAccount));
    assert!(matches!(map_xerr(1), AuthError::XstsUnknown(1)));
}

/// 收下当前线程上打出的日志（不带颜色）。用例跑在单线程运行时上，令牌链的日志都出在这条线程。
#[derive(Clone, Default)]
struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Captured {
    fn install(&self) -> tracing::subscriber::DefaultGuard {
        // 登记在册的订阅器只有一个时，tracing-core 给头一回碰到的调用点定兴趣，用的是碰到它的那条线程自己的订阅器，
        // 结果全局缓存。并行的别的用例没装订阅器，先碰到令牌链的日志调用点，就把它缓存成「不感兴趣」，这里装的
        // 订阅器就收不到那一行。另外常备一个空订阅器，让登记在册的总不止一个，兴趣按所有订阅器合起来算。
        static SECOND: std::sync::OnceLock<tracing::Dispatch> = std::sync::OnceLock::new();
        SECOND.get_or_init(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new()));
        let writer = self.clone();
        tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_ansi(false)
                .with_max_level(tracing::Level::INFO)
                .with_writer(move || writer.clone())
                .finish(),
        )
    }

    fn lines_with(&self, needle: &str) -> Vec<String> {
        String::from_utf8(self.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .filter(|line| line.contains(needle))
            .map(str::to_owned)
            .collect()
    }

    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

const RETRYING: &str = "令牌链这一步失败，退避后重试";
const STEP_DONE: &str = "令牌链这一步完成";
const STEP_FAILED: &str = "令牌链这一步失败";

#[tokio::test]
async fn chain_steps_log_their_duration_and_warn_before_each_retry() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "SECRET-MSA-ACCESS",
            "refresh_token": "SECRET-ROTATED-REFRESH",
            "expires_in": 3600
        })))
        .mount(&server)
        .await;
    // XBL 第一次回 503，第二次才放行。
    Mock::given(method("POST"))
        .and(path("/xbl"))
        .respond_with(ResponseTemplate::new(503).set_body_string("Service Unavailable"))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/xbl"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "Token": "SECRET-XBL-TOKEN",
            "DisplayClaims": { "xui": [ { "uhs": "uhs" } ] }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/xsts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "Token": "SECRET-XSTS-TOKEN",
            "DisplayClaims": { "xui": [ { "uhs": "uhs" } ] }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/authentication/login_with_xbox"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "SECRET-MC-TOKEN",
            "expires_in": 86400
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/minecraft/profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "0123456789abcdef0123456789abcdef",
            "name": "PetalfallPlayer"
        })))
        .mount(&server)
        .await;
    let auth = auth_for(&server).with_retry(three_attempts());
    let captured = Captured::default();
    let _guard = captured.install();

    let msa = auth.refresh("SECRET-OLD-REFRESH").await.unwrap();
    auth.complete_login(&msa).await.unwrap();

    // 重试前的 warn 只有 XBL 那一次，写明是第几次、最多几次。
    let retries = captured.lines_with(RETRYING);
    assert_eq!(retries.len(), 1, "{retries:?}");
    assert!(retries[0].contains("WARN"), "{}", retries[0]);
    // 认的是 step 字段本身：错误原文里也带着步骤名，只查子串的话删掉 step 字段照样过。
    assert!(retries[0].contains(r#"step="XBL 认证""#), "{}", retries[0]);
    assert!(retries[0].contains("attempt=1"), "{}", retries[0]);
    assert!(retries[0].contains("max=3"), "{}", retries[0]);
    assert!(retries[0].contains("HTTP 503"), "{}", retries[0]);

    // 五步各有一行完成记录，带用时；XBL 那一步试了两次。
    let done = captured.lines_with(STEP_DONE);
    assert_eq!(done.len(), 5, "{done:?}");
    for (line, step) in done.iter().zip([
        "刷新令牌",
        "XBL 认证",
        "XSTS 授权",
        "Minecraft 登录",
        "获取游戏档案",
    ]) {
        assert!(line.contains("INFO"), "{line}");
        assert!(line.contains(&format!("step=\"{step}\"")), "{line}");
        assert!(line.contains("elapsed_ms="), "{line}");
        let attempts = if step == "XBL 认证" { 2 } else { 1 };
        assert!(line.contains(&format!("attempts={attempts}")), "{line}");
    }
    assert!(!captured.text().contains("SECRET-"), "日志里不该出现令牌");
}

#[tokio::test]
async fn step_that_cannot_be_retried_logs_one_failure_and_no_retry() {
    let server = MockServer::start().await;
    mount_xbl_ok(&server).await;
    Mock::given(method("POST"))
        .and(path("/xsts"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "Identity": "0",
            "XErr": 2148916233u64,
            "Message": ""
        })))
        .mount(&server)
        .await;
    let auth = auth_for(&server).with_retry(three_attempts());
    let captured = Captured::default();
    let _guard = captured.install();

    let err = auth.complete_login(&msa()).await.unwrap_err();
    assert!(matches!(err, AuthError::XstsNoXboxAccount), "{err:?}");
    assert_eq!(hits(&server, "/xsts").await, 1);
    assert!(captured.lines_with(RETRYING).is_empty());
    let failed: Vec<String> = captured
        .lines_with(STEP_FAILED)
        .into_iter()
        .filter(|line| !line.contains(RETRYING))
        .collect();
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(failed[0].contains("WARN"), "{}", failed[0]);
    assert!(failed[0].contains(r#"step="XSTS 授权""#), "{}", failed[0]);
    assert!(failed[0].contains("attempts=1"), "{}", failed[0]);
    assert_eq!(captured.lines_with(STEP_DONE).len(), 1, "XBL 那一步走完了");
}

// --- 换皮肤的写接口 ---

/// 测试用的图片字节：带 CR LF 与零字节，切段或转码出错时逐字节比对会露出来。
const SKIN_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\r\n\r\nskin-pixels\0\xff";
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const NEW_SKIN_URL: &str = "http://textures.minecraft.net/texture/new";

fn profile_reply(skins: serde_json::Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "0123456789abcdef0123456789abcdef",
        "name": "PetalfallPlayer",
        "skins": skins,
        "capes": []
    }))
}

/// multipart 的一段：头部原文与正文字节。
struct FormPart {
    headers: String,
    body: Vec<u8>,
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// 按 Content-Type 里的 boundary 把请求体切成段。只认规整的写法：首行是分隔行，每段头部与正文隔一个空行，
/// 段与段之间是 CR LF 加分隔行，最后一个分隔行带 `--` 收尾。
fn form_parts(request: &wiremock::Request) -> Vec<FormPart> {
    let content_type = request
        .headers
        .get("content-type")
        .expect("请求带 Content-Type")
        .to_str()
        .unwrap();
    let boundary = content_type
        .strip_prefix("multipart/form-data; boundary=")
        .unwrap_or_else(|| panic!("不是 multipart 请求：{content_type}"));
    let delimiter = format!("\r\n--{boundary}");
    let mut rest = request
        .body
        .strip_prefix(format!("--{boundary}\r\n").as_bytes())
        .expect("请求体以分隔行开头");
    let mut parts = Vec::new();
    loop {
        let end = find(rest, delimiter.as_bytes()).expect("每段之后都有分隔行");
        let segment = &rest[..end];
        let gap = find(segment, b"\r\n\r\n").expect("头部与正文之间有空行");
        parts.push(FormPart {
            headers: String::from_utf8(segment[..gap].to_vec()).unwrap(),
            body: segment[gap + 4..].to_vec(),
        });
        rest = &rest[end + delimiter.len()..];
        if rest == b"--\r\n" {
            return parts;
        }
        rest = rest.strip_prefix(b"\r\n").expect("分隔行之后换行");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upload_skin_posts_variant_and_png_as_two_form_parts() {
    for (model, variant) in [(SkinModel::Wide, "classic"), (SkinModel::Slim, "slim")] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/minecraft/profile/skins"))
            .and(header("authorization", "Bearer MC-TOKEN"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        let reply = auth_for(&server)
            .upload_skin("MC-TOKEN", SKIN_PNG.to_vec(), model, WRITE_TIMEOUT)
            .await
            .unwrap();
        // 空正文：服务器收下了，但此刻的皮肤要读回才知道。
        assert_eq!(reply, WriteReply::Accepted);

        let requests = server.received_requests().await.unwrap();
        let parts = form_parts(&requests[0]);
        assert_eq!(parts.len(), 2, "只该有 variant 与 file 两段");
        assert_eq!(
            parts[0].headers,
            r#"Content-Disposition: form-data; name="variant""#
        );
        assert_eq!(parts[0].body, variant.as_bytes());
        assert_eq!(
            parts[1].headers,
            "Content-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\n\
                 Content-Type: image/png"
        );
        assert_eq!(parts[1].body, SKIN_PNG, "文件段要与传入的字节逐字节相同");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upload_skin_takes_the_active_skin_from_a_profile_reply() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
            .and(path("/minecraft/profile/skins"))
            .respond_with(profile_reply(json!([
                { "id": "old", "state": "INACTIVE", "url": "http://textures.minecraft.net/texture/old", "variant": "CLASSIC" },
                { "id": "new", "state": "ACTIVE", "url": NEW_SKIN_URL, "variant": "SLIM" }
            ])))
            .expect(1)
            .mount(&server)
            .await;

    let reply = auth_for(&server)
        .upload_skin(
            "MC-TOKEN",
            SKIN_PNG.to_vec(),
            SkinModel::Slim,
            WRITE_TIMEOUT,
        )
        .await
        .unwrap();
    match reply {
        WriteReply::Profile(profile) => assert_eq!(
            profile.textures.skin,
            Some(SkinRef {
                url: NEW_SKIN_URL.into(),
                model: SkinModel::Slim,
            })
        ),
        other => panic!("期望回包是档案，得到 {other:?}"),
    }
    assert_eq!(
        hits(&server, "/minecraft/profile").await,
        0,
        "回包已是档案，不读回"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upload_skin_treats_a_reply_that_is_not_a_profile_as_accepted() {
    let reply = upload_once(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
        .await
        .unwrap();
    assert_eq!(reply, WriteReply::Accepted);
}

/// 上传端点回 `response`，只许收到一次请求，返回 upload_skin 的结果。客户端带着会重试的策略：
/// 写请求若误走了重试，`expect(1)` 在服务器释放时就挂。
async fn upload_once(response: ResponseTemplate) -> Result<WriteReply> {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/minecraft/profile/skins"))
        .respond_with(response)
        .expect(1)
        .mount(&server)
        .await;
    auth_for(&server)
        .with_retry(three_attempts())
        .upload_skin(
            "MC-TOKEN",
            SKIN_PNG.to_vec(),
            SkinModel::Wide,
            WRITE_TIMEOUT,
        )
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upload_skin_rate_limit_is_reported_once_with_retry_after() {
    let err = upload_once(ResponseTemplate::new(429).insert_header("Retry-After", "90"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AuthError::RateLimited {
                step: "更换皮肤",
                retry_after: Some(90)
            }
        ),
        "{err:?}"
    );
    assert!(!err.is_retryable());

    let err = upload_once(ResponseTemplate::new(429)).await.unwrap_err();
    assert!(
        matches!(
            err,
            AuthError::RateLimited {
                retry_after: None,
                ..
            }
        ),
        "{err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upload_skin_server_error_is_not_retried() {
    for status in [500u16, 503] {
        let err = upload_once(ResponseTemplate::new(status).set_body_string("<html>down</html>"))
            .await
            .unwrap_err();
        match err {
            AuthError::ServiceUnavailable { step, status: got } => {
                assert_eq!(step, "更换皮肤");
                assert_eq!(got, status);
            }
            other => panic!("HTTP {status} 期望 ServiceUnavailable，得到 {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upload_skin_unauthorized_is_handed_back_to_the_caller() {
    let reply = upload_once(ResponseTemplate::new(401)).await.unwrap();
    assert_eq!(reply, WriteReply::Unauthorized);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upload_skin_maps_invalid_app_registration_to_app_not_approved() {
    let err = upload_once(ResponseTemplate::new(403).set_body_json(json!({
            "path": "/minecraft/profile/skins",
            "errorMessage": "Invalid app registration, see https://aka.ms/AppRegInfo for more information"
        })))
        .await
        .unwrap_err();
    assert!(matches!(err, AuthError::AppNotApproved), "{err:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upload_skin_rejection_carries_the_server_message() {
    let err = upload_once(ResponseTemplate::new(400).set_body_json(json!({
        "path": "/minecraft/profile/skins",
        "error": "IllegalArgumentException",
        "errorMessage": "Could not validate image data."
    })))
    .await
    .unwrap_err();
    match &err {
        AuthError::TextureRejected {
            status,
            error,
            message,
        } => {
            assert_eq!(*status, 400);
            assert_eq!(error.as_deref(), Some("IllegalArgumentException"));
            assert_eq!(message, "Could not validate image data.");
        }
        other => panic!("期望 TextureRejected，得到 {other:?}"),
    }
    assert!(
        err.to_string().contains("Could not validate image data."),
        "{err}"
    );

    // 只有 error 一项时，原文取它。
    let err = upload_once(ResponseTemplate::new(400).set_body_json(json!({
        "error": "Bad image"
    })))
    .await
    .unwrap_err();
    match err {
        AuthError::TextureRejected { error, message, .. } => {
            assert_eq!(error.as_deref(), Some("Bad image"));
            assert_eq!(message, "Bad image");
        }
        other => panic!("期望 TextureRejected，得到 {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upload_skin_other_failures_report_the_status_code() {
    let err = upload_once(ResponseTemplate::new(404)).await.unwrap_err();
    match err {
        AuthError::Response { context, detail } => {
            assert_eq!(context, "更换皮肤");
            assert!(detail.contains("404"), "{detail}");
        }
        other => panic!("期望 Response，得到 {other:?}"),
    }

    // 403 但不是未获批准、正文也没有错误字段：同样只报状态码。
    let err = upload_once(ResponseTemplate::new(403).set_body_string("Forbidden"))
        .await
        .unwrap_err();
    match err {
        AuthError::Response { detail, .. } => assert!(detail.contains("403"), "{detail}"),
        other => panic!("期望 Response，得到 {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upload_skin_gives_up_at_the_timeout_without_retrying() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/minecraft/profile/skins"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)))
        .expect(1)
        .mount(&server)
        .await;

    let started = Instant::now();
    let err = auth_for(&server)
        .with_retry(three_attempts())
        .upload_skin(
            "MC-TOKEN",
            SKIN_PNG.to_vec(),
            SkinModel::Wide,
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reset_skin_deletes_the_active_skin_once() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/minecraft/profile/skins/active"))
        .and(header("authorization", "Bearer MC-TOKEN"))
        .respond_with(profile_reply(json!([])))
        .expect(1)
        .mount(&server)
        .await;

    let reply = auth_for(&server)
        .with_retry(three_attempts())
        .reset_skin("MC-TOKEN", WRITE_TIMEOUT)
        .await
        .unwrap();
    match reply {
        WriteReply::Profile(profile) => assert_eq!(profile.textures.skin, None),
        other => panic!("期望回包是档案，得到 {other:?}"),
    }
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "只发一次 DELETE，不读回");
    assert!(requests[0].body.is_empty(), "恢复默认不带请求体");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reset_skin_names_its_own_step_in_errors() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/minecraft/profile/skins/active"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "30"))
        .expect(1)
        .mount(&server)
        .await;

    let err = auth_for(&server)
        .with_retry(three_attempts())
        .reset_skin("MC-TOKEN", WRITE_TIMEOUT)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AuthError::RateLimited {
                step: "恢复默认皮肤",
                retry_after: Some(30)
            }
        ),
        "{err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fetch_minecraft_profile_without_a_profile_is_profile_not_found() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/minecraft/profile"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let err = auth_for(&server)
        .fetch_minecraft_profile("MC-TOKEN")
        .await
        .unwrap_err();
    assert!(
        matches!(err, AuthError::MinecraftProfileNotFound),
        "{err:?}"
    );
}

#[test]
fn skin_variant_and_active_skin_are_inverse() {
    let vectors = [(SkinModel::Wide, "classic"), (SkinModel::Slim, "slim")];
    for (model, variant) in vectors {
        assert_eq!(skin_variant(model), variant);
        let body = SkinBody {
            state: "ACTIVE".into(),
            url: NEW_SKIN_URL.into(),
            variant: Some(variant.into()),
        };
        assert_eq!(active_skin(&[body]).map(|skin| skin.model), Some(model));
    }
}

// --- 披风：档案解析、读档案与切换 ---

const CAPE_ID: &str = "cape-migrator";
const MIGRATOR_CAPE_URL: &str = "http://textures.minecraft.net/texture/migrator";
const VANILLA_CAPE_URL: &str = "http://textures.minecraft.net/texture/vanilla";

/// 档案 JSON 经 serde 解析再转成 [`MinecraftProfile`]：缺省字段的默认值一并受检。
fn parse_profile(body: serde_json::Value) -> MinecraftProfile {
    serde_json::from_value::<ProfileBody>(body)
        .expect("档案能解析")
        .into()
}

fn profile_json(capes: serde_json::Value) -> serde_json::Value {
    json!({
        "id": "0123456789abcdef0123456789abcdef",
        "name": "PetalfallPlayer",
        "skins": [],
        "capes": capes
    })
}

fn owned(id: &str, alias: Option<&str>, url: &str, active: bool) -> OwnedCape {
    OwnedCape {
        id: id.into(),
        alias: alias.map(Into::into),
        url: url.into(),
        active,
    }
}

#[test]
fn profile_wears_the_active_cape_and_lists_every_owned_one_in_order() {
    let profile = parse_profile(profile_json(json!([
        { "id": "cape-vanilla", "state": "INACTIVE", "url": VANILLA_CAPE_URL, "alias": "Vanilla" },
        { "id": CAPE_ID, "state": "ACTIVE", "url": MIGRATOR_CAPE_URL, "alias": "Migrator" }
    ])));
    assert_eq!(
        profile.textures.cape,
        Some(CapeRef {
            url: MIGRATOR_CAPE_URL.into()
        })
    );
    assert_eq!(
        profile.capes,
        [
            owned("cape-vanilla", Some("Vanilla"), VANILLA_CAPE_URL, false),
            owned(CAPE_ID, Some("Migrator"), MIGRATOR_CAPE_URL, true),
        ]
    );
}

#[test]
fn profile_without_an_active_cape_wears_none_but_still_lists_them() {
    let profile = parse_profile(profile_json(json!([
        { "id": "cape-vanilla", "state": "INACTIVE", "url": VANILLA_CAPE_URL, "alias": "Vanilla" },
        { "id": CAPE_ID, "state": "INACTIVE", "url": MIGRATOR_CAPE_URL, "alias": "Migrator" }
    ])));
    assert_eq!(profile.textures.cape, None);
    assert_eq!(
        profile.capes,
        [
            owned("cape-vanilla", Some("Vanilla"), VANILLA_CAPE_URL, false),
            owned(CAPE_ID, Some("Migrator"), MIGRATOR_CAPE_URL, false),
        ]
    );

    // 档案里没有 capes 一项：什么都没有，不是解析失败。
    let bare = parse_profile(json!({
        "id": "0123456789abcdef0123456789abcdef",
        "name": "PetalfallPlayer"
    }));
    assert_eq!(bare.textures, ProfileTextures::default());
    assert!(bare.capes.is_empty());
}

#[test]
fn owned_cape_without_an_alias_keeps_none() {
    let profile = parse_profile(profile_json(json!([
        { "id": CAPE_ID, "state": "ACTIVE", "url": MIGRATOR_CAPE_URL }
    ])));
    assert_eq!(
        profile.capes,
        [owned(CAPE_ID, None, MIGRATOR_CAPE_URL, true)]
    );
    assert_eq!(
        profile.textures.cape,
        Some(CapeRef {
            url: MIGRATOR_CAPE_URL.into()
        })
    );
}

#[test]
fn owned_cape_in_an_unknown_state_is_listed_as_not_worn_with_a_warning() {
    let captured = Captured::default();
    let _guard = captured.install();

    let profile = parse_profile(profile_json(json!([
        { "id": "cape-odd", "state": "EXPIRED", "url": VANILLA_CAPE_URL, "alias": "Odd" },
        { "id": CAPE_ID, "state": "INACTIVE", "url": MIGRATOR_CAPE_URL, "alias": "Migrator" }
    ])));
    assert_eq!(profile.textures.cape, None, "认不出的状态不当作正穿着");
    assert_eq!(
        profile.capes,
        [
            owned("cape-odd", Some("Odd"), VANILLA_CAPE_URL, false),
            owned(CAPE_ID, Some("Migrator"), MIGRATOR_CAPE_URL, false),
        ]
    );
    let warned = captured.lines_with("档案披风的状态无法识别");
    assert_eq!(warned.len(), 1, "只有认不出的那件记 warn：{warned:?}");
    assert!(warned[0].contains("WARN"), "{}", warned[0]);
    assert!(warned[0].contains("state=EXPIRED"), "{}", warned[0]);
    assert!(warned[0].contains("id=cape-odd"), "{}", warned[0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fetch_minecraft_profile_lists_owned_capes_with_the_chain_retry() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/minecraft/profile"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
            .and(path("/minecraft/profile"))
            .and(header("authorization", "Bearer MC-TOKEN"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "0123456789abcdef0123456789abcdef",
                "name": "PetalfallPlayer",
                "skins": [
                    { "id": "new", "state": "ACTIVE", "url": NEW_SKIN_URL, "variant": "CLASSIC" }
                ],
                "capes": [
                    { "id": "cape-vanilla", "state": "INACTIVE", "url": VANILLA_CAPE_URL, "alias": "Vanilla" },
                    { "id": CAPE_ID, "state": "ACTIVE", "url": MIGRATOR_CAPE_URL, "alias": "Migrator" }
                ]
            })))
            .mount(&server)
            .await;

    let profile = auth_for(&server)
        .with_retry(three_attempts())
        .fetch_minecraft_profile("MC-TOKEN")
        .await
        .unwrap();
    assert_eq!(
        profile,
        MinecraftProfile {
            profile: GameProfile {
                id: "0123456789abcdef0123456789abcdef".into(),
                name: "PetalfallPlayer".into(),
            },
            textures: ProfileTextures {
                skin: Some(SkinRef {
                    url: NEW_SKIN_URL.into(),
                    model: SkinModel::Wide,
                }),
                cape: Some(CapeRef {
                    url: MIGRATOR_CAPE_URL.into()
                }),
            },
            capes: vec![
                owned("cape-vanilla", Some("Vanilla"), VANILLA_CAPE_URL, false),
                owned(CAPE_ID, Some("Migrator"), MIGRATOR_CAPE_URL, true),
            ],
        }
    );
    assert_eq!(
        hits(&server, "/minecraft/profile").await,
        2,
        "只读请求照令牌链的策略重试"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn show_cape_puts_only_the_cape_id_once_and_reads_the_new_active_cape() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
            .and(path("/minecraft/profile/capes/active"))
            .and(header("authorization", "Bearer MC-TOKEN"))
            .respond_with(ResponseTemplate::new(200).set_body_json(profile_json(json!([
                { "id": "cape-vanilla", "state": "INACTIVE", "url": VANILLA_CAPE_URL, "alias": "Vanilla" },
                { "id": CAPE_ID, "state": "ACTIVE", "url": MIGRATOR_CAPE_URL, "alias": "Migrator" }
            ]))))
            .expect(1)
            .mount(&server)
            .await;

    let reply = auth_for(&server)
        .with_retry(three_attempts())
        .show_cape("MC-TOKEN", CAPE_ID, WRITE_TIMEOUT)
        .await
        .unwrap();
    match reply {
        WriteReply::Profile(profile) => {
            assert_eq!(
                profile.textures.cape,
                Some(CapeRef {
                    url: MIGRATOR_CAPE_URL.into()
                })
            );
            assert_eq!(profile.capes.len(), 2);
        }
        other => panic!("期望回包是档案，得到 {other:?}"),
    }

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "只发一次 PUT；回包已是档案，不读回");
    assert_eq!(
        requests[0]
            .headers
            .get("content-type")
            .map(|v| v.to_str().unwrap()),
        Some("application/json")
    );
    let sent: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("请求体是 JSON");
    assert_eq!(sent, json!({ "capeId": CAPE_ID }), "请求体只有 capeId 一项");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hide_cape_deletes_the_active_cape_once() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
            .and(path("/minecraft/profile/capes/active"))
            .and(header("authorization", "Bearer MC-TOKEN"))
            .respond_with(ResponseTemplate::new(200).set_body_json(profile_json(json!([
                { "id": CAPE_ID, "state": "INACTIVE", "url": MIGRATOR_CAPE_URL, "alias": "Migrator" }
            ]))))
            .expect(1)
            .mount(&server)
            .await;

    let reply = auth_for(&server)
        .with_retry(three_attempts())
        .hide_cape("MC-TOKEN", WRITE_TIMEOUT)
        .await
        .unwrap();
    match reply {
        WriteReply::Profile(profile) => {
            assert_eq!(profile.textures.cape, None);
            // 隐藏只是不穿，拥有的披风照旧列着。
            assert_eq!(
                profile.capes,
                [owned(CAPE_ID, Some("Migrator"), MIGRATOR_CAPE_URL, false)]
            );
        }
        other => panic!("期望回包是档案，得到 {other:?}"),
    }
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "只发一次 DELETE，不读回");
    assert!(requests[0].body.is_empty(), "隐藏披风不带请求体");
}

/// 披风端点回 `response`，只许收到一次请求，返回切换（`cape_id` 为 Some）或隐藏（None）的结果。
/// 客户端带着会重试的策略：写请求若误走了重试，`expect(1)` 在服务器释放时就挂。
async fn cape_write_once(cape_id: Option<&str>, response: ResponseTemplate) -> Result<WriteReply> {
    let server = MockServer::start().await;
    Mock::given(method(if cape_id.is_some() { "PUT" } else { "DELETE" }))
        .and(path("/minecraft/profile/capes/active"))
        .respond_with(response)
        .expect(1)
        .mount(&server)
        .await;
    let auth = auth_for(&server).with_retry(three_attempts());
    match cape_id {
        Some(id) => auth.show_cape("MC-TOKEN", id, WRITE_TIMEOUT).await,
        None => auth.hide_cape("MC-TOKEN", WRITE_TIMEOUT).await,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn show_cape_not_owned_is_rejected_with_the_server_message() {
    let err = cape_write_once(
        Some("cape-someone-else"),
        ResponseTemplate::new(400).set_body_json(json!({
            "path": "/minecraft/profile/capes/active",
            "error": "IllegalArgumentException",
            "errorMessage": "profile does not own cape"
        })),
    )
    .await
    .unwrap_err();
    match &err {
        AuthError::TextureRejected {
            status,
            error,
            message,
        } => {
            assert_eq!(*status, 400);
            assert_eq!(error.as_deref(), Some("IllegalArgumentException"));
            assert_eq!(message, "profile does not own cape");
        }
        other => panic!("期望 TextureRejected，得到 {other:?}"),
    }
    assert!(
        err.to_string().contains("profile does not own cape"),
        "{err}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cape_writes_report_rate_limits_once_under_their_own_step() {
    for (cape_id, expected_step) in [(Some(CAPE_ID), "更换披风"), (None, "隐藏披风")] {
        let err = cape_write_once(
            cape_id,
            ResponseTemplate::new(429).insert_header("Retry-After", "120"),
        )
        .await
        .unwrap_err();
        match err {
            AuthError::RateLimited { step, retry_after } => {
                assert_eq!(step, expected_step);
                assert_eq!(retry_after, Some(120));
            }
            other => panic!("期望 RateLimited，得到 {other:?}"),
        }
    }
}

/// 超时之后服务器换没换不得而知：认证层只报超时、不重发，读回档案判断生没生效由调用方做。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn show_cape_timeout_is_unconfirmed_and_not_retried() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/minecraft/profile/capes/active"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(profile_json(json!([])))
                .set_delay(Duration::from_secs(5)),
        )
        .expect(1)
        .mount(&server)
        .await;

    let started = Instant::now();
    let err = auth_for(&server)
        .with_retry(three_attempts())
        .show_cape("MC-TOKEN", CAPE_ID, Duration::from_millis(300))
        .await
        .unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(3), "时限没有生效");
    match err {
        AuthError::Http { context, source } => {
            assert_eq!(context, "更换披风");
            assert!(source.is_timeout(), "{source:?}");
        }
        other => panic!("期望 Http 超时，得到 {other:?}"),
    }
    assert_eq!(
        hits(&server, "/minecraft/profile").await,
        0,
        "认证层不自行读回"
    );
}
