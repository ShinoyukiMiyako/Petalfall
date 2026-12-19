use super::*;
use std::path::Path;

use petalfall_core::{
    Account, AccountCredentials, MicrosoftCredentials, Petalfall, PetalfallConfig, SkinRef,
};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::commands::art::skin_info_dto;
use crate::commands::error::code;

const UUID: &str = "0123456789abcdef0123456789abcdef";
const MISSING: &str = "ffffffffffffffffffffffffffffffff";

fn open_petalfall(dir: &Path) -> Petalfall {
    let config = PetalfallConfig {
        msa_client_id: Some("test-client".into()),
        game_directory: Some(dir.join(".minecraft")),
        ..PetalfallConfig::default()
    };
    Petalfall::open(config, dir.to_path_buf(), dir.join("config.json")).unwrap()
}

/// 一张纯色、不透明的皮肤 PNG。
fn skin_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(width, height, image::Rgba(rgba))
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn microsoft(uuid: &str, skin: Option<SkinRef>) -> Account {
    let mut account = Account::new(
        uuid,
        "Reimu",
        AccountCredentials::Microsoft(MicrosoftCredentials {
            refresh_token: "r".into(),
            minecraft_token: None,
            minecraft_expires_at: None,
        }),
    );
    account.skin = skin;
    account
}

fn assert_invalid(err: CommandError, field: &str, reason: &str) {
    assert_eq!(err.code, code::INVALID_ARGUMENT, "{err:?}");
    let detail = err.detail.expect("参数错误要带 detail");
    assert_eq!(detail["field"], field, "{detail}");
    assert_eq!(detail["reason"], reason, "{detail}");
}

async fn serve_texture(server: &MockServer, name: &str, png: &[u8]) -> SkinRef {
    Mock::given(method("GET"))
        .and(path(format!("/textures/{name}")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(png.to_vec()))
        .mount(server)
        .await;
    SkinRef {
        url: format!("{}/textures/{name}", server.uri()),
        model: SkinModel::Wide,
    }
}

/// 前端 `ipc/skins.ts` 的 `SkinDraftDto` 与 `SkinUploadOptionsDto` 按这个形状读。
#[test]
fn draft_and_options_serialize_in_the_frontend_shape() {
    let key = "a9993e364706816aba3e25717850c26c9cd0d89d";
    assert_eq!(
        serde_json::to_value(SkinDraftDto {
            key: key.into(),
            format: SkinFormat::Modern,
            suggested_model: SkinModel::Slim,
            hat: true,
        })
        .unwrap(),
        json!({ "key": key, "format": "modern", "suggested_model": "slim", "hat": true })
    );
    assert_eq!(
        serde_json::to_value(SkinDraftDto {
            key: key.into(),
            format: SkinFormat::Legacy,
            suggested_model: SkinModel::Wide,
            hat: false,
        })
        .unwrap(),
        json!({ "key": key, "format": "legacy", "suggested_model": "wide", "hat": false })
    );
    assert_eq!(
        serde_json::to_value(SkinUploadOptionsDto {
            skin: true,
            cape: false,
        })
        .unwrap(),
        json!({ "skin": true, "cape": false })
    );
}

/// 前端 `ipc/skins.ts` 的 `SkinChangeDto`：previous 按 kind 分三种，notes 是蛇形小写的字符串数组。
#[test]
fn change_serializes_previous_and_notes_in_the_frontend_shape() {
    let sha1 = "a9993e364706816aba3e25717850c26c9cd0d89d";
    let key = "84983e441c3bd26ebaae4aa1f95129e5e54670f1";
    assert_eq!(
        serde_json::to_value(SkinChangeDto {
            skin: Some(SkinInfoDto::Remote {
                sha1: sha1.into(),
                model: SkinModel::Slim,
                hat: false,
                cape: None,
            }),
            previous: PreviousSkinDto::Skin {
                key: key.into(),
                model: SkinModel::Wide,
            },
            notes: vec![],
        })
        .unwrap(),
        json!({
            "skin": { "kind": "remote", "sha1": sha1, "model": "slim", "hat": false },
            "previous": { "kind": "skin", "key": key, "model": "wide" },
            "notes": []
        })
    );
    assert_eq!(
        serde_json::to_value(SkinChangeDto {
            skin: Some(SkinInfoDto::Default {
                path: "entity/player/wide/efe",
                model: SkinModel::Wide,
                cape: None,
            }),
            previous: PreviousSkinDto::Default,
            notes: vec![SkinChangeNote::Stale],
        })
        .unwrap(),
        json!({
            "skin": { "kind": "default", "path": "entity/player/wide/efe", "model": "wide" },
            "previous": { "kind": "default" },
            "notes": ["stale"]
        })
    );
    assert_eq!(
        serde_json::to_value(SkinChangeDto {
            skin: None,
            previous: PreviousSkinDto::Unavailable,
            notes: vec![SkinChangeNote::Stale, SkinChangeNote::AccountRemoved],
        })
        .unwrap(),
        json!({
            "skin": null,
            "previous": { "kind": "unavailable" },
            "notes": ["stale", "account_removed"]
        })
    );
}

/// 相对路径会按进程的当前目录解析：命令层就拒，不去读盘。
#[tokio::test]
async fn a_relative_path_is_refused_before_anything_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let textures = open_petalfall(dir.path()).texture_service();
    let err = prepare_skin_file_with(&textures, "skin.png")
        .await
        .unwrap_err();
    assert_invalid(err, "path", "not_absolute");
}

/// 草稿键在进门面之前查：认不出时报草稿键，账户在不在都不看。
#[tokio::test]
async fn an_unknown_draft_key_is_refused_before_the_account_is_looked_up() {
    let dir = tempfile::tempdir().unwrap();
    let facade = Facade::new(open_petalfall(dir.path()));
    let textures = facade.snapshot().await.texture_service();
    let err = upload_skin_with(
        &facade,
        &textures,
        MISSING,
        &"a".repeat(40),
        SkinModel::Wide,
    )
    .await
    .unwrap_err();
    assert_invalid(err, "draftKey", "unknown_draft");
}

/// 换完之后的回答：账户被删时没有可画的皮肤、带上 account_removed；读回不是新皮肤时带上 stale；
/// 账户在时照 skin_info 的规则给（远程皮肤就绪用它，没有皮肤按 UUID 给默认皮肤）；换下的那张缓存不在为 unavailable，
/// 之前没有皮肤为 default。
#[tokio::test]
async fn change_reports_what_to_draw_and_what_to_go_back_to() {
    let dir = tempfile::tempdir().unwrap();
    let textures = open_petalfall(dir.path()).texture_service();
    let server = MockServer::start().await;
    let new = serve_texture(&server, "new", &skin_png(64, 64, [200, 40, 90, 255])).await;
    let never_cached = SkinRef {
        url: format!("{}/textures/old", server.uri()),
        model: SkinModel::Slim,
    };

    let removed = change_dto(
        &textures,
        UUID,
        SkinChangeOutcome {
            account: None,
            previous: None,
            stale: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        removed,
        SkinChangeDto {
            skin: None,
            previous: PreviousSkinDto::Default,
            notes: vec![SkinChangeNote::Stale, SkinChangeNote::AccountRemoved],
        }
    );

    let changed = change_dto(
        &textures,
        UUID,
        SkinChangeOutcome {
            account: Some(microsoft(UUID, Some(new.clone()))),
            previous: Some(never_cached),
            stale: false,
        },
    )
    .await
    .unwrap();
    let drawn = textures.skin_info(&new).await.expect("新皮肤应已下进缓存");
    assert_eq!(
        changed,
        SkinChangeDto {
            skin: Some(skin_info_dto(&drawn)),
            previous: PreviousSkinDto::Unavailable,
            notes: vec![],
        }
    );

    // 恢复默认之后档案里没有皮肤：画这个 UUID 在游戏里的默认皮肤
    let reset = change_dto(
        &textures,
        "069a79f444e94726a5befca90e38aaf5",
        SkinChangeOutcome {
            account: Some(microsoft("069a79f444e94726a5befca90e38aaf5", None)),
            previous: None,
            stale: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        reset.skin,
        Some(SkinInfoDto::Default {
            path: "entity/player/slim/alex",
            model: SkinModel::Slim,
            cape: None,
        })
    );
    assert_eq!(reset.previous, PreviousSkinDto::Default);
    assert!(reset.notes.is_empty());
}

/// 换下的那张已在皮肤缓存里：登记成这个账户的「上一张」，键交回 upload_skin 能取到原样的字节，体型跟着旧皮肤。
#[tokio::test]
async fn a_cached_old_skin_is_held_as_the_previous_one() {
    let dir = tempfile::tempdir().unwrap();
    let textures = open_petalfall(dir.path()).texture_service();
    let server = MockServer::start().await;
    let old_png = skin_png(64, 64, [10, 120, 60, 255]);
    let mut old = serve_texture(&server, "old", &old_png).await;
    old.model = SkinModel::Slim;
    textures.skin_info(&old).await.expect("旧皮肤应能下进缓存");

    let changed = change_dto(
        &textures,
        UUID,
        SkinChangeOutcome {
            account: Some(microsoft(UUID, None)),
            previous: Some(old),
            stale: false,
        },
    )
    .await
    .unwrap();
    let PreviousSkinDto::Skin { key, model } = changed.previous else {
        panic!("缓存在时应能换回上一张：{:?}", changed.previous);
    };
    assert_eq!(model, SkinModel::Slim);
    let held = textures.draft(UUID, &key).expect("上一张的键应能取回");
    assert_eq!(*held.png, old_png);
    assert_eq!(held.format, SkinFormat::Modern);
}

/// 64x32 只有宽臂的贴图布局：配细臂在命令层就拒，不进门面。
#[tokio::test]
async fn a_legacy_draft_cannot_go_up_as_slim() {
    let dir = tempfile::tempdir().unwrap();
    let facade = Facade::new(open_petalfall(dir.path()));
    let textures = facade.snapshot().await.texture_service();
    let key = textures.register_draft(skin_png(64, 32, [90, 90, 200, 255]), SkinFormat::Legacy);
    let err = upload_skin_with(&facade, &textures, MISSING, &key, SkinModel::Slim)
        .await
        .unwrap_err();
    assert_invalid(err, "model", "slim_needs_modern");
}

/// 图片本身的问题经门面错误映射成 path 上的 reason，尺寸不对另带宽高。
#[tokio::test]
async fn a_wrong_size_comes_back_on_the_path_field() {
    let dir = tempfile::tempdir().unwrap();
    let textures = open_petalfall(dir.path()).texture_service();
    let file = dir.path().join("hd.png");
    std::fs::write(&file, skin_png(128, 128, [1, 2, 3, 255])).unwrap();
    let err = prepare_skin_file_with(&textures, &file.to_string_lossy())
        .await
        .unwrap_err();
    assert_eq!(err.detail.as_ref().unwrap()["width"], 128);
    assert_eq!(err.detail.as_ref().unwrap()["height"], 128);
    assert_invalid(err, "path", "bad_size");
}

/// 离线账户三条命令都拒，原因是 offline；账户不存在报 AccountNotFound 并带上 uuid。
#[tokio::test]
async fn offline_and_missing_accounts_are_refused_by_every_command() {
    let dir = tempfile::tempdir().unwrap();
    let petalfall = open_petalfall(dir.path());
    let offline = petalfall.add_offline_account("Marisa", None).unwrap();
    let facade = Facade::new(petalfall);
    let textures = facade.snapshot().await.texture_service();
    let key = textures.register_draft(skin_png(64, 64, [9, 9, 9, 255]), SkinFormat::Modern);

    for uuid in [offline.uuid.as_str(), MISSING] {
        let errors = [
            skin_upload_options_with(&facade, uuid).await.unwrap_err(),
            upload_skin_with(&facade, &textures, uuid, &key, SkinModel::Wide)
                .await
                .unwrap_err(),
            reset_skin_with(&facade, &textures, uuid).await.unwrap_err(),
        ];
        for err in errors {
            if uuid == MISSING {
                assert_eq!(err.code, "AccountNotFound", "{err:?}");
                assert_eq!(err.detail.unwrap()["uuid"], MISSING);
            } else {
                assert_invalid(err, "accountUuid", "offline");
            }
        }
    }
}

/// 换皮肤要落 DPAPI 账户库、走设备码登录，只在 Windows 上跑。
#[cfg(windows)]
mod microsoft {
    use super::*;

    use petalfall_core::{AccountStatus, MsaEndpoints};
    use wiremock::matchers::path_regex;

    fn endpoints(server: &MockServer) -> MsaEndpoints {
        MsaEndpoints {
            oauth_base: server.uri(),
            xbl_authenticate: format!("{}/xbl", server.uri()),
            xsts_authorize: format!("{}/xsts", server.uri()),
            minecraft_base: server.uri(),
        }
    }

    /// 设备码登录全链，Minecraft 令牌一天后才过期；档案里的皮肤是 `skins`。
    async fn mount_login(server: &MockServer, skins: serde_json::Value) {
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
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    json!({ "id": UUID, "name": "Reimu", "skins": skins, "capes": [] }),
                ),
            )
            .mount(server)
            .await;
    }

    fn active(skin: &SkinRef, variant: &str) -> serde_json::Value {
        json!([{ "id": "s", "state": "ACTIVE", "url": skin.url, "variant": variant }])
    }

    /// 上传端点回一次档案，启用的是 `skin`。
    async fn reply_once_with(server: &MockServer, skin: &SkinRef) {
        Mock::given(method("POST"))
            .and(path("/minecraft/profile/skins"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": UUID,
                "name": "Reimu",
                "skins": active(skin, "SLIM"),
                "capes": []
            })))
            .up_to_n_times(1)
            .expect(1)
            .mount(server)
            .await;
    }

    async fn logged_in(server: &MockServer, dir: &Path) -> Facade {
        let facade = Facade::new(open_petalfall(dir).with_msa_endpoints(endpoints(server)));
        let account = facade
            .snapshot()
            .await
            .microsoft_login(|_| {})
            .await
            .unwrap();
        assert_eq!(account.uuid, UUID);
        facade
    }

    fn sent_bytes(requests: &[wiremock::Request], png: &[u8]) -> bool {
        requests.iter().any(|request| {
            request.url.path() == "/minecraft/profile/skins"
                && request.body.windows(png.len()).any(|window| window == png)
        })
    }

    /// 选一张本机图片做成草稿再上传：发出去的是草稿里重新编码过的字节，回答里画新皮肤、写回账户。登录时档案里那张
    /// 从没下进缓存，换不回去；第一次上传的新皮肤在回答时已下进缓存，第二次上传后它就是「上一张」。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn uploading_twice_can_go_back_to_what_the_first_upload_put_up() {
        let dir = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        let first_png = skin_png(64, 64, [200, 40, 90, 255]);
        let second_png = skin_png(64, 64, [40, 200, 90, 255]);
        let never_cached = SkinRef {
            url: format!("{}/textures/login", server.uri()),
            model: SkinModel::Wide,
        };
        let mut first = serve_texture(&server, "first", &first_png).await;
        first.model = SkinModel::Slim;
        let mut second = serve_texture(&server, "second", &second_png).await;
        second.model = SkinModel::Slim;
        mount_login(&server, active(&never_cached, "CLASSIC")).await;
        reply_once_with(&server, &first).await;
        reply_once_with(&server, &second).await;
        let facade = logged_in(&server, dir.path()).await;
        let textures = facade.snapshot().await.texture_service();

        let picked = dir.path().join("picked.png");
        std::fs::write(&picked, &first_png).unwrap();
        let draft = prepare_skin_file_with(&textures, &picked.to_string_lossy())
            .await
            .unwrap();
        assert_eq!(draft.key.len(), 40);
        assert!(draft
            .key
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_eq!(draft.format, SkinFormat::Modern);
        assert_eq!(draft.suggested_model, SkinModel::Wide);
        assert!(!draft.hat);
        let draft_png = textures.draft(UUID, &draft.key).unwrap().png;

        let changed = upload_skin_with(&facade, &textures, UUID, &draft.key, SkinModel::Slim)
            .await
            .unwrap();
        let drawn = textures.skin_info(&first).await.unwrap();
        assert_eq!(
            changed,
            SkinChangeDto {
                skin: Some(skin_info_dto(&drawn)),
                previous: PreviousSkinDto::Unavailable,
                notes: vec![],
            }
        );
        let requests = server.received_requests().await.unwrap();
        assert!(sent_bytes(&requests, &draft_png), "发出去的应是草稿的字节");
        let stored = facade.snapshot().await.find_account(UUID).unwrap().unwrap();
        assert_eq!(stored.skin, Some(first.clone()));

        let again = textures.register_draft(second_png, SkinFormat::Modern);
        let changed = upload_skin_with(&facade, &textures, UUID, &again, SkinModel::Slim)
            .await
            .unwrap();
        let PreviousSkinDto::Skin { key, model } = changed.previous else {
            panic!("第一次换上的皮肤已在缓存里：{:?}", changed.previous);
        };
        assert_eq!(model, SkinModel::Slim);
        assert_eq!(*textures.draft(UUID, &key).unwrap().png, first_png);
    }

    /// 账户之前没有皮肤：换回去就是恢复默认。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_account_without_a_skin_goes_back_to_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        let png = skin_png(64, 64, [200, 40, 90, 255]);
        let uploaded = serve_texture(&server, "uploaded", &png).await;
        mount_login(&server, json!([])).await;
        reply_once_with(&server, &uploaded).await;
        let facade = logged_in(&server, dir.path()).await;
        let textures = facade.snapshot().await.texture_service();
        let key = textures.register_draft(png, SkinFormat::Modern);

        let changed = upload_skin_with(&facade, &textures, UUID, &key, SkinModel::Slim)
            .await
            .unwrap();
        assert_eq!(changed.previous, PreviousSkinDto::Default);
        assert!(changed.notes.is_empty());
    }

    /// 登录已失效的账户三条命令都拒，原因是 expired，一个写请求都不发。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn expired_accounts_are_refused_by_every_command() {
        let dir = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        mount_login(&server, json!([])).await;
        for verb in ["POST", "DELETE"] {
            Mock::given(method(verb))
                .and(path_regex(r"^/minecraft/profile/skins"))
                .respond_with(ResponseTemplate::new(500))
                .expect(0)
                .mount(&server)
                .await;
        }
        let facade = logged_in(&server, dir.path()).await;
        let revoked = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(
                ResponseTemplate::new(400)
                    .set_body_string(r#"{"error":"invalid_grant","error_description":"revoked"}"#),
            )
            .mount(&revoked)
            .await;
        open_petalfall(dir.path())
            .with_msa_endpoints(endpoints(&revoked))
            .refresh_account(UUID)
            .await
            .unwrap_err();
        let stored = facade.snapshot().await.find_account(UUID).unwrap().unwrap();
        assert_eq!(stored.status, AccountStatus::Expired);

        let textures = facade.snapshot().await.texture_service();
        let key = textures.register_draft(skin_png(64, 64, [9, 9, 9, 255]), SkinFormat::Modern);
        let errors = [
            skin_upload_options_with(&facade, UUID).await.unwrap_err(),
            upload_skin_with(&facade, &textures, UUID, &key, SkinModel::Wide)
                .await
                .unwrap_err(),
            reset_skin_with(&facade, &textures, UUID).await.unwrap_err(),
        ];
        for err in errors {
            assert_invalid(err, "accountUuid", "expired");
        }
    }
}
