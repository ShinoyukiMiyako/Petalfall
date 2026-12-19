use super::*;
use std::path::Path;

use petalfall_core::{Account, Petalfall, PetalfallConfig, SkinFormat};
use serde_json::json;

use crate::commands::error::code;

const MISSING: &str = "ffffffffffffffffffffffffffffffff";

fn open_petalfall(dir: &Path) -> Petalfall {
    let config = PetalfallConfig {
        msa_client_id: Some("test-client".into()),
        game_directory: Some(dir.join(".minecraft")),
        ..PetalfallConfig::default()
    };
    Petalfall::open(config, dir.to_path_buf(), dir.join("config.json")).unwrap()
}

/// 一张纯色、不透明的 PNG。
fn png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(width, height, image::Rgba(rgba))
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn assert_invalid(err: &CommandError, field: &str, reason: &str) {
    assert_eq!(err.code, code::INVALID_ARGUMENT, "{err:?}");
    let detail = err.detail.as_ref().expect("参数错误要带 detail");
    assert_eq!(detail["field"], field, "{detail}");
    assert_eq!(detail["reason"], reason, "{detail}");
}

/// 前端 `ipc/capes.ts` 按这个形状读：alias 与 preview 没有时是 null，notes 是蛇形小写的字符串数组。
#[test]
fn dtos_serialize_in_the_frontend_shape() {
    let sha1 = "a9993e364706816aba3e25717850c26c9cd0d89d";
    let owned = vec![
        OwnedCapeDto {
            id: "c1".into(),
            alias: Some("Migrator".into()),
            active: true,
            preview: Some(CapeInfoDto { sha1: sha1.into() }),
        },
        OwnedCapeDto {
            id: "c2".into(),
            alias: None,
            active: false,
            preview: None,
        },
    ];
    assert_eq!(
        serde_json::to_value(owned).unwrap(),
        json!([
            { "id": "c1", "alias": "Migrator", "active": true, "preview": { "sha1": sha1 } },
            { "id": "c2", "alias": null, "active": false, "preview": null }
        ])
    );
    assert_eq!(
        serde_json::to_value(CapeDraftDto { key: sha1.into() }).unwrap(),
        json!({ "key": sha1 })
    );
    assert_eq!(
        serde_json::to_value(CapeChangeDto {
            notes: vec![SkinChangeNote::Stale, SkinChangeNote::AccountRemoved],
        })
        .unwrap(),
        json!({ "notes": ["stale", "account_removed"] })
    );
}

/// 结局里读回不是新样子带 stale，账户已被删带 account_removed；都没有时 notes 为空。
#[test]
fn change_notes_follow_the_outcome() {
    let account = Account::new(
        MISSING,
        "Reimu",
        petalfall_core::AccountCredentials::Offline,
    );
    assert_eq!(
        change_dto(&SkinChangeOutcome {
            account: None,
            previous: None,
            stale: true,
        }),
        CapeChangeDto {
            notes: vec![SkinChangeNote::Stale, SkinChangeNote::AccountRemoved],
        }
    );
    assert_eq!(
        change_dto(&SkinChangeOutcome {
            account: Some(account),
            previous: None,
            stale: false,
        }),
        CapeChangeDto { notes: vec![] }
    );
}

/// 选图做草稿：相对路径命令层就拒；不是 64 × 32 的图经门面错误映射成 path 上的 bad_size 并带宽高；64 × 32 的
/// 做成草稿，键交回上传能取到字节。
#[tokio::test]
async fn picking_a_cape_file_accepts_only_64_by_32() {
    let dir = tempfile::tempdir().unwrap();
    let textures = open_petalfall(dir.path()).texture_service();

    let err = prepare_cape_file_with(&textures, "cape.png")
        .await
        .unwrap_err();
    assert_invalid(&err, "path", "not_absolute");

    let skin_sized = dir.path().join("skin.png");
    std::fs::write(&skin_sized, png(64, 64, [1, 2, 3, 255])).unwrap();
    let err = prepare_cape_file_with(&textures, &skin_sized.to_string_lossy())
        .await
        .unwrap_err();
    assert_invalid(&err, "path", "bad_size");
    let detail = err.detail.unwrap();
    assert_eq!(
        (detail["width"].clone(), detail["height"].clone()),
        (json!(64), json!(64))
    );

    let cape = dir.path().join("cape.png");
    std::fs::write(&cape, png(64, 32, [200, 40, 90, 255])).unwrap();
    let draft = prepare_cape_file_with(&textures, &cape.to_string_lossy())
        .await
        .unwrap();
    assert_eq!(draft.key.len(), 40);
    assert!(textures.cape_draft_bytes(&draft.key).is_ok());
}

/// 草稿在进门面之前查：认不出的键报 unknown_draft，皮肤尺寸的草稿报 bad_size 并带宽高，账户在不在都不看。
#[tokio::test]
async fn upload_checks_the_draft_before_the_account() {
    let dir = tempfile::tempdir().unwrap();
    let facade = Facade::new(open_petalfall(dir.path()));
    let textures = facade.snapshot().await.texture_service();

    let err = upload_cape_with(&facade, &textures, MISSING, &"a".repeat(40))
        .await
        .unwrap_err();
    assert_invalid(&err, "draftKey", "unknown_draft");

    let skin = textures.register_draft(png(64, 64, [9, 9, 9, 255]), SkinFormat::Modern);
    let err = upload_cape_with(&facade, &textures, MISSING, &skin)
        .await
        .unwrap_err();
    assert_invalid(&err, "draftKey", "bad_size");
    let detail = err.detail.unwrap();
    assert_eq!(
        (detail["width"].clone(), detail["height"].clone()),
        (json!(64), json!(64))
    );
}

/// 离线账户四条命令都拒，原因是 offline；账户不存在报 AccountNotFound 并带上 uuid。
#[tokio::test]
async fn offline_and_missing_accounts_are_refused_by_every_command() {
    let dir = tempfile::tempdir().unwrap();
    let petalfall = open_petalfall(dir.path());
    let offline = petalfall.add_offline_account("Marisa", None).unwrap();
    let facade = Facade::new(petalfall);
    let textures = facade.snapshot().await.texture_service();
    let key = textures.register_draft(png(64, 32, [9, 9, 9, 255]), SkinFormat::Legacy);

    for uuid in [offline.uuid.as_str(), MISSING] {
        let errors = [
            list_owned_capes_with(&facade, &textures, uuid)
                .await
                .unwrap_err(),
            set_cape_with(&facade, uuid, Some("c1".into()))
                .await
                .unwrap_err(),
            upload_cape_with(&facade, &textures, uuid, &key)
                .await
                .unwrap_err(),
            reset_cape_with(&facade, uuid).await.unwrap_err(),
        ];
        for err in errors {
            if uuid == MISSING {
                assert_eq!(err.code, "AccountNotFound", "{err:?}");
                assert_eq!(err.detail.unwrap()["uuid"], MISSING);
            } else {
                assert_invalid(&err, "accountUuid", "offline");
            }
        }
    }
}

/// 正版与外置账户要落 DPAPI 账户库，只在 Windows 上跑。
#[cfg(windows)]
mod credential {
    use super::*;

    use petalfall_core::{AuthlibLogin, MsaEndpoints};
    use wiremock::matchers::{body_json, method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const MS_UUID: &str = "0123456789abcdef0123456789abcdef";
    const HERO: &str = "1111111111111111aaaaaaaaaaaaaaaa";

    fn endpoints(server: &MockServer) -> MsaEndpoints {
        MsaEndpoints {
            oauth_base: server.uri(),
            xbl_authenticate: format!("{}/xbl", server.uri()),
            xsts_authorize: format!("{}/xsts", server.uri()),
            minecraft_base: server.uri(),
        }
    }

    /// 正版档案：拥有 c1（mock 上有图）与 c2（地址 404），`active` 那件启用。
    fn profile(server: &MockServer, active: &str) -> ResponseTemplate {
        let state = |id: &str| if id == active { "ACTIVE" } else { "INACTIVE" };
        ResponseTemplate::new(200).set_body_json(json!({
            "id": MS_UUID, "name": "Reimu", "skins": [],
            "capes": [
                { "id": "c1", "state": state("c1"), "url": format!("{}/textures/c1", server.uri()),
                  "alias": "Migrator" },
                { "id": "c2", "state": state("c2"), "url": format!("{}/textures/c2", server.uri()) }
            ]
        }))
    }

    /// 设备码登录全链，Minecraft 令牌一天后才过期；档案里启用的是 c1。
    async fn microsoft_logged_in(server: &MockServer, dir: &Path) -> Facade {
        Mock::given(method("POST"))
            .and(path("/devicecode"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"device_code":"DEV","user_code":"WXYZ-1234",
                    "verification_uri":"https://microsoft.com/link","expires_in":900,"interval":1,
                    "message":"输入 WXYZ-1234"}"#,
            ))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(
                    r#"{"access_token":"AT","refresh_token":"R","expires_in":3600}"#,
                ),
            )
            .mount(server)
            .await;
        for route in ["/xbl", "/xsts"] {
            Mock::given(method("POST"))
                .and(path(route))
                .respond_with(
                    ResponseTemplate::new(200).set_body_string(
                        r#"{"Token":"xbox","DisplayClaims":{"xui":[{"uhs":"uhs"}]}}"#,
                    ),
                )
                .mount(server)
                .await;
        }
        Mock::given(method("POST"))
            .and(path("/authentication/login_with_xbox"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(r#"{"access_token":"MC","expires_in":86400}"#),
            )
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/minecraft/profile"))
            .respond_with(profile(server, "c1"))
            .mount(server)
            .await;
        let facade = Facade::new(open_petalfall(dir).with_msa_endpoints(endpoints(server)));
        let account = facade
            .snapshot()
            .await
            .microsoft_login(|_| {})
            .await
            .unwrap();
        assert_eq!(account.uuid, MS_UUID);
        facade
    }

    /// 在 `facade` 上登录一个外置账户 Hero，会话档案回 204（没有皮肤与披风）。
    async fn authlib_logged_in(server: &MockServer, facade: &Facade) {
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
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "accessToken": "acc", "clientToken": "cli",
                "availableProfiles": [ { "id": HERO, "name": "Hero" } ],
                "selectedProfile": { "id": HERO, "name": "Hero" }
            })))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/sessionserver/session/minecraft/profile/{HERO}"
            )))
            .respond_with(ResponseTemplate::new(204))
            .mount(server)
            .await;
        let AuthlibLogin::LoggedIn(account) = facade
            .snapshot()
            .await
            .authlib_login(&server.uri(), "hero@example.com", "pw")
            .await
            .unwrap()
        else {
            panic!("服务器替用户选定了角色，应直接登录");
        };
        assert_eq!(account.uuid, HERO);
    }

    /// 正版：列出拥有的披风，预览下得到的带取图键、下不到的为 null；切换只发一次 PUT，带所选那件的 id。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn microsoft_lists_owned_capes_with_previews_and_switches() {
        let dir = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/textures/c1"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(png(64, 32, [1, 2, 3, 255])))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/minecraft/profile/capes/active"))
            .and(body_json(json!({ "capeId": "c2" })))
            .respond_with(profile(&server, "c2"))
            .expect(1)
            .mount(&server)
            .await;
        let facade = microsoft_logged_in(&server, dir.path()).await;
        let textures = facade.snapshot().await.texture_service();

        let owned = list_owned_capes_with(&facade, &textures, MS_UUID)
            .await
            .unwrap();
        let first = CapeRef {
            url: format!("{}/textures/c1", server.uri()),
        };
        let preview = textures.cape_info(&first).await.expect("c1 的图已下进缓存");
        assert_eq!(
            owned,
            [
                OwnedCapeDto {
                    id: "c1".into(),
                    alias: Some("Migrator".into()),
                    active: true,
                    preview: Some(cape_info_dto(&preview)),
                },
                OwnedCapeDto {
                    id: "c2".into(),
                    alias: None,
                    active: false,
                    preview: None,
                },
            ]
        );

        let changed = set_cape_with(&facade, MS_UUID, Some("c2".into()))
            .await
            .unwrap();
        assert_eq!(changed, CapeChangeDto { notes: vec![] });
        let stored = facade
            .snapshot()
            .await
            .find_account(MS_UUID)
            .unwrap()
            .unwrap();
        assert_eq!(
            stored.cape.map(|cape| cape.url),
            Some(format!("{}/textures/c2", server.uri()))
        );
    }

    /// 账户类型对不上的命令报 unsupported_account，一个写请求都不发：正版不能上传、清除披风，外置不能列、切换披风。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn commands_for_the_other_kind_of_account_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        for verb in ["PUT", "DELETE"] {
            Mock::given(method(verb))
                .and(path_regex(r"/capes?(/active)?$"))
                .respond_with(ResponseTemplate::new(500))
                .expect(0)
                .mount(&server)
                .await;
        }
        let facade = microsoft_logged_in(&server, dir.path()).await;
        authlib_logged_in(&server, &facade).await;
        let textures = facade.snapshot().await.texture_service();
        let key = textures.register_draft(png(64, 32, [9, 9, 9, 255]), SkinFormat::Legacy);

        let errors = [
            upload_cape_with(&facade, &textures, MS_UUID, &key)
                .await
                .unwrap_err(),
            reset_cape_with(&facade, MS_UUID).await.unwrap_err(),
            list_owned_capes_with(&facade, &textures, HERO)
                .await
                .unwrap_err(),
            set_cape_with(&facade, HERO, None).await.unwrap_err(),
        ];
        for err in errors {
            assert_invalid(&err, "accountUuid", "unsupported_account");
        }
    }
}
