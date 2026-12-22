use super::*;
use crate::error::CoreError;
use petalfall_auth::{AccountType, SkinModel};
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// 用同一个数据目录重开一个门面，等价于「关掉启动器再打开」。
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

fn msa_endpoints(server: &MockServer) -> petalfall_auth::MsaEndpoints {
    petalfall_auth::MsaEndpoints {
        oauth_base: server.uri(),
        xbl_authenticate: format!("{}/xbl", server.uri()),
        xsts_authorize: format!("{}/xsts", server.uri()),
        minecraft_base: server.uri(),
    }
}

const MS_UUID: &str = "0123456789abcdef0123456789abcdef";

/// 挂上设备码、令牌、XBL、XSTS、Minecraft 登录与档案的全链 mock。
async fn mount_full_login(server: &MockServer, refresh_status: u16) {
    Mock::given(method("POST"))
        .and(path("/devicecode"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "device_code": "DEV", "user_code": "WXYZ-9999",
            "verification_uri": "https://microsoft.com/link",
            "expires_in": 900, "interval": 1, "message": "输入 WXYZ-9999"
        })))
        .mount(server)
        .await;
    let token = if refresh_status == 200 {
        ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "rotated-refresh", "expires_in": 3600
        }))
    } else {
        ResponseTemplate::new(refresh_status).set_body_json(json!({
            "error": "invalid_grant", "error_description": "refresh token 已失效"
        }))
    };
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(token)
        .mount(server)
        .await;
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
            "access_token": "MC-TOKEN", "expires_in": 86400
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/minecraft/profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": MS_UUID, "name": "PetalPlayer",
            "skins": [ { "id": "s", "state": "ACTIVE",
                "url": "http://textures.minecraft.net/texture/abc", "variant": "SLIM" } ]
        })))
        .mount(server)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn microsoft_login_network_part_builds_a_verified_account() {
    let server = MockServer::start().await;
    mount_full_login(&server, 200).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));

    let mut shown = None;
    let before = unix_millis();
    let account = perform_microsoft_login(&petalfall.microsoft_auth().unwrap(), |dc| {
        shown = Some(dc.user_code.clone());
    })
    .await
    .unwrap();

    assert_eq!(shown.as_deref(), Some("WXYZ-9999"));
    assert_eq!(account.uuid, MS_UUID);
    assert_eq!(account.name, "PetalPlayer");
    assert_eq!(account.status, AccountStatus::Ok);
    assert!(account.last_verified_at.unwrap() >= before);
    assert_eq!(account.xuid.as_deref(), Some("2535"));
    assert_eq!(account.skin.as_ref().unwrap().model, SkinModel::Slim);
    match &account.credentials {
        AccountCredentials::Microsoft(c) => {
            assert_eq!(c.refresh_token, "rotated-refresh");
            assert_eq!(c.minecraft_token.as_deref(), Some("MC-TOKEN"));
        }
        other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
    }
    // 网络部分不碰账户库。
    assert!(!tmp.path().join(CREDENTIALS_FILE).exists());
}

#[test]
fn offline_account_creation_validates_and_yields_stable_uuid() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());

    // 合法用户名 -> 稳定离线 UUID（与原版一致）。
    let account = petalfall.create_offline_account("Steve", None).unwrap();
    assert_eq!(account.uuid, "5627dd98e6be3c21b8a8e92344183641");
    assert_eq!(account.account_type, AccountType::Offline);
    // 即用即弃：不落库。
    assert!(!tmp.path().join(OFFLINE_ACCOUNTS_FILE).exists());

    // 含非标准字符 -> 通过但发出告警事件。
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let _ = petalfall
        .create_offline_account("玩家一", Some(&tx))
        .unwrap();
    drop(tx);
    let mut warned = false;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, CoreEvent::Warning(_)) {
            warned = true;
        }
    }
    assert!(warned, "非标准字符用户名应发出告警事件");

    // 非法用户名（空）冒泡。
    assert!(matches!(
        petalfall.create_offline_account("", None),
        Err(CoreError::Auth(_))
    ));
}

#[test]
fn added_offline_accounts_survive_restart_with_selection() {
    let tmp = tempfile::tempdir().unwrap();
    {
        let petalfall = petalfall_at(tmp.path());
        petalfall.add_offline_account("Steve", None).unwrap();
        petalfall.add_offline_account("Alex", None).unwrap();
    }

    // 换一个门面实例重新读盘：账户与当前选中都必须还在（删掉 add 的落盘此断言即挂）。
    let restarted = petalfall_at(tmp.path());
    let names: Vec<_> = restarted
        .accounts()
        .unwrap()
        .into_iter()
        .map(|a| a.name)
        .collect();
    assert_eq!(names, ["Steve", "Alex"]);
    assert_eq!(restarted.current_account().unwrap().unwrap().name, "Alex");
    assert!(tmp.path().join(OFFLINE_ACCOUNTS_FILE).is_file());
}

#[test]
fn switching_and_removing_offline_accounts_moves_the_selection() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let steve = petalfall.add_offline_account("Steve", None).unwrap();
    let alex = petalfall.add_offline_account("Alex", None).unwrap();

    petalfall.set_current_account(&steve.uuid).unwrap();
    assert_eq!(
        petalfall_at(tmp.path())
            .current_account()
            .unwrap()
            .unwrap()
            .uuid,
        steve.uuid
    );

    // 删掉当前选中项 -> 回落到剩下的第一个，且这一回落也要落盘。
    petalfall.remove_account(&steve.uuid).unwrap();
    let restarted = petalfall_at(tmp.path());
    assert_eq!(
        restarted.current_account().unwrap().unwrap().uuid,
        alex.uuid
    );
    assert!(restarted.find_account(&steve.uuid).unwrap().is_none());

    // 删光之后不再有当前账户。
    restarted.remove_account(&alex.uuid).unwrap();
    assert!(restarted.current_account().unwrap().is_none());
    assert!(restarted.accounts().unwrap().is_empty());
}

#[test]
fn add_offline_account_validates_like_the_ephemeral_path() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());

    // 非法用户名冒泡，且一个字节都不落盘。
    assert!(matches!(
        petalfall.add_offline_account("bad\"name", None),
        Err(CoreError::Auth(AuthError::InvalidUsername(_)))
    ));
    assert!(!tmp.path().join(OFFLINE_ACCOUNTS_FILE).exists());

    // 含非标准字符：保存成功，同时经事件通道发出告警。
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let saved = petalfall.add_offline_account("玩家一", Some(&tx)).unwrap();
    drop(tx);
    assert_eq!(saved.name, "玩家一");
    assert!(matches!(rx.try_recv(), Ok(CoreEvent::Warning(_))));
    let found = petalfall_at(tmp.path())
        .find_account(&saved.uuid)
        .unwrap()
        .expect("已保存的离线账户应能按 uuid 查到");
    assert_eq!(found.added_at, saved.added_at);
}

#[test]
fn client_id_comes_from_config_then_the_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let unset = crate::config::PetalfallConfig {
        msa_client_id: None,
        ..crate::config::PetalfallConfig::default()
    };
    let bare = Petalfall::for_test(unset, tmp.path().to_path_buf(), tmp.path().to_path_buf());
    assert!(
        matches!(
            bare.msa_client_id(),
            Err(CoreError::Auth(AuthError::MsaClientIdMissing))
        ),
        "配置与兜底都没有时必须报缺失"
    );
    assert!(!bare.microsoft_login_available());

    let fallback_only = bare.with_msa_fallback_client_id("fallback-id");
    assert_eq!(fallback_only.msa_client_id().unwrap(), "fallback-id");
    assert!(fallback_only.microsoft_login_available());

    let both = petalfall_at(tmp.path()).with_msa_fallback_client_id("fallback-id");
    assert_eq!(both.msa_client_id().unwrap(), "test-client-id");

    // 兜底里环境变量排在内嵌值前面；空白的一层视同没给，取到的值去掉首尾空白再用
    assert_eq!(
        first_client_id([Some("runtime-id"), Some("build-id")]).as_deref(),
        Some("runtime-id")
    );
    assert_eq!(
        first_client_id([
            Some("  "),
            Some(""),
            Some(
                " build-id
"
            )
        ])
        .as_deref(),
        Some("build-id")
    );
    assert_eq!(first_client_id([None, Some(" ")]), None);
}

#[test]
fn pending_selection_debug_output_never_contains_tokens() {
    let pending = AuthlibPending {
        server: AuthServerInfo {
            api_root: "https://ls/api/yggdrasil/".into(),
            server_name: "LittleSkin".into(),
            host: "ls".into(),
        },
        access_token: "SECRET-ACCESS".into(),
        client_token: "SECRET-CLIENT".into(),
        profiles: vec![],
        username: "user@example.com".into(),
    };
    let text = format!("{pending:?}");
    assert!(text.contains("LittleSkin"));
    assert!(!text.contains("SECRET"));
}

/// 提前续期的判定：令牌在「此刻 + 提前量 + 60 秒余量」及以前到期才续，正好压线的也续；没有令牌、没有
/// 到期时刻的同样要续；已判定要重新登录的微软账户、外置与离线账户都不续。
#[test]
fn renew_ahead_boundary_is_the_window_plus_the_token_skew() {
    const NOW: u64 = 1_800_000_000;
    let microsoft = |token: Option<&str>, expires_at: Option<u64>| {
        Account::new(
            MS_UUID,
            "Hero",
            AccountCredentials::Microsoft(MicrosoftCredentials {
                refresh_token: "r".into(),
                minecraft_token: token.map(Into::into),
                minecraft_expires_at: expires_at,
            }),
        )
    };
    let edge = NOW + RENEW_AHEAD_WITHIN.as_secs() + 60;
    let expiring = |account: &Account| microsoft_expiring_at(account, NOW, RENEW_AHEAD_WITHIN);
    assert!(expiring(&microsoft(Some("mc"), Some(edge - 1))));
    assert!(expiring(&microsoft(Some("mc"), Some(edge))), "正好压线也续");
    assert!(
        !expiring(&microsoft(Some("mc"), Some(edge + 1))),
        "多一秒就不续"
    );
    assert!(
        expiring(&microsoft(None, Some(edge + 3600))),
        "没有令牌要续"
    );
    assert!(expiring(&microsoft(Some("mc"), None)), "没有到期时刻要续");
    let mut relogin = microsoft(Some("mc"), Some(1));
    relogin.status = AccountStatus::Expired;
    assert!(!expiring(&relogin));
    let authlib = Account::new(
        MS_UUID,
        "Hero",
        AccountCredentials::AuthlibInjector(YggdrasilCredentials {
            api_root: "https://skin.example/api/yggdrasil/".into(),
            access_token: "a".into(),
            client_token: "c".into(),
            username: None,
        }),
    );
    assert!(!expiring(&authlib));
    assert!(!expiring(&offline_account("Steve").unwrap()));
}

// ---- 以下涉及凭据库（DPAPI），只在 Windows 上跑 ----

#[cfg(windows)]
mod credential {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn microsoft_login_without_client_id_fails_before_any_request() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let config = crate::config::PetalfallConfig {
            msa_client_id: None,
            ..crate::config::PetalfallConfig::default()
        };
        let petalfall =
            Petalfall::for_test(config, tmp.path().to_path_buf(), tmp.path().to_path_buf())
                .with_msa_endpoints(msa_endpoints(&server));

        let mut shown = false;
        let err = petalfall
            .microsoft_login(|_| shown = true)
            .await
            .expect_err("没有 client_id 时登录必须失败");

        assert!(
            matches!(err, CoreError::Auth(AuthError::MsaClientIdMissing)),
            "得到 {err:?}"
        );
        assert!(!shown, "不该拿到设备码");
        let requests = server.received_requests().await.unwrap();
        assert!(requests.is_empty(), "不该发出请求：{requests:?}");
        assert!(petalfall.accounts().unwrap().is_empty());
    }

    /// 外置服务器：根地址给元数据，认证与刷新按参数返回。
    async fn mount_yggdrasil(server: &MockServer, authenticate: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "meta": { "serverName": "Petal Skin" },
                "skinDomains": ["127.0.0.1"]
            })))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/authserver/authenticate"))
            .respond_with(ResponseTemplate::new(200).set_body_json(authenticate))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/sessionserver/session/minecraft/profile/{HERO}"
            )))
            .respond_with(ResponseTemplate::new(204))
            .mount(server)
            .await;
    }

    const HERO: &str = "1111111111111111aaaaaaaaaaaaaaaa";
    const ALT: &str = "2222222222222222bbbbbbbbbbbbbbbb";
    const STILL_VALID: &str = "3333333333333333cccccccccccccccc";
    const PROFILE_DOWN: &str = "4444444444444444dddddddddddddddd";
    const ABANDONED_LAUNCH: &str = "5555555555555555eeeeeeeeeeeeeeee";
    const CANCELLED_REFRESH: &str = "6666666666666666ffffffffffffffff";
    const ROTATED_PROFILE_DOWN: &str = "7777777777777777aaaaaaaaaaaaaaaa";
    const SHARED_UUID: &str = "8888888888888888bbbbbbbbbbbbbbbb";

    fn logged_in(outcome: AuthlibLogin) -> Account {
        match outcome {
            AuthlibLogin::LoggedIn(account) => account,
            AuthlibLogin::SelectProfile(p) => panic!("期望直接登录，得到待选 {p:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn microsoft_login_persists_and_takes_over_from_offline_selection() {
        let server = MockServer::start().await;
        mount_full_login(&server, 200).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        let offline = petalfall.add_offline_account("Steve", None).unwrap();

        let account = petalfall.microsoft_login(|_| {}).await.unwrap();
        assert_eq!(account.uuid, MS_UUID);

        // 重开门面读盘：当前账户已换成刚登录的微软账户，离线号还在但不再被选中。
        // 把 store_login 里的 adopt_as_current 删掉，当前账户仍是 Steve，本断言即挂。
        let restarted = petalfall_at(tmp.path());
        let current = restarted.current_account().unwrap().unwrap();
        assert_eq!(current.uuid, MS_UUID);
        assert_eq!(current.account_type, AccountType::Microsoft);
        assert_eq!(current.skin.unwrap().model, SkinModel::Slim);
        let all: Vec<_> = restarted
            .accounts()
            .unwrap()
            .into_iter()
            .map(|a| a.uuid)
            .collect();
        assert_eq!(all, [MS_UUID.to_owned(), offline.uuid.clone()]);

        // 反向再切回离线号仍然成立。
        restarted.set_current_account(&offline.uuid).unwrap();
        assert_eq!(
            petalfall_at(tmp.path())
                .current_account()
                .unwrap()
                .unwrap()
                .uuid,
            offline.uuid
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn relogin_overwrites_record_but_keeps_added_at_and_clears_expired() {
        let server = MockServer::start().await;
        mount_full_login(&server, 200).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));

        let first = petalfall.microsoft_login(|_| {}).await.unwrap();
        petalfall
            .open_credentials()
            .unwrap()
            .update(MS_UUID, |a| {
                a.added_at = 1_000;
                a.status = AccountStatus::Expired;
            })
            .unwrap();

        let again = petalfall.microsoft_login(|_| {}).await.unwrap();
        assert_eq!(again.added_at, 1_000, "重新登录不该刷新加入时刻");
        assert_eq!(again.status, AccountStatus::Ok);
        assert!(again.last_verified_at.unwrap() >= first.last_verified_at.unwrap());
        assert_eq!(
            petalfall.accounts().unwrap().len(),
            1,
            "同 uuid 覆盖而不是新增"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelled_microsoft_login_writes_nothing() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/devicecode"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "device_code": "DEV", "user_code": "WXYZ-9999",
                "verification_uri": "https://microsoft.com/link",
                "expires_in": 900, "interval": 1
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": "authorization_pending", "error_description": "waiting"
            })))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let token = crate::CancellationToken::new();
        let petalfall = petalfall_at(tmp.path())
            .with_msa_endpoints(msa_endpoints(&server))
            .with_cancel(token.clone());

        let trigger = token.clone();
        let err = petalfall
            .microsoft_login(move |_| trigger.cancel())
            .await
            .unwrap_err();
        assert!(err.is_cancelled(), "得到 {err:?}");
        assert!(!tmp.path().join(CREDENTIALS_FILE).exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refresh_that_requires_relogin_persists_expired() {
        let server = MockServer::start().await;
        mount_full_login(&server, 400).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        let mut stale = Account::new(
            MS_UUID,
            "PetalPlayer",
            AccountCredentials::Microsoft(MicrosoftCredentials {
                refresh_token: "dead-refresh".into(),
                minecraft_token: Some("OLD".into()),
                minecraft_expires_at: Some(1),
            }),
        );
        stale.last_verified_at = Some(7);
        petalfall.store_login(stale.clone()).unwrap();

        // 启动路径：令牌过期 -> 续期 -> invalid_grant -> 需重登。
        let err = petalfall.ensure_account_fresh(&stale).await.unwrap_err();
        assert!(matches!(err, CoreError::Auth(AuthError::ReloginRequired)));
        // 状态已落盘；删掉 expire 里的写库，本断言即挂。
        let stored = petalfall_at(tmp.path())
            .find_account(MS_UUID)
            .unwrap()
            .unwrap();
        assert_eq!(stored.status, AccountStatus::Expired);
        assert_eq!(stored.last_verified_at, Some(7), "失败的续期不算一次验证");

        // 手动刷新同样落成失效。
        let err = petalfall.refresh_account(MS_UUID).await.unwrap_err();
        assert!(matches!(err, CoreError::Auth(AuthError::ReloginRequired)));
    }

    /// 把响应扣在 mock 里，请求一到先报到，等用例放行才答。
    ///
    /// 用它按事件排先后，不靠响应延迟凑窗口：机器满载时用例走到下一步可能比延迟还久，响应抢先回来，
    /// 要造的局面就没了。扣着的时候这台 mock 的服务线程停在这里，`received_requests` 也拿不到锁，
    /// 所以到没到看 [`ReplyGate::arrived`]。
    struct HeldReply {
        reply: ResponseTemplate,
        arrived: tokio::sync::mpsc::UnboundedSender<()>,
        release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl wiremock::Respond for HeldReply {
        fn respond(&self, _request: &wiremock::Request) -> ResponseTemplate {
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
        /// 等到被扣的请求到达，超时即失败。
        async fn arrived(&mut self) {
            tokio::time::timeout(Duration::from_secs(15), self.arrived.recv())
                .await
                .expect("15 秒内没等到要扣下的请求")
                .expect("应答器不会先于用例消失");
        }

        /// 放一个响应回去。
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
                release: std::sync::Mutex::new(release_rx),
            },
            ReplyGate {
                arrived: arrived_rx,
                release: release_tx,
            },
        )
    }

    /// 续期在网络上等回音的时候用户重新登录了同一个账户：旧 refresh token 随后被判失效，
    /// 但库里已换成新登录的凭据，新账户不能跟着被标成需要重新登录。
    /// 把 expire 里「凭据仍是被拒的那份」这一判断去掉，本用例即挂。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rejection_of_old_credentials_does_not_expire_a_fresh_relogin() {
        let server = MockServer::start().await;
        let (reply, mut gate) = hold(ResponseTemplate::new(400).set_body_json(json!({
            "error": "invalid_grant", "error_description": "refresh token 已失效"
        })));
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(reply)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        let ms_account = |refresh: &str, expires_at: u64| {
            Account::new(
                MS_UUID,
                "PetalPlayer",
                AccountCredentials::Microsoft(MicrosoftCredentials {
                    refresh_token: refresh.into(),
                    minecraft_token: Some("MC".into()),
                    minecraft_expires_at: Some(expires_at),
                }),
            )
        };
        let stale = petalfall
            .store_login(ms_account("dead-refresh", 1))
            .unwrap();

        // 等续期请求真正到了令牌端点（库里的旧凭据已经读出）才重新登录。按固定时延排先后的话，
        // 机器满载时读库会晚于重新登录，续期直接拿到新凭据、根本不发请求。新登录落盘之后才放令牌端点
        // 回话，拒绝一定落在新凭据之后。
        let relogin = async {
            gate.arrived().await;
            let petalfall = petalfall.clone();
            let fresh = ms_account("new-refresh", u64::MAX);
            let stored = tokio::task::spawn_blocking(move || petalfall.store_login(fresh))
                .await
                .unwrap()
                .unwrap();
            gate.release();
            stored
        };
        let (refreshed, _) = tokio::join!(petalfall.ensure_account_fresh(&stale), relogin);
        let err = refreshed.unwrap_err();
        assert!(matches!(err, CoreError::Auth(AuthError::ReloginRequired)));

        let stored = petalfall_at(tmp.path())
            .find_account(MS_UUID)
            .unwrap()
            .unwrap();
        assert_eq!(stored.status, AccountStatus::Ok, "新登录的账户被标成了失效");
        match &stored.credentials {
            AccountCredentials::Microsoft(c) => assert_eq!(c.refresh_token, "new-refresh"),
            other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn expired_microsoft_token_is_refreshed_and_written_back() {
        let server = MockServer::start().await;
        mount_full_login(&server, 200).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        let stale = Account::new(
            MS_UUID,
            "OldName",
            AccountCredentials::Microsoft(MicrosoftCredentials {
                refresh_token: "old-refresh".into(),
                minecraft_token: Some("OLD-MC".into()),
                minecraft_expires_at: Some(1),
            }),
        );
        let stored = petalfall.store_login(stale.clone()).unwrap();

        let fresh = petalfall.ensure_account_fresh(&stored).await.unwrap();
        assert_eq!(fresh.name, "PetalPlayer");
        assert_eq!(fresh.added_at, stored.added_at);
        match &petalfall_at(tmp.path())
            .find_account(MS_UUID)
            .unwrap()
            .unwrap()
            .credentials
        {
            AccountCredentials::Microsoft(c) => {
                assert_eq!(c.refresh_token, "rotated-refresh");
                assert_eq!(c.minecraft_token.as_deref(), Some("MC-TOKEN"));
            }
            other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
        }

        // 令牌仍有效时不联网：把令牌端点改成拒绝也照样原样返回。
        server.reset().await;
        let valid = petalfall.ensure_account_fresh(&fresh).await.unwrap();
        assert_eq!(valid, fresh);
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    fn microsoft_expiring_in(secs: u64) -> Account {
        Account::new(
            MS_UUID,
            "OldName",
            AccountCredentials::Microsoft(MicrosoftCredentials {
                refresh_token: "old-refresh".into(),
                minecraft_token: Some("OLD-MC".into()),
                minecraft_expires_at: Some(unix_millis() / 1000 + secs),
            }),
        )
    }

    /// 判定边界（提前量加 60 秒余量）往里 5 秒：照样提前续，用例跑得再慢也只会更往里。往外的见下一个用例，
    /// 留 5 分钟：存进去到检查之间墙钟走过的时间都在吃这段余量，留少了机器一忙就跨进提前量。
    const JUST_INSIDE: u64 = RENEW_AHEAD_WITHIN.as_secs() + 60 - 5;
    const JUST_OUTSIDE: u64 = RENEW_AHEAD_WITHIN.as_secs() + 60 + 300;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn current_microsoft_token_about_to_expire_is_renewed_ahead_once() {
        let server = MockServer::start().await;
        mount_full_login(&server, 200).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        // 启动时还能照用，但已在提前量之内。
        let stored = petalfall
            .store_login(microsoft_expiring_in(JUST_INSIDE))
            .unwrap();

        let AheadOutcome::Renewed(renewed) = petalfall.renew_current_ahead().await.unwrap() else {
            panic!("提前量之内到期的令牌应提前续期");
        };
        assert_eq!(renewed.name, "PetalPlayer");
        assert_eq!(renewed.added_at, stored.added_at);
        let reopened = petalfall_at(tmp.path())
            .find_account(MS_UUID)
            .unwrap()
            .unwrap();
        match &reopened.credentials {
            AccountCredentials::Microsoft(c) => {
                assert_eq!(c.refresh_token, "rotated-refresh");
                assert_eq!(c.minecraft_token.as_deref(), Some("MC-TOKEN"));
                assert!(
                    c.minecraft_token_valid_at(unix_millis() / 1000 + RENEW_AHEAD_WITHIN.as_secs())
                );
            }
            other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
        }

        // 续过之后一天内都不在提前量里：再查一次不联网。
        server.reset().await;
        assert_eq!(
            petalfall.renew_current_ahead().await.unwrap(),
            AheadOutcome::NotNeeded
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn renew_ahead_skips_tokens_with_time_to_spare_relogin_and_offline_accounts() {
        let server = MockServer::start().await;
        mount_full_login(&server, 200).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));

        // 刚出提前量：不续。
        petalfall
            .store_login(microsoft_expiring_in(JUST_OUTSIDE))
            .unwrap();
        assert_eq!(
            petalfall.renew_current_ahead().await.unwrap(),
            AheadOutcome::NotNeeded
        );

        // 令牌早已过期，但账户已判定要重新登录：续了只会再被拒一次。
        petalfall.store_login(microsoft_expiring_in(0)).unwrap();
        petalfall
            .update_credential_account(MS_UUID, |stored| {
                stored.status = AccountStatus::Expired;
            })
            .unwrap();
        assert_eq!(
            petalfall.renew_current_ahead().await.unwrap(),
            AheadOutcome::NotNeeded
        );

        // 当前账户是离线账户：没有可续的令牌。
        petalfall.add_offline_account("Steve", None).unwrap();
        assert_eq!(
            petalfall.renew_current_ahead().await.unwrap(),
            AheadOutcome::NotNeeded
        );

        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// 令牌端点慢一拍地回 `token`，好让别的续期在它拿着闸时排进来。比全链 mock 里的令牌端点优先。
    async fn mount_slow_token(server: &MockServer, token: ResponseTemplate, delay: Duration) {
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(token.set_delay(delay))
            .with_priority(1)
            .mount(server)
            .await;
    }

    fn rotated_token() -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "rotated-refresh", "expires_in": 3600
        }))
    }

    fn token_outage() -> ResponseTemplate {
        ResponseTemplate::new(503).set_body_string("Service Unavailable")
    }

    /// 后台提前续期在跑，启动排进来：拿到闸后重读库，用后台刚续出的令牌，令牌端点只被打了一次。
    /// 删掉闸或闸内重读，启动会再走一遍令牌链，本用例即挂。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn launch_queued_behind_a_background_renewal_uses_its_token() {
        let server = MockServer::start().await;
        mount_slow_token(&server, rotated_token(), Duration::from_millis(300)).await;
        mount_full_login(&server, 200).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        let stale = petalfall.store_login(microsoft_expiring_in(0)).unwrap();

        let background = petalfall.clone();
        let ahead = tokio::spawn(async move { background.renew_current_ahead().await });
        until_requested(&server, "/token").await;
        let (fresh, timing) = petalfall.ensure_account_fresh_timed(&stale).await;

        let fresh = fresh.unwrap();
        assert!(matches!(
            ahead.await.unwrap().unwrap(),
            AheadOutcome::Renewed(_)
        ));
        assert_eq!(token_requests(&server).await.len(), 1);
        match &fresh.credentials {
            AccountCredentials::Microsoft(c) => {
                assert_eq!(c.minecraft_token.as_deref(), Some("MC-TOKEN"));
            }
            other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
        }
        assert!(timing.queued > Duration::ZERO, "{timing:?}");
        assert_eq!(timing.online, None, "启动自己没联网：{timing:?}");
        assert!(!timing.reused_failure);
    }

    /// 后台提前续期因服务故障失败时，排在它后面的启动沿用这次失败，不再从头重试一轮。更早留下的失败
    /// 不作数：那时启动还没来，启动照常自己续。删掉沿用，第一段的令牌请求会翻倍；删掉「只认排队之后的
    /// 失败」，第二段的启动会不联网就报错。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn launch_reuses_only_the_background_failure_it_was_queued_behind() {
        let attempts = petalfall_base::retry::RetryPolicy::default().max_attempts as usize;
        let server = MockServer::start().await;
        mount_slow_token(&server, token_outage(), Duration::from_millis(100)).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        let stale = petalfall.store_login(microsoft_expiring_in(0)).unwrap();

        let background = petalfall.clone();
        let ahead = tokio::spawn(async move { background.renew_current_ahead().await });
        until_requested(&server, "/token").await;
        let (verified, timing) = petalfall.ensure_account_fresh_timed(&stale).await;
        assert!(
            matches!(
                verified,
                Err(CoreError::Auth(AuthError::ServiceUnavailable {
                    status: 503,
                    ..
                }))
            ),
            "{verified:?}"
        );
        assert_eq!(ahead.await.unwrap().unwrap(), AheadOutcome::Unreachable);
        assert_eq!(token_requests(&server).await.len(), attempts);
        assert!(timing.reused_failure, "{timing:?}");
        assert_eq!(timing.online, None);
        assert!(timing.queued > Duration::ZERO, "{timing:?}");

        // 后台先失败、启动后来：不沿用，自己重试一轮。
        assert_eq!(
            petalfall.renew_current_ahead().await.unwrap(),
            AheadOutcome::Unreachable
        );
        let (verified, timing) = petalfall.ensure_account_fresh_timed(&stale).await;
        assert!(verified.is_err());
        assert_eq!(token_requests(&server).await.len(), 3 * attempts);
        assert!(!timing.reused_failure, "{timing:?}");
        assert!(timing.online.is_some(), "{timing:?}");
        assert_eq!(timing.queued, Duration::ZERO);
        // 失败不碰账户库：还是原来那份凭据，状态正常。
        assert_eq!(petalfall.find_account(MS_UUID).unwrap(), Some(stale));
    }

    /// 排在后台续期后面的启动被取消了：它留在闸前的那次续期拿到闸也不开始，更不取走后台的失败结论，
    /// 结论留给后面还在等的启动。删掉排队之后「调用方还在不在」的检查，被取消的那次会取走结论，
    /// 后一个启动只能自己再重试一轮，令牌请求翻倍。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelled_launch_leaves_the_background_failure_to_the_next_one() {
        let attempts = petalfall_base::retry::RetryPolicy::default().max_attempts as usize;
        let server = MockServer::start().await;
        mount_slow_token(&server, token_outage(), Duration::from_millis(100)).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        let stale = petalfall.store_login(microsoft_expiring_in(0)).unwrap();

        let background = petalfall.clone();
        let ahead = tokio::spawn(async move { background.renew_current_ahead().await });
        until_requested(&server, "/token").await;
        let token = crate::CancellationToken::new();
        let leaving = {
            let snapshot = petalfall.clone().with_cancel(token.clone());
            let stale = stale.clone();
            tokio::spawn(async move { snapshot.ensure_account_fresh_timed(&stale).await })
        };
        // 让它的续期先排进闸，再取消；后台这一轮带退避要跑好几秒，排完队它还没完。
        tokio::time::sleep(Duration::from_millis(100)).await;
        token.cancel();
        let (left, _) = leaving.await.unwrap();
        assert!(
            left.as_ref().is_err_and(CoreError::is_cancelled),
            "{left:?}"
        );

        let (verified, timing) = petalfall.ensure_account_fresh_timed(&stale).await;
        assert!(
            matches!(
                verified,
                Err(CoreError::Auth(AuthError::ServiceUnavailable {
                    status: 503,
                    ..
                }))
            ),
            "{verified:?}"
        );
        assert!(timing.reused_failure, "{timing:?}");
        assert_eq!(timing.online, None);
        assert_eq!(ahead.await.unwrap().unwrap(), AheadOutcome::Unreachable);
        assert_eq!(token_requests(&server).await.len(), attempts);
    }

    /// 后台续期连不上令牌端点（[`AuthError::Http`]）时，排在后面的启动同样沿用：网络这会儿断着，
    /// 启动再连一轮也是一样。把 Http 从沿用的范围里拿掉，启动会自己再重试一轮，连接数翻倍。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn launch_reuses_a_background_connection_failure() {
        let attempts = petalfall_base::retry::RetryPolicy::default().max_attempts as usize;
        // 收下连接就断开，每次令牌请求都连不上。
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let first = Arc::new(tokio::sync::Notify::new());
        {
            let (accepted, first) = (accepted.clone(), first.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    // 先计数再断开：断开之后客户端立刻报错，计数落在后面的话，最后一次可能还没记上。
                    accepted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    drop(stream.unwrap());
                    first.notify_one();
                }
            });
        }
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(petalfall_auth::MsaEndpoints {
            oauth_base: base.clone(),
            xbl_authenticate: format!("{base}/xbl"),
            xsts_authorize: format!("{base}/xsts"),
            minecraft_base: base,
        });
        let stale = petalfall.store_login(microsoft_expiring_in(0)).unwrap();

        let background = petalfall.clone();
        let ahead = tokio::spawn(async move { background.renew_current_ahead().await });
        first.notified().await;
        let (verified, timing) = petalfall.ensure_account_fresh_timed(&stale).await;
        assert!(
            matches!(verified, Err(CoreError::Auth(AuthError::Http { .. }))),
            "{verified:?}"
        );
        assert!(timing.reused_failure, "{timing:?}");
        assert_eq!(timing.online, None);
        assert_eq!(ahead.await.unwrap().unwrap(), AheadOutcome::Unreachable);
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), attempts);
    }

    /// 外置服务器：校验判失效，刷新给出新令牌（扣 `refresh_delay`），档案接口扣 `profile_delay`。交回以旧令牌
    /// 存进库的账户。
    async fn authlib_needing_refresh(
        server: &MockServer,
        petalfall: &Petalfall,
        refresh_delay: Duration,
        profile_delay: Duration,
    ) -> Account {
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "meta": { "serverName": "Petal Skin" }, "skinDomains": ["127.0.0.1"]
            })))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(token_invalid())
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({
                        "accessToken": "rotated", "clientToken": "cli",
                        "selectedProfile": { "id": HERO, "name": "Hero" }
                    }))
                    .set_delay(refresh_delay),
            )
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/sessionserver/session/minecraft/profile/{HERO}"
            )))
            .respond_with(ResponseTemplate::new(204).set_delay(profile_delay))
            .mount(server)
            .await;
        let info = AuthServerInfo {
            api_root: format!("{}/", server.uri()),
            server_name: "Petal Skin".into(),
            host: "127.0.0.1".into(),
        };
        petalfall
            .store_login(authlib_account(
                &info,
                "hero@example.com",
                "stale".into(),
                "cli".into(),
                GameProfile {
                    id: HERO.into(),
                    name: "Hero".into(),
                },
                None,
            ))
            .unwrap()
    }

    /// 外置服务器的校验判令牌失效时的回答。
    fn token_invalid() -> ResponseTemplate {
        ResponseTemplate::new(403).set_body_json(json!({
            "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
        }))
    }

    /// 退出前只等外置令牌的轮换：没有在跑的立即返回；外置刷新在跑，时限内没完就放弃，时限够就等到新令牌
    /// 落盘。微软续期不算：中断它不丢账户，退出不该为它多等。删掉轮换登记，第三段会当成没有在跑的；
    /// 把微软续期也算进去，第二段即挂。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stopping_waits_only_for_authlib_rotations_until_the_deadline() {
        let server = MockServer::start().await;
        mount_slow_token(&server, rotated_token(), Duration::from_millis(400)).await;
        mount_full_login(&server, 200).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        let gate = petalfall.rotation_gate();
        assert_eq!(
            gate.stop(Duration::from_secs(10)).await,
            SettledRotations::Idle
        );
        gate.resume();

        // 微软账户的后台续期在跑：不等。
        petalfall.store_login(microsoft_expiring_in(0)).unwrap();
        let background = petalfall.clone();
        let ahead = tokio::spawn(async move { background.renew_current_ahead().await });
        until_requested(&server, "/token").await;
        assert_eq!(
            gate.stop(Duration::from_secs(10)).await,
            SettledRotations::Idle
        );
        assert!(matches!(
            ahead.await.unwrap().unwrap(),
            AheadOutcome::Renewed(_)
        ));
        gate.resume();

        // 外置刷新在跑：时限不够就放弃，够就等到新令牌落盘。
        let stale =
            authlib_needing_refresh(&server, &petalfall, Duration::from_secs(1), Duration::ZERO)
                .await;
        let refreshing = {
            let petalfall = petalfall.clone();
            tokio::spawn(async move { petalfall.ensure_account_fresh(&stale).await })
        };
        until_requested(&server, "/authserver/refresh").await;
        assert_eq!(
            gate.stop(Duration::from_millis(50)).await,
            SettledRotations::TimedOut
        );
        assert_eq!(
            gate.stop(Duration::from_secs(10)).await,
            SettledRotations::Finished
        );
        // 等到了就是落完盘了：重开门面读得到新令牌。
        let reopened = petalfall_at(tmp.path())
            .find_account(HERO)
            .unwrap()
            .unwrap();
        assert_eq!(stored_authlib_token(&reopened), "rotated");
        refreshing.await.unwrap().unwrap();
        assert_eq!(
            gate.stop(Duration::from_secs(10)).await,
            SettledRotations::Idle
        );
    }

    /// 退出已经开始时外置令牌还在校验：那一程不改凭据、不登记，退出不等它；校验判失效之后也不再发刷新，
    /// 旧令牌原样留着，续期以取消返回。重新开闸后照常刷新。删掉关闸，校验一完刷新照样发出，旧令牌作废，
    /// 退出却早已读到「没有在跑的」走了，新令牌赶不上落盘。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stopped_gate_refuses_the_refresh_after_a_validation_in_flight() {
        let server = MockServer::start().await;
        // 第一次校验扣在 mock 里，关闸之后才放回去：校验一定落在关闸之后，不靠响应延迟凑窗口。
        // 只扣这一次，重新开闸后的那次校验落到下面挂的普通回答上。
        let (reply, mut validation) = hold(token_invalid());
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(reply)
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let stale =
            authlib_needing_refresh(&server, &petalfall, Duration::ZERO, Duration::ZERO).await;
        let gate = petalfall.rotation_gate();

        let renewal = {
            let petalfall = petalfall.clone();
            let stale = stale.clone();
            tokio::spawn(async move { petalfall.ensure_account_fresh(&stale).await })
        };
        validation.arrived().await;
        assert_eq!(
            gate.stop(Duration::from_secs(10)).await,
            SettledRotations::Idle
        );
        validation.release();
        let refused = renewal.await.unwrap();
        assert!(
            refused.as_ref().is_err_and(CoreError::is_cancelled),
            "{refused:?}"
        );
        let requests = server.received_requests().await.unwrap();
        assert!(
            !requests
                .iter()
                .any(|r| r.url.path() == "/authserver/refresh"),
            "关闸之后不该再发刷新请求"
        );
        let kept = petalfall.find_account(HERO).unwrap().unwrap();
        assert_eq!(stored_authlib_token(&kept), "stale");
        assert_eq!(kept.status, AccountStatus::Ok);

        gate.resume();
        petalfall.ensure_account_fresh(&stale).await.unwrap();
        let rotated = petalfall.find_account(HERO).unwrap().unwrap();
        assert_eq!(stored_authlib_token(&rotated), "rotated");
    }

    /// 新令牌一落盘这次轮换就算完，退出不等其后的档案查询：档案接口慢或连不上时要退避好一阵。把注销挪到
    /// 档案查完之后，这里要等满时限。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_rotation_ends_once_the_new_token_is_stored() {
        let server = MockServer::start().await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let stale =
            authlib_needing_refresh(&server, &petalfall, Duration::ZERO, Duration::from_secs(30))
                .await;
        let renewal = {
            let petalfall = petalfall.clone();
            tokio::spawn(async move { petalfall.ensure_account_fresh(&stale).await })
        };
        until_requested(
            &server,
            &format!("/sessionserver/session/minecraft/profile/{HERO}"),
        )
        .await;
        assert_eq!(
            petalfall.rotation_gate().stop(Duration::from_secs(5)).await,
            SettledRotations::Idle
        );
        renewal.abort();
    }

    /// 正常退出关了闸，自更新也关了一次、没拉起安装程序就撤销自己那一次：闸仍关着，新的轮换照样被拒；
    /// 两次都撤销才重新开闸，之后登记的轮换照常计数。只记关没关的话，第一次撤销就开了闸。
    #[tokio::test]
    async fn a_resume_undoes_only_its_own_stop() {
        let gate = RotationGate::default();
        let exit = gate.clone();
        assert_eq!(exit.stop(Duration::ZERO).await, SettledRotations::Idle);
        assert_eq!(gate.stop(Duration::ZERO).await, SettledRotations::Idle);

        gate.resume();
        assert!(gate.try_begin().is_none(), "正常退出关上的闸被打开了");
        assert!(exit.try_begin().is_none(), "正常退出关上的闸被打开了");

        gate.resume();
        let rotating = gate.try_begin().expect("每次关闸都撤销了，应当重新开闸");
        assert_eq!(
            exit.stop(Duration::from_millis(20)).await,
            SettledRotations::TimedOut
        );
        drop(rotating);
        assert_eq!(exit.stop(Duration::ZERO).await, SettledRotations::Idle);
    }

    #[test]
    #[should_panic(expected = "重新开闸之前没有关过闸")]
    fn a_resume_without_a_stop_is_a_bug() {
        RotationGate::default().resume();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn authlib_login_with_selected_profile_persists_and_records_server_name() {
        let server = MockServer::start().await;
        mount_yggdrasil(
            &server,
            json!({
                "accessToken": "acc", "clientToken": "cli",
                "availableProfiles": [ { "id": HERO, "name": "Hero" } ],
                "selectedProfile": { "id": HERO, "name": "Hero" }
            }),
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());

        let account = logged_in(
            petalfall
                .authlib_login(&server.uri(), "user@example.com", "pw")
                .await
                .unwrap(),
        );
        assert_eq!(account.uuid, HERO);
        assert_eq!(account.auth_server.as_deref(), Some("Petal Skin"));
        assert_eq!(account.account_type, AccountType::AuthlibInjector);
        // 会话服务器回 204：没有皮肤，登录照常成功。
        assert_eq!(account.skin, None);
        match &account.credentials {
            AccountCredentials::AuthlibInjector(c) => {
                assert_eq!(c.api_root, format!("{}/", server.uri()));
                assert_eq!(c.access_token, "acc");
                assert_eq!(c.username.as_deref(), Some("user@example.com"));
            }
            other => panic!("期望外置凭据，得到 {other:?}"),
        }
        let current = petalfall_at(tmp.path()).current_account().unwrap().unwrap();
        assert_eq!(current.uuid, HERO);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn authlib_multi_profile_waits_for_choice_then_binds_it() {
        let server = MockServer::start().await;
        mount_yggdrasil(
            &server,
            json!({
                "accessToken": "acc", "clientToken": "cli",
                "availableProfiles": [
                    { "id": HERO, "name": "Hero" }, { "id": ALT, "name": "Alt" }
                ]
            }),
        )
        .await;
        // 绑定请求必须带上所选角色。
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .and(body_partial_json(json!({
                "accessToken": "acc", "clientToken": "cli",
                "selectedProfile": { "id": ALT, "name": "Alt" }
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "accessToken": "bound-acc", "clientToken": "cli",
                "selectedProfile": { "id": ALT, "name": "Alt" }
            })))
            .mount(&server)
            .await;
        let alt_textures = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            json!({ "textures": { "SKIN": {
                "url": "https://skins.example/alt.png", "metadata": { "model": "slim" }
            } } })
            .to_string(),
        );
        Mock::given(method("GET"))
            .and(path(format!(
                "/sessionserver/session/minecraft/profile/{ALT}"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": ALT, "name": "Alt",
                "properties": [ { "name": "textures", "value": alt_textures } ]
            })))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());

        let pending = match petalfall
            .authlib_login(&server.uri(), "u", "p")
            .await
            .unwrap()
        {
            AuthlibLogin::SelectProfile(pending) => pending,
            AuthlibLogin::LoggedIn(a) => panic!("多角色不该直接登录，却登录了 {}", a.name),
        };
        assert_eq!(pending.profiles.len(), 2);
        assert_eq!(pending.server.server_name, "Petal Skin");
        // 等待选择期间什么都没落库。
        assert!(petalfall.accounts().unwrap().is_empty());

        // 角色列表的皮肤与角色一一对应：Hero 没有（204），Alt 是细臂皮肤。
        let skins = petalfall.authlib_profile_skins(&pending).await;
        assert_eq!(
            skins,
            vec![
                None,
                Some(SkinRef {
                    url: "https://skins.example/alt.png".into(),
                    model: SkinModel::Slim,
                })
            ]
        );

        let alt = pending.profiles[1].clone();
        let account = petalfall
            .select_authlib_profile(&pending, &alt)
            .await
            .unwrap();
        assert_eq!(account.uuid, ALT);
        assert_eq!(
            account.skin.as_ref().unwrap().url,
            "https://skins.example/alt.png"
        );
        match &account.credentials {
            AccountCredentials::AuthlibInjector(c) => {
                assert_eq!(c.access_token, "bound-acc");
                assert_eq!(c.username.as_deref(), Some("u"), "选角色后仍记下登录账号");
            }
            other => panic!("期望外置凭据，得到 {other:?}"),
        }
        assert_eq!(petalfall.current_account().unwrap().unwrap().uuid, ALT);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn authlib_single_unbound_profile_is_bound_automatically() {
        let server = MockServer::start().await;
        mount_yggdrasil(
            &server,
            json!({
                "accessToken": "acc", "clientToken": "cli",
                "availableProfiles": [ { "id": HERO, "name": "Hero" } ]
            }),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .and(body_partial_json(
                json!({ "selectedProfile": { "id": HERO } }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "accessToken": "bound", "clientToken": "cli",
                "selectedProfile": { "id": HERO, "name": "Hero" }
            })))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let account = logged_in(
            petalfall_at(tmp.path())
                .authlib_login(&server.uri(), "u", "p")
                .await
                .unwrap(),
        );
        assert_eq!(account.uuid, HERO);
        match &account.credentials {
            AccountCredentials::AuthlibInjector(c) => assert_eq!(c.access_token, "bound"),
            other => panic!("期望外置凭据，得到 {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn authlib_account_without_profiles_is_a_dedicated_error() {
        let server = MockServer::start().await;
        mount_yggdrasil(
            &server,
            json!({ "accessToken": "acc", "clientToken": "cli", "availableProfiles": [] }),
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let err = petalfall_at(tmp.path())
            .authlib_login(&server.uri(), "u", "p")
            .await
            .err()
            .expect("没有角色必须报错");
        assert!(matches!(
            err,
            CoreError::Auth(AuthError::YggdrasilNoProfile)
        ));
        assert!(!tmp.path().join(CREDENTIALS_FILE).exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn authlib_rejected_token_at_launch_marks_expired() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
            })))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let info = AuthServerInfo {
            api_root: format!("{}/", server.uri()),
            server_name: "Petal Skin".into(),
            host: "127.0.0.1".into(),
        };
        let account = petalfall
            .store_login(authlib_account(
                &info,
                "hero@example.com",
                "acc".into(),
                "cli".into(),
                GameProfile {
                    id: HERO.into(),
                    name: "Hero".into(),
                },
                None,
            ))
            .unwrap();

        let err = petalfall.ensure_account_fresh(&account).await.unwrap_err();
        assert!(matches!(err, CoreError::Auth(AuthError::ReloginRequired)));
        let stored = petalfall_at(tmp.path())
            .find_account(HERO)
            .unwrap()
            .unwrap();
        assert_eq!(stored.status, AccountStatus::Expired);
    }

    /// 启动前的静默续期与账户页的手动刷新同时撞上同一个外置账户。外置刷新会让旧令牌当场作废：
    /// 两边都拿旧令牌去刷时后到的一方必被服务器拒绝，账户被误判成需要重新登录、启动随之失败。
    /// 续期按账户排队、后到的一方先重读库里的凭据之后，两边都成功，旧令牌只被刷一次。
    /// 去掉续期闸，本用例即挂。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_authlib_refreshes_do_not_burn_each_others_token() {
        let server = MockServer::start().await;
        mount_yggdrasil(&server, json!({})).await;
        let forbidden = || {
            ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
            }))
        };
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .and(body_partial_json(json!({ "accessToken": "stale" })))
            .respond_with(forbidden())
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .and(body_partial_json(json!({ "accessToken": "fresh" })))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        // 头一次拿旧令牌刷新成功，但慢一拍，好让另一边在它返回前也发出请求；之后旧令牌作废。
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .and(body_partial_json(json!({ "accessToken": "stale" })))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({
                        "accessToken": "fresh", "clientToken": "cli",
                        "selectedProfile": { "id": HERO, "name": "Hero" }
                    }))
                    .set_delay(Duration::from_millis(300)),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .and(body_partial_json(json!({ "accessToken": "stale" })))
            .respond_with(forbidden())
            .mount(&server)
            .await;
        // 手动刷新排在后面时，拿到的是刚续出的新令牌：校验有效，不再轮换。
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .and(body_partial_json(json!({ "accessToken": "fresh" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "accessToken": "fresher", "clientToken": "cli",
                "selectedProfile": { "id": HERO, "name": "Hero" }
            })))
            .expect(0)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let info = AuthServerInfo {
            api_root: format!("{}/", server.uri()),
            server_name: "Petal Skin".into(),
            host: "127.0.0.1".into(),
        };
        let account = petalfall
            .store_login(authlib_account(
                &info,
                "hero@example.com",
                "stale".into(),
                "cli".into(),
                GameProfile {
                    id: HERO.into(),
                    name: "Hero".into(),
                },
                None,
            ))
            .unwrap();

        let (launch, manual) = tokio::join!(
            petalfall.ensure_account_fresh(&account),
            petalfall.refresh_account(HERO)
        );
        let launch = launch.expect("启动前的续期不该被另一次刷新拖成需重登");
        let manual = manual.expect("手动刷新不该被另一次续期拖成需重登");
        for refreshed in [&launch, &manual] {
            match &refreshed.credentials {
                AccountCredentials::AuthlibInjector(c) => assert_ne!(c.access_token, "stale"),
                other => panic!("期望外置凭据，得到 {other:?}"),
            }
        }
        let stored = petalfall_at(tmp.path())
            .find_account(HERO)
            .unwrap()
            .unwrap();
        assert_eq!(stored.status, AccountStatus::Ok);
        let stale_refreshes = server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| {
                r.url.path() == "/authserver/refresh"
                    && serde_json::from_slice::<serde_json::Value>(&r.body).unwrap()["accessToken"]
                        == "stale"
            })
            .count();
        assert_eq!(stale_refreshes, 1, "旧令牌只该被刷一次");
    }

    /// 刷新换了令牌，登录账号照旧留着：重新登录时还要拿它预填。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn authlib_refresh_keeps_the_login_username() {
        let server = MockServer::start().await;
        mount_yggdrasil(&server, json!({})).await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "accessToken": "fresh", "clientToken": "cli",
                "selectedProfile": { "id": HERO, "name": "Hero" }
            })))
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let info = AuthServerInfo {
            api_root: format!("{}/", server.uri()),
            server_name: "Petal Skin".into(),
            host: "127.0.0.1".into(),
        };
        petalfall
            .store_login(authlib_account(
                &info,
                "hero@example.com",
                "stale".into(),
                "cli".into(),
                GameProfile {
                    id: HERO.into(),
                    name: "Hero".into(),
                },
                None,
            ))
            .unwrap();

        petalfall.refresh_account(HERO).await.unwrap();
        let stored = petalfall_at(tmp.path())
            .find_account(HERO)
            .unwrap()
            .unwrap();
        match &stored.credentials {
            AccountCredentials::AuthlibInjector(c) => {
                assert_eq!(c.access_token, "fresh");
                assert_eq!(c.username.as_deref(), Some("hero@example.com"));
            }
            other => panic!("期望外置凭据，得到 {other:?}"),
        }
    }

    /// 手动刷新外置账户，令牌仍有效：只从会话服务器更新角色名与皮肤，令牌原样不动，一个刷新请求都不发。
    /// 刷新会让旧令牌当场作废，正在运行的游戏手里拿着的就是它。把手动刷新改回直接刷新，本用例即挂。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn manual_authlib_refresh_with_valid_token_keeps_the_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .and(body_partial_json(
                json!({ "accessToken": "acc", "clientToken": "cli" }),
            ))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let textures = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            json!({ "textures": { "SKIN": {
                "url": "https://skins.example/renamed.png", "metadata": { "model": "slim" }
            } } })
            .to_string(),
        );
        Mock::given(method("GET"))
            .and(path(format!(
                "/sessionserver/session/minecraft/profile/{STILL_VALID}"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": STILL_VALID, "name": "HeroRenamed",
                "properties": [ { "name": "textures", "value": textures } ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "accessToken": "rotated", "clientToken": "cli",
                "selectedProfile": { "id": STILL_VALID, "name": "HeroRenamed" }
            })))
            .expect(0)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let info = AuthServerInfo {
            api_root: format!("{}/", server.uri()),
            server_name: "Petal Skin".into(),
            host: "127.0.0.1".into(),
        };
        let mut account = authlib_account(
            &info,
            "hero@example.com",
            "acc".into(),
            "cli".into(),
            GameProfile {
                id: STILL_VALID.into(),
                name: "Hero".into(),
            },
            None,
        );
        account.last_verified_at = Some(1);
        let before = petalfall.store_login(account).unwrap();

        let refreshed = petalfall.refresh_account(STILL_VALID).await.unwrap();
        assert_eq!(refreshed.name, "HeroRenamed");
        assert_eq!(
            refreshed.skin,
            Some(SkinRef {
                url: "https://skins.example/renamed.png".into(),
                model: SkinModel::Slim,
            })
        );
        assert_eq!(refreshed.credentials, before.credentials, "令牌不该被轮换");
        assert!(refreshed.last_verified_at.unwrap() > 1);
        let stored = petalfall_at(tmp.path())
            .find_account(STILL_VALID)
            .unwrap()
            .unwrap();
        assert_eq!(stored, refreshed);
        let refreshes = server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.url.path() == "/authserver/refresh")
            .count();
        assert_eq!(refreshes, 0, "令牌有效时不该发刷新请求");
    }

    /// 令牌有效、会话服务器却查不到档案（连不上）：照样算一次验证，角色名、皮肤与披风保持原样，不拿空值盖掉。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn manual_authlib_refresh_keeps_name_and_skin_when_profile_is_unavailable() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/sessionserver/session/minecraft/profile/{PROFILE_DOWN}"
            )))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let info = AuthServerInfo {
            api_root: format!("{}/", server.uri()),
            server_name: "Petal Skin".into(),
            host: "127.0.0.1".into(),
        };
        let skin = SkinRef {
            url: "https://skins.example/hero.png".into(),
            model: SkinModel::Wide,
        };
        let cape = petalfall_auth::CapeRef {
            url: "https://skins.example/hero-cape.png".into(),
        };
        let before = petalfall
            .store_login(Account {
                cape: Some(cape.clone()),
                ..authlib_account(
                    &info,
                    "hero@example.com",
                    "acc".into(),
                    "cli".into(),
                    GameProfile {
                        id: PROFILE_DOWN.into(),
                        name: "Hero".into(),
                    },
                    Some(skin.clone()),
                )
            })
            .unwrap();

        let refreshed = petalfall.refresh_account(PROFILE_DOWN).await.unwrap();
        assert_eq!(refreshed.name, "Hero");
        assert_eq!(refreshed.skin, Some(skin));
        assert_eq!(refreshed.cape, Some(cape));
        assert_eq!(refreshed.credentials, before.credentials);
        assert!(refreshed.last_verified_at >= before.last_verified_at);
    }

    /// 令牌失效、刷新成功换了新令牌，会话服务器却查不到档案（连不上）：名字取刷新回音里的，皮肤保持原样，
    /// 不因一次连不上就把皮肤清掉。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rotated_authlib_refresh_keeps_skin_when_profile_is_unavailable() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "accessToken": "rotated", "clientToken": "cli",
                "selectedProfile": { "id": ROTATED_PROFILE_DOWN, "name": "HeroRenamed" }
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/sessionserver/session/minecraft/profile/{ROTATED_PROFILE_DOWN}"
            )))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let info = AuthServerInfo {
            api_root: format!("{}/", server.uri()),
            server_name: "Petal Skin".into(),
            host: "127.0.0.1".into(),
        };
        let skin = SkinRef {
            url: "https://skins.example/hero.png".into(),
            model: SkinModel::Slim,
        };
        petalfall
            .store_login(authlib_account(
                &info,
                "hero@example.com",
                "acc".into(),
                "cli".into(),
                GameProfile {
                    id: ROTATED_PROFILE_DOWN.into(),
                    name: "Hero".into(),
                },
                Some(skin.clone()),
            ))
            .unwrap();

        let refreshed = petalfall
            .refresh_account(ROTATED_PROFILE_DOWN)
            .await
            .unwrap();
        assert_eq!(refreshed.name, "HeroRenamed");
        assert_eq!(refreshed.skin, Some(skin), "档案取不到时皮肤不该被清掉");
        let AccountCredentials::AuthlibInjector(creds) = &refreshed.credentials else {
            panic!("应仍是外置账户：{:?}", refreshed.credentials);
        };
        assert_eq!(creds.access_token, "rotated");
        let stored = petalfall_at(tmp.path())
            .find_account(ROTATED_PROFILE_DOWN)
            .unwrap()
            .unwrap();
        assert_eq!(stored, refreshed);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn authlib_valid_token_records_verification_time() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let info = AuthServerInfo {
            api_root: format!("{}/", server.uri()),
            server_name: "Petal Skin".into(),
            host: "127.0.0.1".into(),
        };
        let mut account = authlib_account(
            &info,
            "hero@example.com",
            "acc".into(),
            "cli".into(),
            GameProfile {
                id: HERO.into(),
                name: "Hero".into(),
            },
            None,
        );
        account.last_verified_at = Some(1);
        let account = petalfall.store_login(account).unwrap();

        let checked = petalfall.ensure_account_fresh(&account).await.unwrap();
        assert!(checked.last_verified_at.unwrap() > 1);
        assert_eq!(
            petalfall_at(tmp.path())
                .find_account(HERO)
                .unwrap()
                .unwrap()
                .last_verified_at,
            checked.last_verified_at
        );
    }

    const SYNCED_AT_LAUNCH: &str = "9999999999999999cccccccccccccccc";
    const SYNC_ONCE: &str = "aaaaaaaaaaaaaaaa1111111111111111";

    /// 等下一条账户变更通知，交回 uuid。
    async fn next_change(changes: &mut tokio::sync::broadcast::Receiver<String>) -> String {
        tokio::time::timeout(Duration::from_secs(15), changes.recv())
            .await
            .expect("15 秒内没收到账户变更通知")
            .expect("门面还在，通知通道不会关闭")
    }

    fn no_change(changes: &mut tokio::sync::broadcast::Receiver<String>) {
        assert_eq!(
            changes.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty),
            "不该有账户变更通知"
        );
    }

    /// 会话服务器上 `uuid` 的档案：名字 HeroRenamed，细臂皮肤 [`renamed_skin`]。
    fn renamed_profile(uuid: &str) -> ResponseTemplate {
        let textures = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            json!({ "textures": { "SKIN": {
                "url": "https://skins.example/renamed.png", "metadata": { "model": "slim" }
            } } })
            .to_string(),
        );
        ResponseTemplate::new(200).set_body_json(json!({
            "id": uuid, "name": "HeroRenamed",
            "properties": [ { "name": "textures", "value": textures } ]
        }))
    }

    fn renamed_skin() -> SkinRef {
        SkinRef {
            url: "https://skins.example/renamed.png".into(),
            model: SkinModel::Slim,
        }
    }

    /// 存一个外置账户（名字 Hero，登录时没取到皮肤），校验接口一律判令牌有效。
    async fn authlib_still_valid(
        server: &MockServer,
        petalfall: &Petalfall,
        uuid: &str,
    ) -> Account {
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(ResponseTemplate::new(204))
            .mount(server)
            .await;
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
                    id: uuid.into(),
                    name: "Hero".into(),
                },
                None,
            ))
            .unwrap()
    }

    /// 等这个账户的后台档案同步跑完（登记注销）。
    async fn until_profile_synced(petalfall: &Petalfall, uuid: &str) {
        let key = petalfall.gate_key(uuid);
        tokio::time::timeout(Duration::from_secs(15), async {
            while PROFILE_SYNCS.lock().unwrap().contains(&key) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("15 秒内后台档案同步没有跑完");
    }

    /// 后台提前续期与启动前的续期改写了账户记录就通知；订阅在门面上、续期跑在它的克隆（快照）上也收得到。没联网的
    /// （令牌还有余量）与界面自己发起的手动刷新不通知。删掉 renew_ahead_now 里的通知，第一段即挂；删掉
    /// ensure_account_fresh_now 里的，最后一段即挂。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn background_and_launch_renewals_notify_but_manual_refresh_does_not() {
        let server = MockServer::start().await;
        mount_full_login(&server, 200).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        let mut changes = petalfall.subscribe_account_changes();
        let snapshot = petalfall.clone();
        snapshot
            .store_login(microsoft_expiring_in(JUST_INSIDE))
            .unwrap();

        assert!(matches!(
            snapshot.renew_current_ahead().await.unwrap(),
            AheadOutcome::Renewed(_)
        ));
        assert_eq!(next_change(&mut changes).await, MS_UUID);
        assert_eq!(
            snapshot.renew_current_ahead().await.unwrap(),
            AheadOutcome::NotNeeded
        );
        no_change(&mut changes);

        // 令牌还有效的启动不联网，记录没动。
        let valid = snapshot.find_account(MS_UUID).unwrap().unwrap();
        snapshot.ensure_account_fresh(&valid).await.unwrap();
        no_change(&mut changes);

        // 账户页的手动刷新：界面做完自己重读。
        snapshot.refresh_account(MS_UUID).await.unwrap();
        no_change(&mut changes);

        let expired = snapshot
            .update_credential_account(MS_UUID, |stored| {
                if let AccountCredentials::Microsoft(creds) = &mut stored.credentials {
                    creds.minecraft_expires_at = Some(1);
                }
            })
            .unwrap();
        let renewed = snapshot.ensure_account_fresh(&expired).await.unwrap();
        assert_eq!(renewed.name, "PetalPlayer");
        assert_eq!(next_change(&mut changes).await, MS_UUID);
        no_change(&mut changes);
    }

    /// 后台提前续期被判定要重新登录：账户落成失效，界面要跟着显示，同样通知。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn background_renewal_that_expires_the_account_notifies() {
        let server = MockServer::start().await;
        mount_full_login(&server, 400).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        petalfall
            .store_login(microsoft_expiring_in(JUST_INSIDE))
            .unwrap();
        let mut changes = petalfall.subscribe_account_changes();

        let err = petalfall.renew_current_ahead().await.unwrap_err();
        assert!(
            matches!(err, CoreError::Auth(AuthError::ReloginRequired)),
            "得到 {err:?}"
        );
        assert_eq!(next_change(&mut changes).await, MS_UUID);
        assert_eq!(
            petalfall.find_account(MS_UUID).unwrap().unwrap().status,
            AccountStatus::Expired
        );
    }

    /// 外置令牌在启动时校验有效：启动不等档案，档案在后台取回后写回名字与皮肤并通知。只改名字与皮肤：同步期间
    /// 账户被判了失效，取回档案也不把它改回正常。把后台同步改回在启动路径上等着，启动卡在扣着的档案上，第一段
    /// 即挂；把它整个去掉，等不到档案请求。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn valid_authlib_launch_syncs_the_profile_without_waiting_for_it() {
        let server = MockServer::start().await;
        let (reply, mut gate) = hold(renamed_profile(SYNCED_AT_LAUNCH));
        Mock::given(method("GET"))
            .and(path(format!(
                "/sessionserver/session/minecraft/profile/{SYNCED_AT_LAUNCH}"
            )))
            .respond_with(reply)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let account = authlib_still_valid(&server, &petalfall, SYNCED_AT_LAUNCH).await;
        let mut changes = petalfall.subscribe_account_changes();

        let checked = tokio::time::timeout(
            Duration::from_secs(15),
            petalfall.ensure_account_fresh(&account),
        )
        .await
        .expect("启动不该等后台的档案同步")
        .unwrap();
        assert_eq!((checked.name.as_str(), &checked.skin), ("Hero", &None));
        // 启动这一程记下了验证时刻，先通知一次。
        assert_eq!(next_change(&mut changes).await, SYNCED_AT_LAUNCH);

        gate.arrived().await;
        petalfall
            .update_credential_account(SYNCED_AT_LAUNCH, |stored| {
                stored.status = AccountStatus::Expired;
            })
            .unwrap();
        gate.release();
        assert_eq!(next_change(&mut changes).await, SYNCED_AT_LAUNCH);
        let stored = petalfall_at(tmp.path())
            .find_account(SYNCED_AT_LAUNCH)
            .unwrap()
            .unwrap();
        assert_eq!(stored.name, "HeroRenamed");
        assert_eq!(stored.skin, Some(renamed_skin()));
        assert_eq!(
            stored.status,
            AccountStatus::Expired,
            "后台同步不该把失效改回正常"
        );
        assert_eq!(stored.credentials, account.credentials);
    }

    /// 同一个账户的后台档案同步不叠加：前一份还没回来时再触发，不另发请求；回来之后再触发照常发。取回的档案与库里
    /// 一样（名字与皮肤都没变）时不通知。去掉 PROFILE_SYNCS 的登记，前一份还在路上时会再发一个档案请求，本用例即挂；
    /// 档案没变也通知的话，最后一处即挂。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn background_profile_syncs_do_not_stack_and_unchanged_profiles_stay_quiet() {
        let server = MockServer::start().await;
        let (reply, mut gate) = hold(renamed_profile(SYNC_ONCE));
        let profile_path = format!("/sessionserver/session/minecraft/profile/{SYNC_ONCE}");
        Mock::given(method("GET"))
            .and(path(profile_path.as_str()))
            .respond_with(reply)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        authlib_still_valid(&server, &petalfall, SYNC_ONCE).await;
        let api_root = format!("{}/", server.uri());
        let mut changes = petalfall.subscribe_account_changes();
        let profile_requests = || async {
            server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .filter(|r| r.url.path() == profile_path)
                .count()
        };

        petalfall.sync_authlib_profile_in_background(&api_root, SYNC_ONCE);
        gate.arrived().await;
        petalfall.sync_authlib_profile_in_background(&api_root, SYNC_ONCE);
        gate.release();
        assert_eq!(next_change(&mut changes).await, SYNC_ONCE);
        until_profile_synced(&petalfall, SYNC_ONCE).await;
        assert_eq!(profile_requests().await, 1);
        assert_eq!(
            petalfall.find_account(SYNC_ONCE).unwrap().unwrap().name,
            "HeroRenamed"
        );
        no_change(&mut changes);

        petalfall.sync_authlib_profile_in_background(&api_root, SYNC_ONCE);
        gate.arrived().await;
        gate.release();
        until_profile_synced(&petalfall, SYNC_ONCE).await;
        assert_eq!(profile_requests().await, 2);
        no_change(&mut changes);
    }

    /// 等到 mock 服务器收到发往 `endpoint` 的请求。
    async fn until_requested(server: &MockServer, endpoint: &str) {
        tokio::time::timeout(Duration::from_secs(15), async {
            while !server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .any(|r| r.url.path() == endpoint)
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("15 秒内没等到 {endpoint} 的请求"));
    }

    /// 续期闸只管同一份凭据库里的同一个账户：另一个数据目录里 uuid 相同的续期不该排在它后面。
    /// 闸只按 uuid 取的话，这里的第二次续期要等第一次的 30 秒走完。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn renewals_in_different_data_dirs_do_not_queue_behind_each_other() {
        let slow = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
            .mount(&slow)
            .await;
        let quick = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": "invalid_grant", "error_description": "refresh token 已失效"
            })))
            .mount(&quick)
            .await;
        let (slow_dir, quick_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let held = petalfall_at(slow_dir.path()).with_msa_endpoints(msa_endpoints(&slow));
        let other = petalfall_at(quick_dir.path()).with_msa_endpoints(msa_endpoints(&quick));
        let stale = Account::new(
            SHARED_UUID,
            "PetalPlayer",
            AccountCredentials::Microsoft(MicrosoftCredentials {
                refresh_token: "old-refresh".into(),
                minecraft_token: None,
                minecraft_expires_at: None,
            }),
        );
        held.store_login(stale.clone()).unwrap();
        other.store_login(stale.clone()).unwrap();

        let holder = {
            let stale = stale.clone();
            tokio::spawn(async move { held.ensure_account_fresh(&stale).await })
        };
        until_requested(&slow, "/token").await;
        let err = tokio::time::timeout(Duration::from_secs(10), other.ensure_account_fresh(&stale))
            .await
            .expect("另一个数据目录的续期被这道闸挡住了")
            .unwrap_err();
        assert!(matches!(err, CoreError::Auth(AuthError::ReloginRequired)));
        holder.abort();
    }

    /// 外置刷新一成功旧令牌就作废了，新令牌不能等档案查完才落盘：档案接口慢或连不上时要退避好一阵，
    /// 这段时间关掉启动器，新令牌就丢了，账户只能重新登录。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rotated_authlib_token_is_stored_before_the_profile_lookup() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "accessToken": "rotated", "clientToken": "cli",
                "selectedProfile": { "id": HERO, "name": "Hero" }
            })))
            .mount(&server)
            .await;
        let profile = format!("/sessionserver/session/minecraft/profile/{HERO}");
        Mock::given(method("GET"))
            .and(path(profile.as_str()))
            .respond_with(ResponseTemplate::new(204).set_delay(Duration::from_secs(30)))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let info = AuthServerInfo {
            api_root: format!("{}/", server.uri()),
            server_name: "Petal Skin".into(),
            host: "127.0.0.1".into(),
        };
        let stale = petalfall
            .store_login(authlib_account(
                &info,
                "hero@example.com",
                "stale".into(),
                "cli".into(),
                GameProfile {
                    id: HERO.into(),
                    name: "Hero".into(),
                },
                None,
            ))
            .unwrap();

        let renewal = {
            let petalfall = petalfall.clone();
            tokio::spawn(async move { petalfall.ensure_account_fresh(&stale).await })
        };
        until_requested(&server, &profile).await;
        let stored = petalfall.find_account(HERO).unwrap().unwrap();
        assert_eq!(stored_authlib_token(&stored), "rotated");
        assert_eq!(stored.status, AccountStatus::Ok);
        renewal.abort();
    }

    /// 微软账户凭据里的 refresh token。
    fn stored_refresh_token(account: &Account) -> &str {
        match &account.credentials {
            AccountCredentials::Microsoft(c) => &c.refresh_token,
            other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
        }
    }

    /// 发往令牌端点的请求体，按到达顺序。
    async fn token_requests(server: &MockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path() == "/token")
            .map(|r| String::from_utf8_lossy(&r.body).into_owned())
            .collect()
    }

    /// 令牌端点已经换出新的 refresh token，令牌链后面的步骤才撞上服务故障：新令牌不能跟着丢。
    /// 服务端可能已让旧令牌作废，下一次续期还拿旧的去换，账户就成了要重新登录。
    /// 把这一步的写回删掉，本用例即挂。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rotated_refresh_token_survives_an_outage_further_down_the_chain() {
        let server = MockServer::start().await;
        let rotated = ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "rotated-refresh", "expires_in": 3600
        }));
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(rotated.clone())
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/xbl"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        let mut stale = Account::new(
            MS_UUID,
            "PetalPlayer",
            AccountCredentials::Microsoft(MicrosoftCredentials {
                refresh_token: "old-refresh".into(),
                minecraft_token: Some("OLD-MC".into()),
                minecraft_expires_at: Some(1),
            }),
        );
        stale.last_verified_at = Some(7);
        let stale = petalfall.store_login(stale).unwrap();

        let err = petalfall.ensure_account_fresh(&stale).await.unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::Auth(AuthError::ServiceUnavailable {
                    step: "XBL 认证",
                    status: 503
                })
            ),
            "{err:?}"
        );
        let stored = petalfall_at(tmp.path())
            .find_account(MS_UUID)
            .unwrap()
            .unwrap();
        assert_eq!(stored_refresh_token(&stored), "rotated-refresh");
        // 这次续期没走完，除了换下来的令牌，账户别的都不算数。
        match &stored.credentials {
            AccountCredentials::Microsoft(c) => {
                assert_eq!(c.minecraft_token.as_deref(), Some("OLD-MC"));
                assert_eq!(c.minecraft_expires_at, Some(1));
            }
            other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
        }
        assert_eq!(stored.status, AccountStatus::Ok);
        assert_eq!(stored.last_verified_at, Some(7));

        // 服务恢复后的下一次续期拿的是新令牌；响应这次换成不重试的拒绝，用例不必再等一轮退避。
        server.reset().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(rotated)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/xbl"))
            .respond_with(ResponseTemplate::new(400))
            .mount(&server)
            .await;
        petalfall.ensure_account_fresh(&stale).await.unwrap_err();
        let requests = token_requests(&server).await;
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert!(
            requests[0].contains("refresh_token=rotated-refresh"),
            "{requests:?}"
        );
    }

    /// 等令牌端点回音的时候用户重新登录了同一个账户：库里那份比这次换出来的新，不能被盖回去。
    /// 把写回前「库里还是换出它的那一份」这一判断去掉，本用例即挂。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rotated_refresh_token_does_not_overwrite_a_fresh_relogin() {
        let server = MockServer::start().await;
        let (reply, mut gate) = hold(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "rotated-refresh",
            "expires_in": 3600
        })));
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(reply)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/xbl"))
            .respond_with(ResponseTemplate::new(400))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        let ms_account = |refresh: &str| {
            Account::new(
                MS_UUID,
                "PetalPlayer",
                AccountCredentials::Microsoft(MicrosoftCredentials {
                    refresh_token: refresh.into(),
                    minecraft_token: None,
                    minecraft_expires_at: None,
                }),
            )
        };
        let stale = petalfall.store_login(ms_account("old-refresh")).unwrap();

        // 新登录落盘之后才放令牌端点回话，换出来的令牌一定晚于新凭据。
        let relogin = async {
            gate.arrived().await;
            let petalfall = petalfall.clone();
            let fresh = ms_account("new-refresh");
            let stored = tokio::task::spawn_blocking(move || petalfall.store_login(fresh))
                .await
                .unwrap()
                .unwrap();
            gate.release();
            stored
        };
        let (refreshed, _) = tokio::join!(petalfall.ensure_account_fresh(&stale), relogin);
        refreshed.unwrap_err();

        let stored = petalfall_at(tmp.path())
            .find_account(MS_UUID)
            .unwrap()
            .unwrap();
        assert_eq!(stored_refresh_token(&stored), "new-refresh");
    }

    /// 等到库里的账户满足 `done`，超时即失败。续期在后台跑完落盘，调用方那时早已返回。
    async fn until_stored(
        data_dir: &std::path::Path,
        uuid: &str,
        done: impl Fn(&Account) -> bool,
    ) -> Account {
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            let stored = petalfall_at(data_dir).find_account(uuid).unwrap().unwrap();
            if done(&stored) {
                return stored;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "15 秒内续出的凭据没有写进凭据库：{:?}",
                stored.credentials
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn stored_authlib_token(account: &Account) -> &str {
        match &account.credentials {
            AccountCredentials::AuthlibInjector(c) => &c.access_token,
            other => panic!("期望外置凭据，得到 {other:?}"),
        }
    }

    /// 外置令牌的刷新请求已经发出、回音还没到时启动被放弃：命令层在取消宽限期满后直接丢掉启动的
    /// future。服务器这边旧令牌已经作废，新令牌要是跟着被丢掉，账户就只能重新登录。续期放进独立任务
    /// 之后，丢掉的只是等待，新令牌照样写进凭据库。把续期挪回调用方的 future 里，本用例即挂。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn abandoned_launch_still_persists_the_rotated_authlib_token() {
        let server = MockServer::start().await;
        mount_yggdrasil(&server, json!({})).await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
            })))
            .mount(&server)
            .await;
        let (reply, mut gate) = hold(ResponseTemplate::new(200).set_body_json(json!({
            "accessToken": "rotated", "clientToken": "cli",
            "selectedProfile": { "id": ABANDONED_LAUNCH, "name": "Hero" }
        })));
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .and(body_partial_json(json!({ "accessToken": "stale" })))
            .respond_with(reply)
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let info = AuthServerInfo {
            api_root: format!("{}/", server.uri()),
            server_name: "Petal Skin".into(),
            host: "127.0.0.1".into(),
        };
        let account = petalfall
            .store_login(authlib_account(
                &info,
                "hero@example.com",
                "stale".into(),
                "cli".into(),
                GameProfile {
                    id: ABANDONED_LAUNCH.into(),
                    name: "Hero".into(),
                },
                None,
            ))
            .unwrap();

        let launch = {
            let petalfall = petalfall.clone();
            tokio::spawn(async move { petalfall.ensure_account_fresh(&account).await })
        };
        gate.arrived().await;
        launch.abort();
        assert!(launch.await.unwrap_err().is_cancelled());
        gate.release();

        let stored = until_stored(tmp.path(), ABANDONED_LAUNCH, |a| {
            stored_authlib_token(a) != "stale"
        })
        .await;
        assert_eq!(stored_authlib_token(&stored), "rotated");
        assert_eq!(stored.status, AccountStatus::Ok);
    }

    /// 启动在微软令牌链续期途中被取消（令牌端点已经轮换了 refresh token，XBL 还没回音）：调用方立刻以
    /// 取消返回，续期在后台走完令牌链，轮换后的 refresh token 照样写进凭据库。原先取消令牌一路挂到
    /// 令牌链上，链在半途停下，轮换出的 refresh token 跟着丢了。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelled_launch_still_persists_the_rotated_microsoft_refresh_token() {
        let server = MockServer::start().await;
        mount_full_login(&server, 200).await;
        // 扣住 XBL 的回音：取消落在令牌端点轮换之后、整条链跑完之前。
        let (reply, mut gate) = hold(ResponseTemplate::new(200).set_body_json(json!({
            "Token": "xbl", "DisplayClaims": { "xui": [ { "uhs": "theuhs" } ] }
        })));
        Mock::given(method("POST"))
            .and(path("/xbl"))
            .respond_with(reply)
            .with_priority(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let token = crate::CancellationToken::new();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
        let stale = petalfall
            .store_login(Account::new(
                MS_UUID,
                "PetalPlayer",
                AccountCredentials::Microsoft(MicrosoftCredentials {
                    refresh_token: "old-refresh".into(),
                    minecraft_token: Some("OLD-MC".into()),
                    minecraft_expires_at: Some(1),
                }),
            ))
            .unwrap();

        let launch = {
            let snapshot = petalfall.clone().with_cancel(token.clone());
            tokio::spawn(async move { snapshot.ensure_account_fresh(&stale).await })
        };
        gate.arrived().await;
        token.cancel();
        // XBL 的回音还扣着：调用方要是在等续期跑完，这里永远等不到。
        let returned = tokio::time::timeout(Duration::from_secs(15), launch)
            .await
            .expect("取消后调用方应立刻返回，不等续期跑完")
            .unwrap();
        assert!(
            returned.as_ref().is_err_and(CoreError::is_cancelled),
            "{returned:?}"
        );
        gate.release();

        // 新 refresh token 一到手就写回了，这里要等到整条链跑完。
        let stored = until_stored(tmp.path(), MS_UUID, |a| {
            matches!(&a.credentials, AccountCredentials::Microsoft(c) if c.minecraft_token.as_deref() == Some("MC-TOKEN"))
        })
        .await;
        assert_eq!(stored_refresh_token(&stored), "rotated-refresh");
    }

    /// 手动刷新被取消也一样：外置令牌刷新发出后调用方立刻以取消返回，新令牌照样落盘。
    /// 已经取消了才来的续期压根不发请求。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelled_manual_refresh_still_persists_and_precancelled_one_sends_nothing() {
        let server = MockServer::start().await;
        mount_yggdrasil(&server, json!({})).await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
            })))
            .mount(&server)
            .await;
        let (reply, mut gate) = hold(ResponseTemplate::new(200).set_body_json(json!({
            "accessToken": "rotated", "clientToken": "cli",
            "selectedProfile": { "id": CANCELLED_REFRESH, "name": "Hero" }
        })));
        Mock::given(method("POST"))
            .and(path("/authserver/refresh"))
            .respond_with(reply)
            .expect(1)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let info = AuthServerInfo {
            api_root: format!("{}/", server.uri()),
            server_name: "Petal Skin".into(),
            host: "127.0.0.1".into(),
        };
        petalfall
            .store_login(authlib_account(
                &info,
                "hero@example.com",
                "stale".into(),
                "cli".into(),
                GameProfile {
                    id: CANCELLED_REFRESH.into(),
                    name: "Hero".into(),
                },
                None,
            ))
            .unwrap();

        let precancelled = crate::CancellationToken::new();
        precancelled.cancel();
        let err = petalfall
            .clone()
            .with_cancel(precancelled)
            .refresh_account(CANCELLED_REFRESH)
            .await
            .unwrap_err();
        assert!(err.is_cancelled(), "{err:?}");
        assert!(server.received_requests().await.unwrap().is_empty());

        let token = crate::CancellationToken::new();
        let refresh = {
            let snapshot = petalfall.clone().with_cancel(token.clone());
            tokio::spawn(async move { snapshot.refresh_account(CANCELLED_REFRESH).await })
        };
        gate.arrived().await;
        token.cancel();
        // 刷新的回音还扣着：调用方要是在等它，这里永远等不到。
        let returned = tokio::time::timeout(Duration::from_secs(15), refresh)
            .await
            .expect("取消后调用方应立刻返回")
            .unwrap();
        assert!(
            returned.as_ref().is_err_and(CoreError::is_cancelled),
            "{returned:?}"
        );
        gate.release();
        let stored = until_stored(tmp.path(), CANCELLED_REFRESH, |a| {
            stored_authlib_token(a) != "stale"
        })
        .await;
        assert_eq!(stored_authlib_token(&stored), "rotated");
    }

    /// 删掉最后一个凭据账户后，当前账户必须回落到还留着的离线号；凭据库里还有别的账户时，
    /// 选中权留在凭据库。把 remove_account 里那段回落删掉，本用例即挂。
    #[test]
    fn removing_the_last_credential_account_hands_the_selection_back_to_offline() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let offline = petalfall.add_offline_account("Alex", None).unwrap();

        let credential_account = |uuid: &str, name: &str| {
            petalfall
                .store_login(Account::new(
                    uuid,
                    name,
                    AccountCredentials::Microsoft(MicrosoftCredentials {
                        refresh_token: "r".into(),
                        minecraft_token: Some("MC".into()),
                        minecraft_expires_at: Some(u64::MAX),
                    }),
                ))
                .unwrap()
        };
        let first = credential_account(MS_UUID, "PetalPlayer");
        let second = credential_account("fedcba9876543210fedcba9876543210", "PetalBackup");

        petalfall.remove_account(&second.uuid).unwrap();
        let after_first_removal = petalfall.current_account().unwrap().unwrap();
        assert_eq!(after_first_removal.uuid, first.uuid);

        petalfall.remove_account(&first.uuid).unwrap();
        let restarted = petalfall_at(tmp.path());
        let current = restarted
            .current_account()
            .unwrap()
            .expect("删掉最后一个凭据账户后，剩下的离线账户必须接手当前账户");
        assert_eq!(current.uuid, offline.uuid);
        assert_eq!(current.account_type, AccountType::Offline);
    }

    /// 数据目录里留存下来的坏凭据库，按文件名排序。
    fn preserved_credentials(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let prefix = format!("{CREDENTIALS_FILE}{BROKEN_SUFFIX}");
        let mut found: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(&prefix))
            })
            .collect();
        found.sort();
        found
    }

    /// 三种读不出来的凭据库：空文件、随机字节（换了机器或 Windows 用户后的密文在这台机器上就是这样）、
    /// 能解密但解出来不是账户库。
    fn unreadable_credential_files(dir: &std::path::Path) -> Vec<(&'static str, Vec<u8>)> {
        use petalfall_auth::CredentialStore as _;
        let mut noise = vec![0u8; fastrand::usize(1..=512)];
        fastrand::fill(&mut noise);
        let foreign = dir.join("foreign.bin");
        petalfall_auth::DpapiCredentialStore::at(&foreign)
            .save(br#"{"accounts": "not-a-list"}"#)
            .unwrap();
        let not_a_database = std::fs::read(&foreign).unwrap();
        std::fs::remove_file(&foreign).unwrap();
        vec![
            ("空文件", Vec::new()),
            ("随机字节", noise),
            ("不是账户库", not_a_database),
        ]
    }

    /// credentials.bin 解不开或解出来不是账户库时，整个账户系统不能跟着不可用：原文件逐字节原样改名留存，
    /// 按空凭据库继续，离线账户照常列出、仍是当前账户，之后登录照常写进新的凭据库，留存的文件不受影响。
    /// 把 open_credentials 里的留存处置去掉，列账户就报错，本用例即挂。
    #[test]
    fn unreadable_credential_store_is_preserved_and_accounts_keep_working() {
        let scratch = tempfile::tempdir().unwrap();
        for (case, garbage) in unreadable_credential_files(scratch.path()) {
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let steve = petalfall.add_offline_account("Steve", None).unwrap();
            let credentials = tmp.path().join(CREDENTIALS_FILE);
            std::fs::write(&credentials, &garbage).unwrap();

            let listed: Vec<_> = petalfall
                .accounts()
                .unwrap_or_else(|err| panic!("{case}：凭据库读不出来时离线账户也列不出：{err}"))
                .into_iter()
                .map(|a| a.uuid)
                .collect();
            assert_eq!(listed, std::slice::from_ref(&steve.uuid), "{case}");
            assert_eq!(
                petalfall.current_account().unwrap().unwrap().uuid,
                steve.uuid,
                "{case}"
            );
            assert!(!credentials.exists(), "{case}：坏文件应已改名挪开");
            let preserved = preserved_credentials(tmp.path());
            assert_eq!(preserved.len(), 1, "{case}：只留存一份：{preserved:?}");
            assert_eq!(std::fs::read(&preserved[0]).unwrap(), garbage, "{case}");

            petalfall
                .store_login(Account::new(
                    MS_UUID,
                    "PetalPlayer",
                    AccountCredentials::Microsoft(MicrosoftCredentials {
                        refresh_token: "after-recovery".into(),
                        minecraft_token: None,
                        minecraft_expires_at: None,
                    }),
                ))
                .unwrap();
            let restarted = petalfall_at(tmp.path());
            let stored = restarted.find_account(MS_UUID).unwrap().expect(case);
            match &stored.credentials {
                AccountCredentials::Microsoft(c) => {
                    assert_eq!(c.refresh_token, "after-recovery", "{case}")
                }
                other => panic!("{case}：期望 Microsoft 凭据，得到 {other:?}"),
            }
            assert_eq!(restarted.accounts().unwrap().len(), 2, "{case}");
            assert_eq!(preserved_credentials(tmp.path()), preserved, "{case}");
            assert_eq!(std::fs::read(&preserved[0]).unwrap(), garbage, "{case}");
        }
    }

    /// 启动提示要的经过：留存路径与原因。不论是这次查询先碰上坏文件，还是账户列表先碰上，经过都在，
    /// 且只处置一次；之后再查还是同一份。去掉留存表的登记，本用例即挂。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn credential_recoveries_report_the_preserved_file_once() {
        let scratch = tempfile::tempdir().unwrap();
        for (case, garbage) in unreadable_credential_files(scratch.path()) {
            for listed_first in [false, true] {
                let tmp = tempfile::tempdir().unwrap();
                let petalfall = petalfall_at(tmp.path());
                assert!(petalfall.credential_recoveries().await.unwrap().is_empty());
                std::fs::write(tmp.path().join(CREDENTIALS_FILE), &garbage).unwrap();
                if listed_first {
                    assert!(petalfall.accounts().unwrap().is_empty(), "{case}");
                }

                let recoveries = petalfall.credential_recoveries().await.unwrap();
                let preserved = preserved_credentials(tmp.path());
                assert_eq!(preserved.len(), 1, "{case}");
                assert_eq!(recoveries.len(), 1, "{case}：{recoveries:?}");
                assert_eq!(recoveries[0].preserved, preserved[0], "{case}");
                let name = preserved[0].file_name().unwrap().to_str().unwrap();
                let stamp = name
                    .strip_prefix(&format!("{CREDENTIALS_FILE}{BROKEN_SUFFIX}"))
                    .unwrap();
                assert!(
                    stamp.len() == 15
                        && stamp.as_bytes()[8] == b'-'
                        && stamp.chars().filter(char::is_ascii_digit).count() == 14,
                    "{case}：留存名应带 YYYYMMDD-HHMMSS 的本地时间：{name}"
                );
                let expected_reason = if case == "不是账户库" {
                    "凭据反序列化失败"
                } else {
                    "Windows DPAPI 解密失败"
                };
                assert!(
                    recoveries[0].error.starts_with(expected_reason),
                    "{case}：{}",
                    recoveries[0].error
                );
                if case == "不是账户库" {
                    assert!(
                        recoveries[0].error.contains("line 1"),
                        "原因链里应带 JSON 的行列：{}",
                        recoveries[0].error
                    );
                }

                assert_eq!(petalfall.credential_recoveries().await.unwrap(), recoveries);
                assert_eq!(preserved_credentials(tmp.path()), preserved);
            }
        }
    }

    /// 留存名已被占用（同一秒里又坏了一次）：另取 `-2`、`-3`，先前那几份不被顶掉。Windows 上的
    /// rename 会直接覆盖已存在的目标，去掉占用检查本用例即挂。
    #[test]
    fn preserving_never_overwrites_an_earlier_copy() {
        use chrono::TimeZone;
        let tmp = tempfile::tempdir().unwrap();
        let credentials = tmp.path().join(CREDENTIALS_FILE);
        let at = chrono::Local
            .with_ymd_and_hms(2026, 6, 15, 12, 34, 56)
            .unwrap();
        let named = |suffix: &str| {
            tmp.path().join(format!(
                "{CREDENTIALS_FILE}{BROKEN_SUFFIX}20260615-123456{suffix}"
            ))
        };

        for (attempt, suffix) in ["", "-2", "-3"].into_iter().enumerate() {
            std::fs::write(&credentials, format!("broken {attempt}")).unwrap();
            let preserved = preserve_unreadable_credentials_at(&credentials, at).unwrap();
            assert_eq!(preserved, named(suffix));
            assert!(!credentials.exists(), "凭据库应已挪走");
        }

        for (attempt, suffix) in ["", "-2", "-3"].into_iter().enumerate() {
            assert_eq!(
                std::fs::read_to_string(named(suffix)).unwrap(),
                format!("broken {attempt}"),
                "留存 {suffix:?} 被后来的那份顶掉了"
            );
        }
    }

    /// 读文件本身失败（这里是同名目录占着凭据库的位置）不是坏文件：照实报错，什么都不挪。
    #[test]
    fn credential_store_that_cannot_be_read_is_reported_not_moved() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let credentials = tmp.path().join(CREDENTIALS_FILE);
        std::fs::create_dir(&credentials).unwrap();
        let err = petalfall.accounts().unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::Auth(AuthError::Base(petalfall_base::Error::Io { .. }))
            ),
            "{err:?}"
        );
        assert!(credentials.is_dir());
        assert!(preserved_credentials(tmp.path()).is_empty());
    }

    /// 当前账户原是凭据库里的账户：留存后没有当前账户，不擅自换成离线号。换了的话，下次点启动就用离线号
    /// 进了游戏，多人服务器进不去还不知道为什么；没有当前账户时启动会先让用户选。
    #[test]
    fn recovery_does_not_hand_the_selection_to_an_offline_account() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let offline = petalfall.add_offline_account("Alex", None).unwrap();
        petalfall
            .store_login(Account::new(
                MS_UUID,
                "PetalPlayer",
                AccountCredentials::Microsoft(MicrosoftCredentials {
                    refresh_token: "r".into(),
                    minecraft_token: None,
                    minecraft_expires_at: None,
                }),
            ))
            .unwrap();
        assert_eq!(petalfall.current_account().unwrap().unwrap().uuid, MS_UUID);
        std::fs::write(tmp.path().join(CREDENTIALS_FILE), b"moved from another PC").unwrap();

        assert!(petalfall.current_account().unwrap().is_none());
        let listed: Vec<_> = petalfall
            .accounts()
            .unwrap()
            .into_iter()
            .map(|a| a.uuid)
            .collect();
        assert_eq!(listed, [offline.uuid]);
    }

    /// 并发读改写不丢更新：多个线程同时往库里加不同账户，最后一个都不能少。
    /// 把账户库锁去掉，后写的整库覆盖会吞掉先写的那几条，本用例即挂。
    #[test]
    fn concurrent_logins_do_not_lose_each_other() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        std::thread::scope(|scope| {
            for i in 0..8u8 {
                let petalfall = petalfall.clone();
                scope.spawn(move || {
                    petalfall
                        .store_login(Account::new(
                            format!("{i:032x}"),
                            format!("P{i}"),
                            AccountCredentials::Microsoft(MicrosoftCredentials {
                                refresh_token: "r".into(),
                                minecraft_token: None,
                                minecraft_expires_at: None,
                            }),
                        ))
                        .unwrap();
                });
            }
        });
        assert_eq!(petalfall_at(tmp.path()).accounts().unwrap().len(), 8);
    }

    // ---- 披风写回 ----

    const FIRST_CAPE: &str = "https://skins.example/first-cape.png";
    const SECOND_CAPE: &str = "https://skins.example/second-cape.png";
    const CAPE_ONLY: &str = "bbbbbbbbbbbbbbbb2222222222222222";

    fn cape_ref(url: &str) -> Option<petalfall_auth::CapeRef> {
        Some(petalfall_auth::CapeRef { url: url.into() })
    }

    /// 正版档案：启用的披风地址是 `active`（None 为一件都没启用），另有一件拥有但没穿的。
    fn microsoft_profile_with_cape(active: Option<&str>) -> ResponseTemplate {
        let mut capes = vec![json!({
            "id": "spare", "state": "INACTIVE", "url": "https://skins.example/spare-cape.png"
        })];
        if let Some(url) = active {
            capes.push(json!({ "id": "worn", "state": "ACTIVE", "url": url, "alias": "Worn" }));
        }
        ResponseTemplate::new(200).set_body_json(json!({
            "id": MS_UUID, "name": "PetalPlayer",
            "skins": [ { "id": "s", "state": "ACTIVE",
                "url": "http://textures.minecraft.net/texture/abc", "variant": "SLIM" } ],
            "capes": capes
        }))
    }

    /// 外置会话档案：名字 Hero，皮肤与披风按给的地址，None 为没有。
    fn hero_profile(id: &str, skin: Option<&str>, cape: Option<&str>) -> ResponseTemplate {
        let mut textures = serde_json::Map::new();
        if let Some(url) = skin {
            textures.insert("SKIN".to_owned(), json!({ "url": url }));
        }
        if let Some(url) = cape {
            textures.insert("CAPE".to_owned(), json!({ "url": url }));
        }
        let value = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            json!({ "textures": textures }).to_string(),
        );
        ResponseTemplate::new(200).set_body_json(json!({
            "id": id, "name": "Hero",
            "properties": [ { "name": "textures", "value": value } ]
        }))
    }

    /// 正版登录写入档案里启用的披风；之后的刷新以每次取到的为准：换了就换，一件都没启用就清空。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn microsoft_login_and_refresh_keep_the_cape_current() {
        let server = MockServer::start().await;
        mount_full_login(&server, 200).await;
        // 登录与两次刷新各读一次档案，依次回这三份：用过的不再匹配，优先级把先后定死。
        for (priority, active) in [(1, Some(FIRST_CAPE)), (2, Some(SECOND_CAPE)), (3, None)] {
            Mock::given(method("GET"))
                .and(path("/minecraft/profile"))
                .respond_with(microsoft_profile_with_cape(active))
                .up_to_n_times(1)
                .with_priority(priority)
                .mount(&server)
                .await;
        }
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));

        let account = petalfall.microsoft_login(|_| {}).await.unwrap();
        assert_eq!(account.cape, cape_ref(FIRST_CAPE));
        let stored = petalfall_at(tmp.path()).find_account(MS_UUID).unwrap();
        assert_eq!(stored.unwrap().cape, cape_ref(FIRST_CAPE));

        let refreshed = petalfall.refresh_account(MS_UUID).await.unwrap();
        assert_eq!(refreshed.cape, cape_ref(SECOND_CAPE));
        let refreshed = petalfall.refresh_account(MS_UUID).await.unwrap();
        assert_eq!(refreshed.cape, None);
        let stored = petalfall_at(tmp.path()).find_account(MS_UUID).unwrap();
        assert_eq!(stored.unwrap().cape, None);
    }

    /// 外置登录收尾取会话档案，皮肤与披风一起写入；令牌有效时的刷新同步换上新披风；角色在服务器上已不存在（204）时
    /// 皮肤与披风一起清空、名字留着。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn authlib_login_and_sync_write_the_cape_and_a_gone_role_clears_it() {
        let server = MockServer::start().await;
        mount_yggdrasil(
            &server,
            json!({
                "accessToken": "acc", "clientToken": "cli",
                "availableProfiles": [ { "id": HERO, "name": "Hero" } ],
                "selectedProfile": { "id": HERO, "name": "Hero" }
            }),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/authserver/validate"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        // 登录收尾与第一次刷新各读一次档案，之后落到 mount_yggdrasil 挂的 204。
        for (priority, cape) in [(1, FIRST_CAPE), (2, SECOND_CAPE)] {
            Mock::given(method("GET"))
                .and(path(format!(
                    "/sessionserver/session/minecraft/profile/{HERO}"
                )))
                .respond_with(hero_profile(
                    HERO,
                    Some("https://skins.example/hero.png"),
                    Some(cape),
                ))
                .up_to_n_times(1)
                .with_priority(priority)
                .mount(&server)
                .await;
        }
        let skin = Some(SkinRef {
            url: "https://skins.example/hero.png".into(),
            model: SkinModel::Wide,
        });
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());

        let account = logged_in(
            petalfall
                .authlib_login(&server.uri(), "user@example.com", "pw")
                .await
                .unwrap(),
        );
        assert_eq!(account.skin, skin);
        assert_eq!(account.cape, cape_ref(FIRST_CAPE));

        let synced = petalfall.refresh_account(HERO).await.unwrap();
        assert_eq!(synced.skin, skin);
        assert_eq!(synced.cape, cape_ref(SECOND_CAPE));

        let gone = petalfall.refresh_account(HERO).await.unwrap();
        assert_eq!((gone.skin, gone.cape), (None, None));
        assert_eq!(gone.name, "Hero");
        let stored = petalfall_at(tmp.path())
            .find_account(HERO)
            .unwrap()
            .unwrap();
        assert_eq!(stored.cape, None);
    }

    /// 后台同步取回的档案只有披风变了（名字、皮肤都没变）：照样写回并发账户变更通知，立绘才会换掉披风。变化判定
    /// 漏了披风的话，等不到这条通知。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn background_sync_notifies_when_only_the_cape_changed() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/sessionserver/session/minecraft/profile/{CAPE_ONLY}"
            )))
            .respond_with(hero_profile(CAPE_ONLY, None, Some(SECOND_CAPE)))
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        authlib_still_valid(&server, &petalfall, CAPE_ONLY).await;
        petalfall
            .update_credential_account(CAPE_ONLY, |stored| stored.cape = cape_ref(FIRST_CAPE))
            .unwrap();
        let mut changes = petalfall.subscribe_account_changes();

        petalfall.sync_authlib_profile_in_background(&format!("{}/", server.uri()), CAPE_ONLY);
        assert_eq!(next_change(&mut changes).await, CAPE_ONLY);
        let stored = petalfall.find_account(CAPE_ONLY).unwrap().unwrap();
        assert_eq!(stored.name, "Hero");
        assert_eq!(stored.skin, None);
        assert_eq!(stored.cape, cape_ref(SECOND_CAPE));
    }
}
