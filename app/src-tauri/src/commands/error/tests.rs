use super::*;
use petalfall_core::data_format::JsonKind;
use petalfall_core::{
    BrokenReason, DraftKind, IncompleteKind, IncompleteMarker, OfflineFallbackRefusal, PackKind,
    Readable, SkinChangeRefusal,
};
use std::path::PathBuf;

#[test]
fn serializes_as_object_and_omits_absent_detail() {
    let err = CommandError::invalid_argument("未知加载器 rift");
    assert_eq!(
        serde_json::to_value(&err).unwrap(),
        json!({ "code": "invalid_argument", "message": "未知加载器 rift" })
    );
}

#[test]
fn cancellation_from_any_layer_maps_to_cancelled() {
    let from_install: CommandError = InstallError::Download(DownloadError::Cancelled).into();
    assert_eq!(from_install.code, code::CANCELLED);
    assert!(from_install.detail.is_none());

    let from_java: CommandError = JavaError::Cancelled.into();
    assert!(from_java.is_cancelled());

    // 借用转换同样先认取消，不把取消报成下载失败
    let borrowed = CommandError::describe(&CoreError::from(InstallError::Download(
        DownloadError::Cancelled,
    )));
    assert_eq!(borrowed, CommandError::cancelled());
}

#[test]
fn auth_errors_use_variant_names_and_carry_xerr() {
    let err: CommandError = AuthError::XstsChildAccount.into();
    assert_eq!(err.code, "XstsChildAccount");
    assert_eq!(
        err.detail.as_ref().unwrap()["xerr"],
        json!(2_148_916_238_i64)
    );

    let unknown: CommandError = AuthError::XstsUnknown(2_148_916_299).into();
    assert_eq!(unknown.code, "XstsUnknown");
    assert_eq!(unknown.detail.unwrap()["xerr"], json!(2_148_916_299_i64));

    let expired: CommandError = AuthError::DeviceCodeExpired.into();
    assert_eq!(expired.code, "DeviceCodeExpired");
    assert!(expired.detail.is_none(), "无 XErr、无原因链时不带 detail");

    let oauth: CommandError = AuthError::OAuth {
        error: "invalid_client".into(),
        description: "AADSTS700016".into(),
    }
    .into();
    assert_eq!(oauth.code, "OAuth");
    assert_eq!(oauth.detail.unwrap()["description"], json!("AADSTS700016"));
}

#[test]
fn new_auth_variants_map_to_variant_names_with_parameters() {
    let cancelled: CommandError = AuthError::Cancelled.into();
    assert_eq!(cancelled.code, code::CANCELLED);
    assert_eq!(auth_code(&AuthError::Cancelled), code::CANCELLED);

    let no_profile: CommandError = AuthError::YggdrasilNoProfile.into();
    assert_eq!(no_profile.code, "YggdrasilNoProfile");

    let not_server: CommandError = AuthError::NotYggdrasilServer {
        url: "https://example.com/".into(),
        detail: "缺少 meta".into(),
    }
    .into();
    assert_eq!(not_server.code, "NotYggdrasilServer");
    assert_eq!(
        not_server.detail.unwrap()["url"],
        json!("https://example.com/")
    );

    let broken: CommandError = AuthError::OfflineStoreDeserialize {
        path: PathBuf::from("C:/data/offline_accounts.json"),
        source: serde_json::from_str::<Value>("{").unwrap_err(),
    }
    .into();
    assert_eq!(broken.code, "OfflineStoreDeserialize");
    let detail = broken.detail.unwrap();
    assert_eq!(detail["path"], json!("C:/data/offline_accounts.json"));
    assert_eq!(detail["causes"].as_array().unwrap().len(), 1);
}

#[test]
fn login_outage_and_unapproved_app_map_to_their_own_codes() {
    let outage: CommandError = AuthError::ServiceUnavailable {
        step: "XSTS 授权",
        status: 503,
    }
    .into();
    assert_eq!(outage.code, "ServiceUnavailable");
    assert_eq!(outage.message, "登录服务暂时不可用（XSTS 授权：HTTP 503）");
    let detail = outage.detail.unwrap();
    assert_eq!(detail, json!({ "step": "XSTS 授权", "status": 503 }));
    // 不是本机网络问题：不带 network，前端不去探测连通性。
    assert!(detail.get("network").is_none());

    let throttled: CommandError = AuthError::ServiceUnavailable {
        step: "获取游戏档案",
        status: 429,
    }
    .into();
    assert_eq!(throttled.detail.unwrap()["status"], json!(429));

    let unapproved: CommandError = AuthError::AppNotApproved.into();
    assert_eq!(unapproved.code, "AppNotApproved");
    assert!(unapproved.detail.is_none());
    assert!(unapproved.message.contains("Invalid app registration"));

    let missing: CommandError = AuthError::MsaClientIdMissing.into();
    assert_eq!(missing.code, "MsaClientIdMissing");
    assert!(missing.detail.is_none());
}

#[test]
fn refused_offline_fallback_is_an_invalid_argument_naming_the_reason() {
    for (reason, wire) in [
        (OfflineFallbackRefusal::OfflineAccount, "offline_account"),
        (OfflineFallbackRefusal::ReloginRequired, "relogin_required"),
        (OfflineFallbackRefusal::NoRecentFailure, "no_recent_failure"),
    ] {
        let err: CommandError = CoreError::OfflineFallbackRefused {
            account: "PetalPlayer".into(),
            reason,
        }
        .into();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert!(err
            .message
            .starts_with("PetalPlayer 无法以离线方式进单人："));
        assert_eq!(
            err.detail.unwrap(),
            json!({ "field": "offlineFallback", "reason": wire, "account": "PetalPlayer" })
        );
    }
}

#[test]
fn core_variants_map_to_stable_codes_with_parameters() {
    let no_java: CommandError = CoreError::NoJava { major: 21 }.into();
    assert_eq!(no_java.code, code::JAVA_MISSING);
    assert_eq!(no_java.detail.unwrap()["major"], json!(21));

    let missing: CommandError = CoreError::VersionNotInstalled {
        id: "1.20.1-Forge".into(),
    }
    .into();
    assert_eq!(missing.code, code::VERSION_NOT_INSTALLED);
    assert_eq!(missing.detail.unwrap()["id"], json!("1.20.1-Forge"));

    let loader: CommandError = InstallError::LoaderVersionNotFound {
        loader: "NeoForge",
        game_version: "1.21".into(),
    }
    .into();
    assert_eq!(loader.code, code::LOADER_VERSION_NOT_FOUND);
}

#[test]
fn discover_errors_map_to_codes_with_parameters() {
    let world: CommandError = CoreError::WorldNotFound {
        version_id: "生存".into(),
        world: "新的世界".into(),
    }
    .into();
    assert_eq!(world.code, code::WORLD_NOT_FOUND);
    let detail = world.detail.unwrap();
    assert_eq!(detail["version_id"], json!("生存"));
    assert_eq!(detail["world"], json!("新的世界"));

    let unencodable: CommandError = CoreError::WorldNameUnencodable {
        version_id: "生存".into(),
        world: "㐂の森".into(),
        ch: '㐂',
    }
    .into();
    assert_eq!(unencodable.code, code::WORLD_NAME_UNENCODABLE);
    assert!(
        unencodable.message.contains("「㐂」"),
        "{}",
        unencodable.message
    );
    let detail = unencodable.detail.unwrap();
    assert_eq!(detail["version_id"], json!("生存"));
    assert_eq!(detail["world"], json!("㐂の森"));
    assert_eq!(detail["char"], json!("㐂"));

    let blocked: CommandError = CoreError::FileDistributionBlocked {
        files: vec![
            petalfall_core::BlockedFile {
                project_id: 900_001,
                file_id: 5_000_001,
                file_name: "a.jar".into(),
                web_url: "https://www.curseforge.com/minecraft/mc-mods/a/files/5000001".into(),
                destination: "mods/a.jar".into(),
                sha1: Some("0f4a890d07402280686a518579fa9fa02309e315".into()),
                fingerprint: 0,
                size: Some(1024),
            },
            petalfall_core::BlockedFile {
                project_id: 900_002,
                file_id: 5_000_002,
                file_name: "b.jar".into(),
                web_url: "https://www.curseforge.com/minecraft/texture-packs/b/files/5000002"
                    .into(),
                destination: "resourcepacks/b.jar".into(),
                sha1: None,
                fingerprint: 4_294_967_295,
                size: None,
            },
        ],
    }
    .into();
    assert_eq!(blocked.code, code::DISTRIBUTION_BLOCKED);
    assert_eq!(
        blocked.message,
        "这些文件的作者不允许启动器直接下载，请在 CurseForge 网页手动下载：a.jar、b.jar"
    );
    assert_eq!(
        blocked.detail.unwrap()["files"],
        json!([
            {
                "project_id": 900_001, "file_id": 5_000_001, "file_name": "a.jar",
                "web_url": "https://www.curseforge.com/minecraft/mc-mods/a/files/5000001",
                "destination": "mods/a.jar",
                "sha1": "0f4a890d07402280686a518579fa9fa02309e315",
                "fingerprint": 0, "size": 1024
            },
            {
                "project_id": 900_002, "file_id": 5_000_002, "file_name": "b.jar",
                "web_url": "https://www.curseforge.com/minecraft/texture-packs/b/files/5000002",
                "destination": "resourcepacks/b.jar",
                "sha1": null, "fingerprint": 4_294_967_295_u64, "size": null
            }
        ])
    );

    let unsafe_name: CommandError = CoreError::UnsafeFileName {
        platform: "Modrinth",
        file_name: "../x.jar".into(),
    }
    .into();
    assert_eq!(unsafe_name.code, code::UNSAFE_FILE_NAME);
    assert_eq!(unsafe_name.detail.unwrap()["file_name"], json!("../x.jar"));

    let not_jar: CommandError = CoreError::ModFileUnsupported {
        platform: "CurseForge",
        file_name: "voxelmap-1.12.2.litemod".into(),
    }
    .into();
    assert_eq!(not_jar.code, code::MOD_FILE_UNSUPPORTED);
    assert_eq!(
        not_jar.message,
        "CurseForge 返回的文件 voxelmap-1.12.2.litemod 不是 .jar，已拒绝安装。当前版本只支持 .jar 格式的 Mod"
    );
    let detail = not_jar.detail.unwrap();
    assert_eq!(detail["platform"], json!("CurseForge"));
    assert_eq!(detail["file_name"], json!("voxelmap-1.12.2.litemod"));

    let target: CommandError = CoreError::InvalidResourceTarget("数据包要指明存档".into()).into();
    assert_eq!(target.code, code::INVALID_ARGUMENT);

    let pool: CommandError = CoreError::PackFolderIsPool {
        instances: vec!["生存".into(), "周末联机".into()],
        kind: PackKind::ResourcePack,
    }
    .into();
    assert_eq!(pool.code, code::PACK_FOLDER_IS_POOL);
    assert_eq!(
        pool.message,
        "「生存」、「周末联机」的资源包文件夹就是共享池，请改为从共享池移除"
    );
    assert_eq!(
        pool.detail.unwrap(),
        json!({ "instances": ["生存", "周末联机"], "kind": "resource_pack" })
    );

    let project: CommandError = CoreError::InvalidProjectId {
        platform: "CurseForge",
        project_id: "jei".into(),
    }
    .into();
    assert_eq!(project.code, code::INVALID_ARGUMENT);
    assert_eq!(project.detail.unwrap()["project_id"], json!("jei"));
}

/// 前端认得「Mod 文件不是 .jar」这个码：ipc 里声明了同一个码，任务失败原因给了它的说法。两边各写一份，改了一边这里就失败。
#[test]
fn front_end_knows_the_mod_file_unsupported_code() {
    let ipc = include_str!("../../../../src/ipc/mods.ts");
    assert!(
        ipc.contains(&format!(
            "export const MOD_FILE_UNSUPPORTED_ERROR_CODE = \"{}\";",
            code::MOD_FILE_UNSUPPORTED
        )),
        "app/src/ipc/mods.ts 里的错误码与后端不一致"
    );
    let tasks = include_str!("../../../../src/copy/tasks.ts");
    assert!(
        tasks.contains(&format!("case \"{}\":", code::MOD_FILE_UNSUPPORTED)),
        "app/src/copy/tasks.ts 的任务失败原因里没有这个码的说法"
    );
}

#[test]
fn modpack_errors_map_to_codes_with_parameters() {
    let name: CommandError = CoreError::InstanceNameInvalid {
        name: "CON".into(),
        rule: petalfall_core::NameViolation::ReservedByWindows,
    }
    .into();
    assert_eq!(name.code, code::INSTANCE_NAME_INVALID);
    let detail = name.detail.unwrap();
    assert_eq!(detail["name"], json!("CON"));
    assert_eq!(detail["rule"], json!("reserved"));

    let unsafe_path: CommandError = CoreError::from(ModpackError::UnsafePath {
        path: "overrides/../evil.txt".into(),
        source: petalfall_core::PathValidationError::ParentTraversal,
    })
    .into();
    assert_eq!(unsafe_path.code, code::MODPACK_UNSAFE_PATH);
    let detail = unsafe_path.detail.unwrap();
    assert_eq!(detail["path"], json!("overrides/../evil.txt"));
    assert_eq!(detail["causes"], json!(["路径含父目录组件 '..'"]));

    // 前端对这个错误码没有统一说法，界面上显示的就是这句原文：出路要写在里面。
    let collision: CommandError = CoreError::from(ModpackError::InstanceFileCollision {
        path: "overrides/周末包.json".into(),
        instance: "周末包".into(),
    })
    .into();
    assert_eq!(collision.code, code::MODPACK_UNSAFE_PATH);
    assert_eq!(
        collision.message,
        "整合包中的 overrides/周末包.json 与实例「周末包」自身的版本文件（版本 JSON、主 jar 或 natives 目录）冲突。请更换实例名后重新导入"
    );
    assert_eq!(
        collision.detail.unwrap()["path"],
        json!("overrides/周末包.json")
    );

    // 同样没有统一说法、显示原文的一条：是哪个版本、它是什么、该怎么办都要在这句里。
    let occupied: CommandError = CoreError::BaseVersionOccupied {
        id: "1.20.1".into(),
        wanted: "原版 1.20.1".into(),
        found: "已安装 Forge".into(),
        inherited_by: Vec::new(),
        claimed: true,
    }
    .into();
    assert_eq!(occupied.code, code::MODPACK_BASE_OCCUPIED);
    assert_eq!(
        occupied.message,
        "游戏目录中已存在名为「1.20.1」的版本，该版本已安装 Forge，不是此整合包需要的原版 1.20.1。导入将替换该版本的文件。请先重命名该版本再导入"
    );
    let detail = occupied.detail.unwrap();
    assert_eq!(detail["id"], json!("1.20.1"));
    assert_eq!(detail["inherited_by"], json!([]));
    assert_eq!(detail.as_object().unwrap().len(), 2);

    // 有别的版本直接继承着它时它改不了名，原文里的出路换成先把继承它的版本移走或删掉，detail 带上是哪些。
    let inherited: CommandError = CoreError::BaseVersionOccupied {
        id: "fabric-loader-0.15.0-1.20.1".into(),
        wanted: "加载器 Fabric 0.15.0".into(),
        found: "已安装 Quilt".into(),
        inherited_by: vec!["叠加一".into(), "叠加二".into()],
        claimed: false,
    }
    .into();
    assert_eq!(inherited.code, code::MODPACK_BASE_OCCUPIED);
    assert_eq!(
        inherited.message,
        "游戏目录中已存在名为「fabric-loader-0.15.0-1.20.1」的版本，该版本已安装 Quilt，不是此整合包需要的加载器 Fabric 0.15.0。该版本被「叠加一」、「叠加二」继承，导入将替换该版本的文件。如需导入此整合包，请先移走或删除继承它的版本"
    );
    let detail = inherited.detail.unwrap();
    assert_eq!(detail["id"], json!("fabric-loader-0.15.0-1.20.1"));
    assert_eq!(detail["inherited_by"], json!(["叠加一", "叠加二"]));
    // 目录是玩家的还是启动器落下的只写进原文，detail 里没有这一项。
    assert_eq!(detail.as_object().unwrap().len(), 2);

    let invalid: CommandError = CoreError::from(ModpackError::ManifestInvalid {
        document: "manifest.json",
        reason: "加载器 rift-1.0 不支持".into(),
    })
    .into();
    assert_eq!(invalid.code, code::MODPACK_MANIFEST_INVALID);
    assert_eq!(invalid.detail.unwrap()["document"], json!("manifest.json"));

    let duplicate: CommandError = CoreError::from(ModpackError::DuplicatePath {
        path: "mods/a.jar".into(),
    })
    .into();
    assert_eq!(duplicate.code, code::MODPACK_MANIFEST_INVALID);

    let link: CommandError = CoreError::from(ModpackError::SymlinkEntry {
        path: "overrides/config".into(),
    })
    .into();
    assert_eq!(link.code, code::MODPACK_UNSAFE_PATH);

    let missing: CommandError = CoreError::from(ModpackError::ManifestMissing {
        path: PathBuf::from("D:/a.zip"),
    })
    .into();
    assert_eq!(missing.code, code::MODPACK_MANIFEST_MISSING);
    assert_eq!(missing.detail.unwrap()["path"], json!("D:/a.zip"));

    let cancelled: CommandError = CoreError::from(ModpackError::Cancelled).into();
    assert!(cancelled.is_cancelled());

    let compression: CommandError = CoreError::from(ModpackError::UnsupportedCompression {
        path: PathBuf::from("D:/包.zip"),
        entry: "overrides/mods/模组.jar".into(),
        method: 93,
    })
    .into();
    assert_eq!(compression.code, code::MODPACK_UNSUPPORTED_COMPRESSION);
    assert_eq!(
        compression.detail,
        Some(json!({ "path": "D:/包.zip", "entry": "overrides/mods/模组.jar", "method": 93 }))
    );

    let not_optional: CommandError = CoreError::from(ModpackError::NotOptional {
        path: "mods/core.jar".into(),
    })
    .into();
    assert_eq!(not_optional.code, code::INVALID_ARGUMENT);
    assert_eq!(
        not_optional.detail,
        Some(json!({ "path": "mods/core.jar" }))
    );

    let folder: CommandError = CoreError::ClaimFolderInvalid {
        path: PathBuf::from("C:/Users/Player/Downloads"),
        reason: "所选文件夹不存在".into(),
    }
    .into();
    assert_eq!(folder.code, code::IO);
    assert_eq!(folder.message, "所选文件夹不存在");
    assert_eq!(
        folder.detail,
        Some(json!({ "path": "C:/Users/Player/Downloads" }))
    );
}

/// CurseForge 拒绝下载密钥：不论直接冒上来、包在多源耗尽或分片回退里、还是从安装器的下载里来，码都是
/// curseforge_key_rejected，detail 带平台、被拒那一跳的地址与状态码；没带密钥的 401 仍是普通下载失败。
#[test]
fn rejected_download_keys_map_to_their_own_code() {
    let cdn = "https://mediafilez.forgecdn.net/files/3040/523/jei.jar";
    let rejected = || DownloadError::CredentialRejected {
        realm: CredentialRealm::CurseForge,
        url: cdn.into(),
        status: 401,
    };
    let expected = json!({ "realm": "curseforge", "url": cdn, "status": 401 });
    for (label, err) in [
        ("直接", CoreError::Download(rejected())),
        (
            "多源耗尽",
            CoreError::Download(DownloadError::AllSourcesExhausted {
                url: "https://edge.forgecdn.net/files/3040/523/jei.jar".into(),
                last: Box::new(rejected()),
            }),
        ),
        (
            "分片回退",
            CoreError::Download(DownloadError::ChunkedFallbackFailed {
                url: cdn.into(),
                chunked: Box::new(DownloadError::Status {
                    url: cdn.into(),
                    status: 404,
                }),
                fallback: Box::new(rejected()),
            }),
        ),
        (
            "安装器",
            CoreError::Install(InstallError::Download(rejected())),
        ),
    ] {
        let mapped = CommandError::describe(&err);
        assert_eq!(mapped.code, code::CURSEFORGE_KEY_REJECTED, "{label}");
        assert_eq!(mapped.message, err.to_string(), "{label}");
        let detail = mapped.detail.unwrap();
        for key in ["realm", "url", "status"] {
            assert_eq!(detail[key], expected[key], "{label}：{key}");
        }
    }
    assert_eq!(
        CommandError::describe(&CoreError::Download(rejected())).message,
        format!("CurseForge 拒绝了下载密钥（HTTP 401）：{cdn}")
    );

    let plain: CommandError = DownloadError::Status {
        url: cdn.into(),
        status: 401,
    }
    .into();
    assert_eq!(plain.code, code::DOWNLOAD_FAILED);
    assert!(plain.detail.is_none_or(|d| d.get("realm").is_none()));

    for other in [
        DownloadError::InvalidCredential {
            realm: CredentialRealm::CurseForge,
        },
        DownloadError::TooManyRedirects { url: cdn.into() },
    ] {
        let mapped: CommandError = other.into();
        assert_eq!(mapped.code, code::DOWNLOAD_FAILED);
    }
}

#[test]
fn modpack_export_errors_map_to_codes_with_parameters() {
    let unsupported: CommandError = CoreError::ModpackExportUnsupported {
        id: "光影版".into(),
        reason: petalfall_core::ExportBlock::LoaderUnsupported,
        loader: Some("OptiFine".into()),
    }
    .into();
    assert_eq!(unsupported.code, code::MODPACK_EXPORT_UNSUPPORTED);
    assert_eq!(
        unsupported.message,
        "整合包格式不支持 OptiFine，只支持 Fabric、Quilt、Forge、NeoForge"
    );
    assert_eq!(
        unsupported.detail,
        Some(json!({ "id": "光影版", "reason": "loader_unsupported", "loader": "OptiFine" }))
    );

    for (reason, wire) in [
        (
            petalfall_core::ExportBlock::VersionUnknown,
            "version_unknown",
        ),
        (
            petalfall_core::ExportBlock::LoaderVersionUnknown,
            "loader_version_unknown",
        ),
        (
            petalfall_core::ExportBlock::MultipleLoaders,
            "multiple_loaders",
        ),
        (petalfall_core::ExportBlock::Incomplete, "incomplete"),
    ] {
        let err: CommandError = CoreError::ModpackExportUnsupported {
            id: "生存".into(),
            reason,
            loader: None,
        }
        .into();
        assert_eq!(err.code, code::MODPACK_EXPORT_UNSUPPORTED);
        assert_eq!(
            err.detail,
            Some(json!({ "id": "生存", "reason": wire })),
            "{wire}"
        );
    }

    let check: CommandError = CoreError::from(ModpackError::ExportCheckFailed {
        path: PathBuf::from("D:/导出/樱花林.part.mrpack"),
        reason: "清单中有 2 个文件，应为 3 个".into(),
    })
    .into();
    assert_eq!(check.code, code::MODPACK_EXPORT_CHECK_FAILED);
    assert_eq!(
        check.message,
        "导出的整合包未通过回读校验：清单中有 2 个文件，应为 3 个"
    );
    assert_eq!(
        check.detail,
        Some(json!({
            "path": "D:/导出/樱花林.part.mrpack",
            "reason": "清单中有 2 个文件，应为 3 个"
        }))
    );
}

#[test]
fn foreign_launcher_errors_map_to_codes_with_parameters() {
    use petalfall_core::{ForeignInvalidReason, ForeignUnsupportedReason};

    let invalid: CommandError = CoreError::ForeignInstanceInvalid {
        path: PathBuf::from("D:/Prism/instances/生存/mmc-pack.json"),
        reason: ForeignInvalidReason::PackFormat,
    }
    .into();
    assert_eq!(invalid.code, code::FOREIGN_INSTANCE_INVALID);
    assert_eq!(
        invalid.message,
        "无法解析 D:/Prism/instances/生存/mmc-pack.json：只支持格式版本 1"
    );
    assert_eq!(
        invalid.detail,
        Some(json!({
            "path": "D:/Prism/instances/生存/mmc-pack.json",
            "reason": { "kind": "pack_format" }
        }))
    );

    let unsupported: CommandError = CoreError::ForeignInstanceUnsupported {
        dir: PathBuf::from("D:/下载"),
        reason: ForeignUnsupportedReason::Unrecognized,
    }
    .into();
    assert_eq!(unsupported.code, code::FOREIGN_INSTANCE_UNSUPPORTED);
    assert_eq!(
        unsupported.message,
        "无法导入 D:/下载：未识别出其他启动器的实例"
    );
    assert_eq!(
        unsupported.detail,
        Some(json!({ "dir": "D:/下载", "reason": { "kind": "unrecognized" } }))
    );
}

#[test]
fn system_variants_map_to_codes_with_parameters() {
    let dir: CommandError = CoreError::InvalidGameDirectory {
        path: PathBuf::from("D:/a!b/.minecraft"),
        problem: petalfall_core::GameDirProblem::ContainsBang,
    }
    .into();
    assert_eq!(dir.code, code::INVALID_GAME_DIRECTORY);
    let detail = dir.detail.unwrap();
    assert_eq!(detail["problem"], json!("contains_bang"));
    assert_eq!(detail["path"], json!("D:/a!b/.minecraft"));

    let address: CommandError = CoreError::InvalidServerAddress {
        address: "h:0".into(),
        reason: "端口须是 1 到 65535 的整数",
    }
    .into();
    assert_eq!(address.code, code::INVALID_ARGUMENT);
    assert_eq!(address.detail.unwrap()["address"], json!("h:0"));

    let not_pinned: CommandError = CoreError::ServerNotPinned {
        address: "play.example.cn:25566".into(),
    }
    .into();
    assert_eq!(not_pinned.code, "server_not_pinned");
    assert_eq!(not_pinned.message, "服务器「play.example.cn:25566」未固定");
    assert_eq!(
        not_pinned.detail,
        Some(json!({ "address": "play.example.cn:25566" }))
    );

    for (mode, name, message) in [
        (
            petalfall_core::QuickPlayMode::Singleplayer,
            "singleplayer",
            "版本 1.12.2 不支持直接进入存档（1.20 之前的版本没有 Quick Play）",
        ),
        (
            petalfall_core::QuickPlayMode::Multiplayer,
            "multiplayer",
            "版本 1.12.2 不支持直接加入服务器",
        ),
    ] {
        let unsupported: CommandError = LaunchError::QuickPlayUnsupported {
            version: "1.12.2".into(),
            mode,
        }
        .into();
        assert_eq!(unsupported.code, "quick_play_unsupported");
        assert_eq!(unsupported.message, message);
        assert_eq!(
            unsupported.detail,
            Some(json!({ "version_id": "1.12.2", "mode": name }))
        );
    }
    // 启动链路的其余失败仍是 launch_failed。
    let other: CommandError = LaunchError::MissingMainClass {
        version: "x".into(),
    }
    .into();
    assert_eq!(other.code, code::LAUNCH_FAILED);

    let memory: CommandError = CoreError::MemoryUnavailable.into();
    assert_eq!(memory.code, code::MEMORY_UNAVAILABLE);

    let phase: CommandError =
        CoreError::PhaseOrder("步骤 Template 不在这次的步骤表 [Metadata] 里".into()).into();
    assert_eq!(phase.code, code::INTERNAL);
    assert_eq!(
        phase.message,
        "任务的步骤顺序出错（程序缺陷）：步骤 Template 不在这次的步骤表 [Metadata] 里"
    );

    let feed: CommandError = CoreError::FeedParse {
        url: "https://x/news.json".into(),
        source: serde_json::from_str::<serde_json::Value>("{").unwrap_err(),
    }
    .into();
    assert_eq!(feed.code, code::FEED_INVALID);
    assert_eq!(feed.detail.unwrap()["url"], json!("https://x/news.json"));

    let oversized: CommandError = CoreError::FeedTooLarge {
        url: "https://x/releases".into(),
        size: 20_000_000,
        limit: 16_777_216,
    }
    .into();
    assert_eq!(oversized.code, code::FEED_INVALID);
    assert_eq!(
        oversized.detail.unwrap()["url"],
        json!("https://x/releases")
    );

    let pack: CommandError = CoreError::RemotePack {
        url: "https://cdn/pack.mrpack".into(),
        reason: "服务器不支持按范围读取".into(),
    }
    .into();
    assert_eq!(pack.code, code::REMOTE_PACK_UNREADABLE);
    let detail = pack.detail.unwrap();
    assert_eq!(detail["url"], json!("https://cdn/pack.mrpack"));
    assert_eq!(detail["reason"], json!("服务器不支持按范围读取"));

    let template: CommandError = CoreError::TemplateSourceEmpty {
        id: "樱花生存".into(),
    }
    .into();
    assert_eq!(template.code, code::TEMPLATE_SOURCE_EMPTY);
    assert_eq!(
        template.message,
        "实例 樱花生存 的游戏目录中尚无 options.txt 或服务器列表。请启动一次游戏后再保存"
    );
    assert_eq!(
        template.detail.unwrap(),
        json!({
            "id": "樱花生存",
            "files": ["options.txt", "servers.dat", "optionsof.txt", "optionsshaders.txt"],
        })
    );
}

/// 联网失败不论从哪个领域冒上来都带 detail.network；与网络无关的错误不带。
#[tokio::test]
async fn network_layer_failures_are_marked_in_detail() {
    let dir = tempfile::tempdir().unwrap();
    let petalfall = petalfall_core::Petalfall::open(
        petalfall_core::PetalfallConfig::default(),
        dir.path().to_path_buf(),
        dir.path().join("config.json"),
    )
    .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let refused: CommandError = petalfall
        .probe_auth_server(&format!("http://127.0.0.1:{port}/api/yggdrasil/"))
        .await
        .unwrap_err()
        .into();
    assert_eq!(refused.detail.unwrap()["network"], json!("connect"));

    let local: CommandError = BaseError::Io {
        path: PathBuf::from("C:/data/tasks.json"),
        source: std::io::Error::new(std::io::ErrorKind::TimedOut, "磁盘超时"),
    }
    .into();
    assert!(local.detail.unwrap().get("network").is_none());
}

/// 实例参数类问题不论从哪个命令冒上来都是 invalid_argument，detail 指出字段与取值：崩溃诊断、启动日志、
/// Mod 与历史这些命令不经实例领域自己的映射，直接走通用转换。
#[tokio::test]
async fn instance_argument_errors_are_invalid_argument_on_every_path() {
    let dir = tempfile::tempdir().unwrap();
    let petalfall = petalfall_core::Petalfall::open(
        petalfall_core::PetalfallConfig::default(),
        dir.path().to_path_buf(),
        dir.path().join("config.json"),
    )
    .unwrap();
    for id in [r"..\outside", "../outside", ".hidden", "a/b"] {
        let crash: CommandError = petalfall.last_crash(id).await.unwrap_err().into();
        let log: CommandError = petalfall.last_launch_log(id).await.unwrap_err().into();
        for err in [crash, log] {
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{id}");
            assert_eq!(
                err.detail,
                Some(json!({ "field": "id", "reason": "unsafe_id", "id": id })),
                "{id}"
            );
        }
    }

    let name: CommandError = InstanceError::InvalidName {
        name: "CON".into(),
        violation: petalfall_core::NameViolation::ReservedByWindows,
    }
    .into();
    assert_eq!(name.code, code::INVALID_ARGUMENT);
    assert_eq!(
        name.detail,
        Some(json!({ "field": "name", "rule": "reserved", "name": "CON" }))
    );

    let unreadable: CommandError = InstanceError::InvalidName {
        name: "空岛\u{1F338}".into(),
        violation: NameViolation::UnreadableByJava('\u{1F338}'),
    }
    .into();
    assert_eq!(
        unreadable.detail,
        Some(json!({
            "field": "name", "rule": "unreadable", "name": "空岛\u{1F338}", "char": "\u{1F338}"
        }))
    );

    let settings: CommandError = InstanceError::InvalidSettings {
        field: "memory_mb",
        reason: "不能小于 512".into(),
    }
    .into();
    assert_eq!(settings.code, code::INVALID_ARGUMENT);
    assert_eq!(
        settings.detail,
        Some(json!({ "field": "memory_mb", "reason": "不能小于 512" }))
    );

    let pins: CommandError = InstanceError::InvalidPins {
        reason: petalfall_core::PinsViolation::NotFound,
        id: Some("ghost".into()),
    }
    .into();
    assert_eq!(pins.code, code::INVALID_ARGUMENT);
    assert_eq!(
        pins.detail,
        Some(json!({ "field": "pins", "reason": "not_found", "id": "ghost" }))
    );
    let too_many: CommandError = InstanceError::InvalidPins {
        reason: petalfall_core::PinsViolation::TooMany,
        id: None,
    }
    .into();
    assert_eq!(
        too_many.detail,
        Some(json!({ "field": "pins", "reason": "too_many", "id": null }))
    );

    // 数据本身的问题仍是 instance_failed：不是调用方传错了参数。
    let broken: CommandError = InstanceError::Broken {
        id: "1.21".into(),
        reason: "缺少版本 JSON".into(),
    }
    .into();
    assert_eq!(broken.code, code::INSTANCE_FAILED);
}

/// 安装批次把单文件失败收成计数错误，原因链上挂的那条连不上时同样带 detail.network。
#[tokio::test]
async fn install_batch_failures_caused_by_the_network_are_marked() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://127.0.0.1:{}/a.jar",
        listener.local_addr().unwrap().port()
    );
    drop(listener);
    let refused = petalfall_base::http::build_client()
        .unwrap()
        .get(&url)
        .send()
        .await
        .unwrap_err();
    let batch = |cause: DownloadError| InstallError::BatchIncomplete {
        stage: "库",
        total: 40,
        failed: 3,
        cause: Box::new(cause),
    };

    let offline: CommandError = batch(DownloadError::AllSourcesExhausted {
        url: url.clone(),
        last: Box::new(DownloadError::Request {
            url: url.clone(),
            source: refused,
            remote: None,
        }),
    })
    .into();
    assert_eq!(offline.code, code::INSTALL_FAILED);
    assert_eq!(offline.message, "库 阶段有 3/40 个文件下载失败");
    let detail = offline.detail.unwrap();
    assert_eq!(detail["network"], json!("connect"));
    assert_eq!(
        detail["causes"][0],
        json!(format!("所有下载源均失败: {url}"))
    );

    let rejected: CommandError = batch(DownloadError::Status {
        url: url.clone(),
        status: 404,
    })
    .into();
    assert_eq!(rejected.code, code::INSTALL_FAILED);
    let detail = rejected.detail.unwrap();
    assert!(detail.get("network").is_none(), "{detail}");
    assert_eq!(detail["causes"], json!([format!("HTTP 状态码 404: {url}")]));
}

/// 补全时版本 JSON 的库路径越界：前端拿到 install_unsafe_path，detail 指认条目、原始路径与越界原因，
/// 临时目录里一个文件都不落。整条链路只碰临时目录（游戏目录与数据目录都指向它）。
#[tokio::test]
async fn unsafe_library_paths_reach_the_frontend_as_install_unsafe_path() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    let version_dir = game.join("versions").join("evil");
    std::fs::create_dir_all(&version_dir).unwrap();
    let version = json!({
        "id": "evil",
        "mainClass": "net.minecraft.client.main.Main",
        "libraries": [{
            "name": "com.example:evil:1.0",
            "downloads": {"artifact": {
                "path": "../../escaped.jar", "sha1": "0".repeat(40), "size": 1,
                "url": "https://example.com/escaped.jar"
            }}
        }]
    });
    std::fs::write(version_dir.join("evil.json"), version.to_string()).unwrap();
    let config = petalfall_core::PetalfallConfig {
        game_directory: Some(game),
        ..petalfall_core::PetalfallConfig::default()
    };
    let petalfall = petalfall_core::Petalfall::open(
        config,
        dir.path().join("data"),
        dir.path().join("data").join("config.json"),
    )
    .unwrap();

    let (plan, _) = petalfall.begin_repair("evil").await.unwrap();
    let err: CommandError = petalfall
        .repair_instance("evil", &plan, None)
        .await
        .unwrap_err()
        .into();

    assert_eq!(err.code, code::INSTALL_UNSAFE_PATH);
    assert_eq!(
        err.message,
        "库 com.example:evil:1.0：路径「../../escaped.jar」将落到游戏目录之外，已拒绝写入"
    );
    assert_eq!(
        err.detail,
        Some(json!({
            "entry": "库 com.example:evil:1.0",
            "path": "../../escaped.jar",
            "causes": ["含 . 或 .. 段"]
        }))
    );
    assert!(!dir.path().join("escaped.jar").exists());
}

#[test]
fn missing_loader_libraries_map_to_loader_library_missing() {
    let path = PathBuf::from(
        "C:/mc/libraries/net/minecraftforge/forge/1.16.5-36.2.39/forge-1.16.5-36.2.39.jar",
    );
    let missing: CommandError = InstallError::LoaderLibraryMissing { path: path.clone() }.into();
    assert_eq!(missing.code, code::LOADER_LIBRARY_MISSING);
    // 门面定补全方案时按启动失败码的名字认未完成标记里的这个码，两边是同一个字符串。
    assert_eq!(
        missing.code,
        petalfall_core::FailureCode::LoaderLibraryMissing.as_str()
    );
    assert_eq!(
        missing.message,
        "加载器自带的库 forge-1.16.5-36.2.39.jar 缺失或已损坏。该库只能由加载器安装器生成，需要重新安装加载器"
    );
    assert_eq!(
        missing.detail,
        Some(json!({ "path": path.display().to_string() }))
    );

    // 安装器生成的反混淆目录缺失归同一个码，正文说的是目录。
    let dir = PathBuf::from("C:/mc/libraries/net/minecraft/client/1.21.1-20240808.144430");
    let missing: CommandError = InstallError::LoaderOutputDirMissing { path: dir.clone() }.into();
    assert_eq!(missing.code, code::LOADER_LIBRARY_MISSING);
    assert_eq!(
        missing.message,
        "加载器生成的目录 1.21.1-20240808.144430 缺失或为空。该目录只能由加载器安装器生成，需要重新安装加载器"
    );
    assert_eq!(
        missing.detail,
        Some(json!({ "path": dir.display().to_string() }))
    );
}

/// OptiFine 装不上的几种原因同归 install_failed，detail.reason 分出是哪一种，并带上句子要写的版本与退出码。
#[test]
fn optifine_install_failures_carry_their_reason() {
    let detail_of = |err: InstallError| {
        let mapped: CommandError = err.into();
        assert_eq!(mapped.code, code::INSTALL_FAILED);
        let mut detail = mapped.detail.unwrap();
        detail.as_object_mut().unwrap().remove("causes");
        detail
    };

    assert_eq!(
        detail_of(InstallError::OptiFineBuildNotFound {
            mc_version: "1.20.1".into(),
            edition: "HD_U_I6".into(),
        }),
        json!({ "reason": "optifine_build_not_found", "mc_version": "1.20.1", "edition": "HD_U_I6" })
    );
    assert_eq!(
        detail_of(InstallError::OptiFineLoaderUnsupported { loader: "Fabric" }),
        json!({ "reason": "optifine_loader_unsupported", "loader": "Fabric" })
    );
    assert_eq!(
        detail_of(InstallError::OptiFineLoaderIncompatible {
            edition: "HD_U_K3".into(),
            loader: "NeoForge",
            loader_version: "26.3.0.118".into(),
        }),
        json!({
            "reason": "optifine_loader_incompatible",
            "edition": "HD_U_K3",
            "loader": "NeoForge",
            "loader_version": "26.3.0.118",
        })
    );
    assert_eq!(
        detail_of(InstallError::OptiFineJarMismatch {
            path: PathBuf::from("C:/mc/versions/光影/mods/OptiFine_1.20.1_HD_U_I6.jar"),
            expected: "OptiFine_1.20.1_HD_U_I6".into(),
            found: None,
        }),
        json!({ "reason": "optifine_jar_mismatch", "expected": "OptiFine_1.20.1_HD_U_I6", "found": null })
    );
    let patch = detail_of(InstallError::OptiFinePatchFailed {
        status: Some(1),
        output: Default::default(),
    });
    assert_eq!(
        patch,
        json!({ "reason": "optifine_patch_failed", "exit_code": 1 })
    );
}

/// 存档备份的失败各自成码，detail 带前端分支与「打开文件夹」要的路径；取消从实例层冒上来也是 cancelled。
#[test]
fn world_backup_errors_map_to_codes_with_parameters() {
    let missing: CommandError = CoreError::WorldBackupNotFound {
        version_id: "生存".into(),
        world: "新的世界".into(),
        file: "1761900000000-auto.zip".into(),
    }
    .into();
    assert_eq!(missing.code, code::WORLD_BACKUP_NOT_FOUND);
    assert_eq!(
        missing.detail,
        Some(json!({ "id": "生存", "world": "新的世界", "file": "1761900000000-auto.zip" }))
    );

    let zip = PathBuf::from("D:/g/.petalfall/backups/instances/a/w/1-manual.zip");
    let archive: CommandError = InstanceError::BackupArchive {
        path: zip.clone(),
        reason: "中央目录读不出".into(),
    }
    .into();
    assert_eq!(archive.code, code::WORLD_BACKUP_CORRUPT);
    let detail = archive.detail.unwrap();
    assert_eq!(detail["path"], json!(zip.display().to_string()));
    assert_eq!(detail["reason"], json!("中央目录读不出"));
    assert!(detail.get("entry").is_none());

    let traversal: CommandError = InstanceError::BackupEntryUnsafe {
        path: zip.clone(),
        entry: "w/../../evil.txt".into(),
        reason: "parent_traversal",
    }
    .into();
    assert_eq!(traversal.code, code::WORLD_BACKUP_CORRUPT);
    let detail = traversal.detail.unwrap();
    assert_eq!(detail["entry"], json!("w/../../evil.txt"));
    assert_eq!(detail["reason"], json!("parent_traversal"));
    assert_eq!(detail["path"], json!(zip.display().to_string()));

    let level: CommandError = InstanceError::BackupLevelUnreadable {
        path: PathBuf::from("D:/g/saves/w.petalfall-restore/level.dat"),
        reason: "不是 gzip".into(),
    }
    .into();
    assert_eq!(level.code, code::WORLD_BACKUP_CORRUPT);
    assert_eq!(level.detail.unwrap()["reason"], json!("不是 gzip"));

    // 备份与导出时存档里有打不进包的项：不是备份坏了，单独成码，带出是哪一项
    let unpackable: CommandError = InstanceError::WorldEntryUnpackable {
        path: PathBuf::from("D:/g/saves/w"),
        entry: "data/x\u{FFFD}y".into(),
        rule: "not_unicode",
    }
    .into();
    assert_eq!(unpackable.code, code::WORLD_ENTRY_UNPACKABLE);
    assert_eq!(
        unpackable.message,
        "D:/g/saves/w 中的条目「data/x\u{FFFD}y」的名称不是合法的 Unicode，无法打包"
    );
    assert_eq!(
        unpackable.detail,
        Some(json!({ "path": "D:/g/saves/w", "entry": "data/x\u{FFFD}y", "rule": "not_unicode" }))
    );

    let index: CommandError = InstanceError::BackupIndexInvalid {
        path: PathBuf::from("D:/g/.petalfall/backups/shared/w/index.json"),
        reason: "expected value at line 1".into(),
    }
    .into();
    assert_eq!(index.code, code::JSON_FILE_INVALID);
    assert_eq!(
        index.detail.unwrap()["path"],
        json!("D:/g/.petalfall/backups/shared/w/index.json")
    );

    let in_use: CommandError = InstanceError::WorldInUse {
        path: PathBuf::from("D:/g/saves/w"),
    }
    .into();
    assert_eq!(in_use.code, code::WORLD_IN_USE);
    assert_eq!(in_use.detail.unwrap()["path"], json!("D:/g/saves/w"));

    let incomplete: CommandError = InstanceError::RestoreNotPlaced {
        world_dir: PathBuf::from("D:/g/saves/w"),
        staged: PathBuf::from("D:/g/saves/w.petalfall-restore"),
    }
    .into();
    assert_eq!(incomplete.code, code::WORLD_RESTORE_INCOMPLETE);
    let detail = incomplete.detail.unwrap();
    assert_eq!(detail["path"], json!("D:/g/saves/w"));
    assert_eq!(detail["staged"], json!("D:/g/saves/w.petalfall-restore"));

    for (reason, name, message) in [
        (
            petalfall_core::BackupArgumentProblem::DestParentMissing,
            "dest_parent_missing",
            "导出位置所在的文件夹不存在",
        ),
        (
            petalfall_core::BackupArgumentProblem::DestInsideWorld,
            "dest_inside_world",
            "不能导出到此存档自身的文件夹中",
        ),
    ] {
        let dest: CommandError = InstanceError::InvalidBackupArgument {
            field: "dest",
            reason,
        }
        .into();
        assert_eq!(dest.code, code::INVALID_ARGUMENT);
        assert_eq!(dest.message, message);
        assert_eq!(
            dest.detail,
            Some(json!({ "field": "dest", "reason": name }))
        );
    }

    let cancelled: CommandError = InstanceError::Cancelled.into();
    assert_eq!(cancelled, CommandError::cancelled());
}

/// 导入、复制、改名时存档用不了：一个码，detail 的 problem 指出是哪一种，带上前端写句子要的参数。
#[test]
fn unusable_worlds_say_which_problem() {
    let zip = PathBuf::from("D:/下载/地图.zip");
    let unusable = |problem| -> CommandError {
        InstanceError::WorldUnusable {
            path: zip.clone(),
            problem,
        }
        .into()
    };
    let none = unusable(WorldProblem::NoWorld);
    assert_eq!(none.code, code::WORLD_UNUSABLE);
    assert_eq!(
        none.message,
        "D:/下载/地图.zip 中未找到存档（没有 level.dat）"
    );
    assert_eq!(
        none.detail,
        Some(json!({ "path": "D:/下载/地图.zip", "problem": "no_world" }))
    );
    let entry = unusable(WorldProblem::Entry {
        entry: "Sky/../../x".into(),
        rule: "parent_traversal",
    });
    assert_eq!(
        entry.detail,
        Some(json!({
            "path": "D:/下载/地图.zip",
            "problem": "entry",
            "entry": "Sky/../../x",
            "rule": "parent_traversal"
        }))
    );
    let level = unusable(WorldProblem::Level {
        world: "Sky".into(),
        cause: "不是 gzip 压缩的 NBT 文件".into(),
    });
    assert_eq!(level.detail.as_ref().unwrap()["world"], json!("Sky"));
    assert_eq!(
        level.detail.unwrap()["reason"],
        json!("不是 gzip 压缩的 NBT 文件")
    );
    let gone = unusable(WorldProblem::Gone("pack/Sky".into()));
    assert_eq!(gone.detail.unwrap()["world"], json!("pack/Sky"));

    let name: CommandError = InstanceError::InvalidBackupArgument {
        field: "level_name",
        reason: petalfall_core::BackupArgumentProblem::LevelNameTooLong,
    }
    .into();
    assert_eq!(name.code, code::INVALID_ARGUMENT);
    assert_eq!(
        name.detail,
        Some(json!({ "field": "level_name", "reason": "too_long" }))
    );
}

/// 代理没填全、代理地址拼不成，以及插件预览过期、插件刚被改过：都是用户重填或重试就能过的，带上是哪一种。
#[test]
fn user_fixable_argument_errors_say_which_kind() {
    use petalfall_base::proxy::{ManualProxy, ProxyProtocol};

    let bad_proxy: CommandError = ManualProxy::new(ProxyProtocol::Http, "bad host", 8080)
        .unwrap_err()
        .into();
    assert_eq!(bad_proxy.code, code::INVALID_ARGUMENT);
    let detail = bad_proxy.detail.unwrap();
    assert_eq!(detail["reason"], json!("bad_proxy_address"));
    assert_eq!(detail["url"], json!("http://bad host:8080"));

    let incomplete: CommandError = CoreError::ProxyIncomplete.into();
    assert_eq!(incomplete.message, "指定代理时请同时填写主机与端口");
    assert_eq!(
        incomplete.detail,
        Some(json!({ "reason": "proxy_incomplete" }))
    );

    let expired: CommandError = PluginError::PreviewExpired.into();
    assert_eq!(expired.code, code::INVALID_ARGUMENT);
    assert_eq!(expired.message, "参数无效：安装预览已过期，请重新选择插件");
    assert_eq!(
        expired.detail,
        Some(json!({ "reason": "plugin_preview_expired" }))
    );

    let changed: CommandError = PluginError::Changed {
        id: "clock-plus".into(),
    }
    .into();
    assert_eq!(changed.code, code::INVALID_ARGUMENT);
    assert_eq!(
        changed.message,
        "参数无效：插件 clock-plus 刚刚有变化，请重试"
    );
    assert_eq!(
        changed.detail,
        Some(json!({ "reason": "plugin_changed", "id": "clock-plus" }))
    );
}

#[test]
fn manual_java_errors_map_to_codes_with_reason_and_missing_files() {
    for (reason, name) in [
        (petalfall_core::JavaPathProblem::NotAbsolute, "not_absolute"),
        (
            petalfall_core::JavaPathProblem::NotJavaExecutable,
            "not_java_executable",
        ),
        (petalfall_core::JavaPathProblem::NotFound, "not_found"),
        (petalfall_core::JavaPathProblem::ProbeFailed, "probe_failed"),
        (
            petalfall_core::JavaPathProblem::ProbeTimeout,
            "probe_timeout",
        ),
    ] {
        let err: CommandError = CoreError::JavaPathInvalid {
            path: PathBuf::from("D:/jdk/bin/java.exe"),
            reason,
            source: None,
        }
        .into();
        assert_eq!(err.code, code::JAVA_PATH_INVALID);
        assert_eq!(
            err.detail,
            Some(json!({ "path": "D:/jdk/bin/java.exe", "reason": name })),
            "{name}"
        );
    }

    // 识别超时：原错误进原因链。
    let timeout: CommandError = CoreError::JavaPathInvalid {
        path: PathBuf::from("D:/jdk/bin/java.exe"),
        reason: petalfall_core::JavaPathProblem::ProbeTimeout,
        source: Some(JavaError::JavaProbeTimeout {
            path: PathBuf::from("D:/jdk/bin/java.exe"),
            timeout_secs: 10,
        }),
    }
    .into();
    assert_eq!(
        timeout.message,
        "此 Java 在 10 秒内未返回版本信息，已放弃：D:/jdk/bin/java.exe"
    );
    let detail = timeout.detail.unwrap();
    assert_eq!(detail["reason"], json!("probe_timeout"));
    assert_eq!(detail["causes"].as_array().unwrap().len(), 1);

    let incomplete: CommandError = CoreError::JavaRuntimeIncomplete {
        path: PathBuf::from("D:/jdk/bin/java.exe"),
        missing: vec!["release".into(), "lib/modules".into()],
    }
    .into();
    assert_eq!(incomplete.code, code::JAVA_RUNTIME_INCOMPLETE);
    assert_eq!(
        incomplete.message,
        "此 Java 缺少 release、lib/modules，可能未完整安装：D:/jdk/bin/java.exe"
    );
    assert_eq!(
        incomplete.detail,
        Some(json!({ "path": "D:/jdk/bin/java.exe", "missing": ["release", "lib/modules"] }))
    );

    // 启动链路等别处的识别超时仍是 java_failed。
    let elsewhere: CommandError = JavaError::JavaProbeTimeout {
        path: PathBuf::from("D:/jdk/bin/java.exe"),
        timeout_secs: 10,
    }
    .into();
    assert_eq!(elsewhere.code, code::JAVA_FAILED);
}

#[test]
fn gpu_preference_write_maps_to_io_with_the_program_path() {
    let err: CommandError = CoreError::GpuPreferenceWrite {
        path: PathBuf::from("D:/jdk-17/bin/java.exe"),
        source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "拒绝访问"),
    }
    .into();
    assert_eq!(err.code, code::IO);
    assert_eq!(
        err.detail,
        Some(json!({ "path": "D:/jdk-17/bin/java.exe", "causes": ["拒绝访问"] }))
    );
}

#[test]
fn io_errors_keep_path_and_cause_chain() {
    let err: CommandError = BaseError::Io {
        path: PathBuf::from("C:/data/tasks.json"),
        source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "拒绝访问"),
    }
    .into();
    assert_eq!(err.code, code::IO);
    let detail = err.detail.unwrap();
    assert_eq!(detail["path"], json!("C:/data/tasks.json"));
    assert_eq!(detail["causes"], json!(["拒绝访问"]));
}

/// 卡面图片用不了是传进来的路径有问题：invalid_argument、detail.field 为 path、detail.reason 为原因码。
/// 重新编码失败是启动器自己的问题，报 internal，不指向参数。
#[test]
fn cover_image_errors_point_at_the_path_except_encoding() {
    let path = PathBuf::from("D:/图片/photo.png");
    let image_error = || image::ImageError::IoError(std::io::Error::other("磁盘出错"));
    for (err, reason, causes) in [
        (
            CoverImageError::Unreadable {
                path: path.clone(),
                source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "拒绝访问"),
            },
            "unreadable",
            Some(json!(["拒绝访问"])),
        ),
        (
            CoverImageError::TooLarge {
                path: path.clone(),
                size: 20 * 1024 * 1024 + 1,
                limit: 20 * 1024 * 1024,
            },
            "too_large",
            None,
        ),
        (
            CoverImageError::UnsupportedFormat { path: path.clone() },
            "unsupported_format",
            None,
        ),
        (
            CoverImageError::Decode {
                path: path.clone(),
                source: image_error(),
            },
            "decode_failed",
            Some(json!(["磁盘出错"])),
        ),
    ] {
        let message = err.to_string();
        let mapped: CommandError = CoreError::CoverImage(err).into();
        assert_eq!(mapped.code, code::INVALID_ARGUMENT, "{reason}");
        assert_eq!(mapped.message, message);
        let mut expected = json!({ "field": "path", "reason": reason });
        if let Some(causes) = causes {
            expected["causes"] = causes;
        }
        assert_eq!(mapped.detail, Some(expected));
    }

    let mapped: CommandError = CoreError::CoverImage(CoverImageError::Encode(image_error())).into();
    assert_eq!(mapped.code, code::INTERNAL);
    assert_eq!(mapped.message, "卡面图片重新编码失败");
    assert_eq!(
        mapped.detail,
        Some(json!({ "reason": "encode_failed", "causes": ["磁盘出错"] }))
    );
}

/// 皮肤图片用不了同卡面图片：invalid_argument、detail.field 为 path、detail.reason 为原因码，尺寸不对另带
/// 宽高；重新编码失败报 internal，不指向参数。
#[test]
fn skin_file_errors_point_at_the_path_except_encoding() {
    let path = PathBuf::from("D:/图片/skin.png");
    let image_error = || image::ImageError::IoError(std::io::Error::other("磁盘出错"));
    for (err, expected) in [
        (
            SkinFileError::Unreadable {
                path: path.clone(),
                source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "拒绝访问"),
            },
            json!({ "field": "path", "reason": "unreadable", "causes": ["拒绝访问"] }),
        ),
        (
            SkinFileError::TooLarge {
                path: path.clone(),
                size: 1024 * 1024 + 1,
            },
            json!({ "field": "path", "reason": "too_large" }),
        ),
        (
            SkinFileError::UnsupportedFormat {
                path: path.clone(),
                kind: DraftKind::Skin,
            },
            json!({ "field": "path", "reason": "unsupported_format" }),
        ),
        (
            SkinFileError::BadSize {
                path: path.clone(),
                kind: DraftKind::Skin,
                width: 128,
                height: 64,
            },
            json!({ "field": "path", "reason": "bad_size", "width": 128, "height": 64 }),
        ),
        (
            SkinFileError::Decode {
                path: path.clone(),
                source: image_error(),
            },
            json!({ "field": "path", "reason": "decode_failed", "causes": ["磁盘出错"] }),
        ),
    ] {
        let message = err.to_string();
        let mapped: CommandError = CoreError::SkinFile(err).into();
        assert_eq!(mapped.code, code::INVALID_ARGUMENT, "{expected}");
        assert_eq!(mapped.message, message);
        assert_eq!(mapped.detail, Some(expected));
    }

    let mapped: CommandError = CoreError::SkinFile(SkinFileError::Encode {
        kind: DraftKind::Skin,
        source: image_error(),
    })
    .into();
    assert_eq!(mapped.code, code::INTERNAL);
    assert_eq!(mapped.message, "皮肤图片重新编码失败");
    assert_eq!(
        mapped.detail,
        Some(json!({ "reason": "encode_failed", "causes": ["磁盘出错"] }))
    );
}

/// 离线、已失效与类型对不上的账户换皮肤或披风被门面拒绝：invalid_argument，detail 指向 accountUuid 并带原因码与
/// 账户。
#[test]
fn refused_skin_change_points_at_the_account() {
    let uuid = "0123456789abcdef0123456789abcdef";
    for (reason, wire, message) in [
        (
            SkinChangeRefusal::OfflineAccount,
            "offline",
            "离线账户不能更换皮肤或披风",
        ),
        (
            SkinChangeRefusal::Expired,
            "expired",
            "账户登录已失效，请重新登录后再更换皮肤或披风",
        ),
        (
            SkinChangeRefusal::UnsupportedAccount,
            "unsupported_account",
            "正版账户只能在已拥有的披风中切换，外置登录账户只能上传或清除披风",
        ),
    ] {
        let err: CommandError = CoreError::SkinChangeRefused {
            uuid: uuid.into(),
            reason,
        }
        .into();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(err.message, message);
        assert_eq!(
            err.detail,
            Some(json!({ "field": "accountUuid", "reason": wire, "uuid": uuid }))
        );
    }
}

/// 换皮肤的三种账户错误取变体名，detail 带前端分支要的参数；限流不是本机连不上网，不带 network。
#[test]
fn skin_write_errors_map_to_variant_names_with_parameters() {
    let limited: CommandError = AuthError::RateLimited {
        step: "更换皮肤",
        retry_after: Some(90),
    }
    .into();
    assert_eq!(limited.code, "RateLimited");
    assert_eq!(
        limited.message,
        "更换皮肤的请求过于频繁，服务器暂时拒绝，请稍后重试"
    );
    assert_eq!(
        limited.detail,
        Some(json!({ "step": "更换皮肤", "retry_after": 90 }))
    );

    let unannounced: CommandError = AuthError::RateLimited {
        step: "恢复默认皮肤",
        retry_after: None,
    }
    .into();
    assert_eq!(
        unannounced.detail,
        Some(json!({ "step": "恢复默认皮肤", "retry_after": null }))
    );

    let rejected: CommandError = AuthError::TextureRejected {
        status: 400,
        error: Some("IllegalArgumentException".into()),
        message: "Content is not an image".into(),
    }
    .into();
    assert_eq!(rejected.code, "TextureRejected");
    assert_eq!(
        rejected.message,
        "皮肤服务拒绝了这次更换（HTTP 400）：Content is not an image"
    );
    assert_eq!(
        rejected.detail,
        Some(json!({
            "status": 400,
            "error": "IllegalArgumentException",
            "error_message": "Content is not an image"
        }))
    );

    let bare: CommandError = AuthError::TextureRejected {
        status: 403,
        error: None,
        message: "Forbidden".into(),
    }
    .into();
    assert_eq!(
        bare.detail,
        Some(json!({ "status": 403, "error": null, "error_message": "Forbidden" }))
    );

    let not_allowed: CommandError = AuthError::TextureUploadNotAllowed { texture: "skin" }.into();
    assert_eq!(not_allowed.code, "TextureUploadNotAllowed");
    assert_eq!(
        not_allowed.message,
        format!(
            "验证服务器不允许从{}上传皮肤",
            petalfall_base::brand::APP_NAME
        )
    );
    assert_eq!(not_allowed.detail, Some(json!({ "texture": "skin" })));
}

/// 移动的两种数据格式拦截项带目标游戏目录；data_too_new 的 written_by 只给形状核过的版本号与它的通道，记号里
/// 没写或形状不对时两项都是 null。执行时被拦下，detail.blocker 与预检里的一项同形。
#[test]
fn data_format_move_blockers_carry_the_target_and_a_trusted_writer() {
    let path = PathBuf::from(r"D:\新家\.minecraft");
    for (raw, version, channel) in [
        (Some("1.1.0-dev.57"), json!("1.1.0-dev.57"), json!("dev")),
        (Some("1.0.0-beta.5"), json!("1.0.0-beta.5"), json!("beta")),
        (Some("1.0.0"), json!("1.0.0"), json!("stable")),
        (Some("1.0.0-rc.1"), Value::Null, Value::Null),
        (Some("01.0.0"), Value::Null, Value::Null),
        (
            Some("1.0.0 https://example.invalid/"),
            Value::Null,
            Value::Null,
        ),
        (None, Value::Null, Value::Null),
    ] {
        let blocker = MoveBlocker::DataTooNew {
            path: path.clone(),
            found: 3,
            supported: 2,
            written_by: raw.map(str::to_owned),
        };
        assert_eq!(
            move_blocker_json(&blocker),
            json!({
                "kind": "data_too_new",
                "path": r"D:\新家\.minecraft",
                "found": 3,
                "supported": 2,
                "written_by": version,
                "written_by_channel": channel,
            }),
            "written_by {raw:?}"
        );
    }

    let unreadable = MoveBlocker::DataFormatUnreadable {
        path: path.clone(),
        reason: StampProblem::NotJson {
            error: "expected value at line 1 column 1".into(),
        },
    };
    let unreadable_json = json!({
        "kind": "data_format_unreadable",
        "path": r"D:\新家\.minecraft",
        "reason": { "kind": "not_json", "error": "expected value at line 1 column 1" },
    });
    assert_eq!(move_blocker_json(&unreadable), unreadable_json);

    let blocked: CommandError = CoreError::InstanceMoveBlocked {
        id: "生存".into(),
        blocker: unreadable,
    }
    .into();
    assert_eq!(blocked.code, code::INSTANCE_MOVE_BLOCKED);
    assert_eq!(
        blocked.detail,
        Some(json!({ "id": "生存", "blocker": unreadable_json }))
    );
}

/// 复制与升级的拦截项按 kind 给出各自的字段，被拦下的错误把同一份形状放进 detail；回滚前提不满足带着 id 与原因。
#[test]
fn clone_and_upgrade_errors_carry_their_blockers() {
    let parse = || BrokenReason::Parse {
        message: "不是合法 UTF-8: invalid utf-8".into(),
        cause: "invalid utf-8".into(),
    };
    let parse_json = json!({
        "kind": "parse",
        "message": "不是合法 UTF-8: invalid utf-8",
        "cause": "invalid utf-8"
    });
    let interrupted = IncompleteMarker::pending(IncompleteKind::Repair, 1_700_000_000_000);
    let clone_cases = [
        (
            CloneBlocker::NotReady {
                reason: NotReadyReason::Broken(parse()),
            },
            json!({ "kind": "not_ready", "reason": parse_json }),
        ),
        (
            CloneBlocker::NotReady {
                reason: NotReadyReason::Incomplete(Box::new(Readable::Read(interrupted))),
            },
            json!({
                "kind": "not_ready",
                "reason": {
                    "kind": "incomplete",
                    "incomplete": {
                        "kind": "repair",
                        "outcome": "pending",
                        "started_at": 1_700_000_000_000_u64,
                        "spec": null,
                        "error": null
                    }
                }
            }),
        ),
        (
            CloneBlocker::Links(vec![PathBuf::from("saves/链接")]),
            json!({ "kind": "links", "paths": ["saves/链接"] }),
        ),
        (
            CloneBlocker::InsufficientSpace {
                needed: 300,
                available: 100,
            },
            json!({ "kind": "insufficient_space", "needed": 300, "available": 100 }),
        ),
    ];
    for (blocker, expected) in clone_cases {
        assert_eq!(clone_blocker_json(&blocker), expected);
        let err: CommandError = CoreError::InstanceCloneBlocked {
            id: "生存".into(),
            blocker,
        }
        .into();
        assert_eq!(err.code, code::INSTANCE_CLONE_BLOCKED);
        assert_eq!(
            err.detail,
            Some(json!({ "id": "生存", "blocker": expected }))
        );
    }

    let upgrade_cases = [
        (
            UpgradeBlocker::NotReady {
                reason: NotReadyReason::Broken(BrokenReason::MissingJson),
            },
            json!({ "kind": "not_ready", "reason": { "kind": "missing_json" } }),
        ),
        (
            UpgradeBlocker::NotIsolated,
            json!({ "kind": "not_isolated" }),
        ),
        (
            UpgradeBlocker::HasDependents(vec!["樱花".into()]),
            json!({ "kind": "has_dependents", "dependents": ["樱花"] }),
        ),
        (
            UpgradeBlocker::ExternalLoader {
                name: "OptiFine".into(),
            },
            json!({ "kind": "external_loader", "name": "OptiFine" }),
        ),
        (
            UpgradeBlocker::CurrentUnknown {
                reason: CurrentUnknownReason::Broken(parse()),
            },
            json!({ "kind": "current_unknown", "reason": parse_json }),
        ),
        (
            UpgradeBlocker::CurrentUnknown {
                reason: CurrentUnknownReason::LoaderVersion {
                    loader: "Forge".into(),
                },
            },
            json!({
                "kind": "current_unknown",
                "reason": { "kind": "loader_version", "loader": "Forge" }
            }),
        ),
        (
            UpgradeBlocker::CurrentUnknown {
                reason: CurrentUnknownReason::GameVersion,
            },
            json!({ "kind": "current_unknown", "reason": { "kind": "game_version" } }),
        ),
        (
            UpgradeBlocker::SameAsCurrent,
            json!({ "kind": "same_as_current" }),
        ),
    ];
    for (blocker, expected) in upgrade_cases {
        assert_eq!(upgrade_blocker_json(&blocker), expected);
        let err: CommandError = CoreError::InstanceUpgradeBlocked {
            id: "生存".into(),
            blocker,
        }
        .into();
        assert_eq!(err.code, code::INSTANCE_UPGRADE_BLOCKED);
        assert_eq!(
            err.detail,
            Some(json!({ "id": "生存", "blocker": expected }))
        );
    }

    let refused: CommandError = CoreError::UpgradeNotRevertible {
        id: "生存".into(),
        reason: "此实例没有可回滚的升级".into(),
    }
    .into();
    assert_eq!(refused.code, code::UPGRADE_NOT_REVERTIBLE);
    assert_eq!(
        refused.message,
        "无法回滚实例「生存」的升级：此实例没有可回滚的升级"
    );
    assert_eq!(
        refused.detail,
        Some(json!({ "id": "生存", "reason": "此实例没有可回滚的升级" }))
    );

    // 升级失败或取消后退回也失败：报 instance_failed（取消时也不报 cancelled），message 与 detail 同时保留两边。
    let revert_io = || {
        Box::new(
            BaseError::Io {
                path: PathBuf::from("client.jar"),
                source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "被占用"),
            }
            .into(),
        )
    };
    let both: CommandError = CoreError::UpgradeRevertFailed {
        id: "生存".into(),
        cause: Box::new(
            DownloadError::Status {
                url: "http://x/installer.jar".into(),
                status: 503,
            }
            .into(),
        ),
        revert: revert_io(),
        reverted: false,
    }
    .into();
    assert_eq!(both.code, code::INSTANCE_FAILED);
    assert!(!both.is_cancelled());
    assert!(both.message.contains("installer.jar"), "{}", both.message);
    assert!(both.message.contains("client.jar"), "{}", both.message);
    let detail = both.detail.unwrap();
    assert_eq!(detail["id"], json!("生存"));
    assert!(detail["revert"]
        .as_str()
        .is_some_and(|text| text.contains("client.jar") && text.contains("被占用")));
    assert!(detail["causes"].as_array().is_some_and(|causes| causes
        .iter()
        .any(|c| c.as_str().is_some_and(|s| s.contains("installer.jar")))));

    let cancelled_both: CommandError = CoreError::UpgradeRevertFailed {
        id: "生存".into(),
        cause: Box::new(InstanceError::Cancelled.into()),
        revert: revert_io(),
        reverted: false,
    }
    .into();
    assert_eq!(cancelled_both.code, code::INSTANCE_FAILED);
    assert!(!cancelled_both.is_cancelled());
    assert!(cancelled_both.message.contains("已取消"));
    assert!(cancelled_both.message.contains("client.jar"));
}

/// 游戏目录的两种数据格式错误，从盘上的记号经关卡一路到命令错误：detail 的 path 是游戏目录而不是记号文件；
/// game_dir_data_too_new 的 written_by 只给形状核过的版本号与它的通道，记号里没写或形状不对时两项都是 null，
/// 原文也不进 message。两种 detail 的字段与同名的移动拦截项去掉 kind 之后一致。
#[tokio::test]
async fn game_dir_data_format_errors_carry_the_game_dir_and_a_trusted_writer() {
    use petalfall_core::data_format::{GuardMode, DATA_FORMAT};

    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_core::Petalfall::open(
        petalfall_core::PetalfallConfig::default(),
        tmp.path().to_path_buf(),
        tmp.path().join("config.json"),
    )
    .unwrap();
    let write_stamp = |dir: &Path, contents: &[u8]| {
        let stamp = dir.join(".petalfall").join("data-format.json");
        std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();
        std::fs::write(stamp, contents).unwrap();
    };
    let without_kind = |blocker: &MoveBlocker| {
        let mut fields = move_blocker_json(blocker);
        fields.as_object_mut().unwrap().remove("kind");
        fields
    };

    for (index, (raw, version, channel)) in [
        (Some("1.1.0-dev.57"), json!("1.1.0-dev.57"), json!("dev")),
        (Some("1.0.0-beta.5"), json!("1.0.0-beta.5"), json!("beta")),
        (Some("1.2.0"), json!("1.2.0"), json!("stable")),
        (Some("1.1.0-rc.1"), Value::Null, Value::Null),
        (Some("1.01.0"), Value::Null, Value::Null),
        (
            Some("1.1.0-dev.57 https://example.invalid/"),
            Value::Null,
            Value::Null,
        ),
        (None, Value::Null, Value::Null),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = tmp.path().join(format!("盘{index}")).join(".minecraft");
        let mut stamp = json!({ "data_format": u32::MAX });
        if let Some(raw) = raw {
            stamp["written_by"] = json!(raw);
        }
        write_stamp(&dir, stamp.to_string().as_bytes());

        let err: CommandError = petalfall
            .guard_game_dir_at(&dir, GuardMode::Use)
            .await
            .unwrap_err()
            .into();

        assert_eq!(err.code, code::GAME_DIR_DATA_TOO_NEW, "{raw:?}");
        let detail = json!({
            "path": dir.display().to_string(),
            "found": u32::MAX,
            "supported": DATA_FORMAT,
            "written_by": version,
            "written_by_channel": channel,
        });
        assert_eq!(err.detail.as_ref(), Some(&detail), "{raw:?}");
        if let Some(raw) = raw {
            assert!(!err.message.contains(raw), "{raw:?}：{}", err.message);
        }
        let blocker = MoveBlocker::DataTooNew {
            path: dir.clone(),
            found: u32::MAX,
            supported: DATA_FORMAT,
            written_by: raw.map(str::to_owned),
        };
        assert_eq!(without_kind(&blocker), detail, "{raw:?}");
    }

    let dir = tmp.path().join("坏记号").join(".minecraft");
    write_stamp(&dir, b"[2]");
    let err: CommandError = petalfall
        .guard_game_dir_at(&dir, GuardMode::Use)
        .await
        .unwrap_err()
        .into();
    assert_eq!(err.code, code::DATA_FORMAT_UNREADABLE);
    let detail = json!({
        "path": dir.display().to_string(),
        "reason": { "kind": "not_object", "found": "array" },
    });
    assert_eq!(err.detail.as_ref(), Some(&detail));
    let blocker = MoveBlocker::DataFormatUnreadable {
        path: dir.clone(),
        reason: StampProblem::NotObject {
            found: JsonKind::Array,
        },
    };
    assert_eq!(without_kind(&blocker), detail);
}

#[test]
fn bisect_refusals_carry_their_codes_and_details() {
    use petalfall_core::BisectUnsupportedReason;

    let unsupported: CommandError = CoreError::BisectUnsupported {
        version_id: "1.20.1-fabric".into(),
        reason: BisectUnsupportedReason::NoEnabledMods,
    }
    .into();
    assert_eq!(unsupported.code, code::BISECT_UNSUPPORTED);
    assert_eq!(
        unsupported.message,
        "实例 1.20.1-fabric 无法排查崩溃：没有已启用的 Mod"
    );
    assert_eq!(
        unsupported.detail.unwrap(),
        json!({ "id": "1.20.1-fabric", "reason": "no_enabled_mods" })
    );

    let vanilla: CommandError = CoreError::BisectUnsupported {
        version_id: "1.21.1".into(),
        reason: BisectUnsupportedReason::NoLoader,
    }
    .into();
    assert_eq!(vanilla.message, "实例 1.21.1 无法排查崩溃：未安装加载器");
    assert_eq!(
        vanilla.detail.unwrap(),
        json!({ "id": "1.21.1", "reason": "no_loader" })
    );

    let path = PathBuf::from(r"D:\games\.minecraft");
    let no_space: CommandError = CoreError::BisectNoSpace {
        path: path.clone(),
        needed: 3_758_096_384,
        available: 1_073_741_824,
    }
    .into();
    assert_eq!(no_space.code, code::BISECT_NO_SPACE);
    assert_eq!(
        no_space.message,
        format!(
            "磁盘空间不足：排查需复制约 3584 MB，{} 所在磁盘剩余 1024 MB",
            path.display()
        )
    );
    assert_eq!(
        no_space.detail.unwrap(),
        json!({
            "path": path.display().to_string(),
            "needed": 3_758_096_384_u64,
            "available": 1_073_741_824_u64,
        })
    );
}

#[test]
fn modpack_sync_errors_map_to_their_codes_with_parameters() {
    let alias = PathBuf::from(r"D:\Games\.minecraft\versions\Pack\config");
    let cases: Vec<(SyncError, &str, Option<Value>)> = vec![
        (
            SyncError::NotPlatformPack { id: "Pack".into() },
            code::MODPACK_SYNC_NOT_PLATFORM,
            Some(json!({ "id": "Pack" })),
        ),
        (
            SyncError::PlatformUnsupported {
                platform: "CurseForge",
            },
            code::MODPACK_SYNC_PLATFORM_UNSUPPORTED,
            Some(json!({ "platform": "CurseForge" })),
        ),
        (
            SyncError::IsolationOff { id: "Pack".into() },
            code::MODPACK_SYNC_ISOLATION_OFF,
            Some(json!({ "id": "Pack" })),
        ),
        (
            SyncError::AliasInPath {
                path: alias.clone(),
            },
            code::MODPACK_SYNC_ALIAS,
            Some(json!({ "path": alias.display().to_string() })),
        ),
        (
            SyncError::ProtectedPath {
                path: "saves/world/level.dat".into(),
            },
            code::MODPACK_SYNC_PROTECTED_PATH,
            Some(json!({ "path": "saves/world/level.dat" })),
        ),
        (
            SyncError::ApplyPending {
                id: "Pack".into(),
                to_version: "Ver67890".into(),
            },
            code::MODPACK_SYNC_PENDING,
            Some(json!({ "id": "Pack", "to_version": "Ver67890" })),
        ),
        (
            SyncError::PlanChanged {
                digest: "ab12".into(),
                unconfirmed: vec!["mass_delete".into()],
            },
            code::MODPACK_SYNC_PLAN_CHANGED,
            Some(json!({ "digest": "ab12", "unconfirmed": ["mass_delete"] })),
        ),
        (
            SyncError::Unverified {
                what: "整合包文件的来源".into(),
            },
            code::MODPACK_SYNC_UNVERIFIED,
            Some(json!({ "what": "整合包文件的来源" })),
        ),
        (
            SyncError::VersionNotInProject {
                version_id: "Ver67890".into(),
                project_id: "Sakura01".into(),
            },
            code::MODPACK_SYNC_VERSION_MISMATCH,
            Some(json!({ "version_id": "Ver67890", "project_id": "Sakura01" })),
        ),
        (
            SyncError::VersionUnavailable {
                version_id: "Ver67890".into(),
            },
            code::MODPACK_SYNC_VERSION_UNAVAILABLE,
            Some(json!({ "version_id": "Ver67890" })),
        ),
        (
            SyncError::PackHashMismatch {
                expected: "aa".into(),
                actual: "bb".into(),
            },
            code::MODPACK_SYNC_PACK_MISMATCH,
            Some(json!({ "expected": "aa", "actual": "bb" })),
        ),
        (
            SyncError::BackfillUnavailable {
                version_id: "Ver12345".into(),
            },
            code::MODPACK_SYNC_BACKFILL_UNAVAILABLE,
            Some(json!({ "version_id": "Ver12345" })),
        ),
        (
            SyncError::NoRollbackTarget,
            code::MODPACK_SYNC_NO_BACKUP,
            None,
        ),
        (
            SyncError::RollbackTargetUnlisted {
                version_id: "Ver12345".into(),
            },
            code::MODPACK_SYNC_ROLLBACK_UNLISTED,
            Some(json!({ "version_id": "Ver12345" })),
        ),
        (
            SyncError::DiskSpace {
                needed: 2048,
                available: 1024,
            },
            code::MODPACK_SYNC_DISK_SPACE,
            Some(json!({ "needed": 2048, "available": 1024 })),
        ),
        (
            SyncError::NothingPending { id: "Pack".into() },
            code::MODPACK_SYNC_NOTHING_PENDING,
            Some(json!({ "id": "Pack" })),
        ),
        (
            SyncError::LevelUnsupported {
                level: "auto".into(),
            },
            code::INVALID_ARGUMENT,
            Some(json!({ "field": "level", "value": "auto" })),
        ),
        (
            SyncError::AdoptUnavailable,
            code::MODPACK_SYNC_ADOPT_UNAVAILABLE,
            None,
        ),
    ];
    for (sync, expected_code, expected_detail) in cases {
        let message = sync.to_string();
        let err: CommandError = CoreError::from(sync).into();
        assert_eq!(err.code, expected_code, "{message}");
        assert_eq!(err.message, message);
        assert_eq!(err.detail, expected_detail, "{message}");
    }
}

/// 整合包给出的路径与版本只进 detail，不嵌进直接显示给玩家的原文。
#[test]
fn modpack_sync_messages_leave_pack_text_out() {
    let protected: CommandError = CoreError::from(SyncError::ProtectedPath {
        path: "saves/恶意/level.dat".into(),
    })
    .into();
    assert!(!protected.message.contains("恶意"));
    let pending: CommandError = CoreError::from(SyncError::ApplyPending {
        id: "Pack".into(),
        to_version: "Ver67890".into(),
    })
    .into();
    assert!(!pending.message.contains("Ver67890"));
    let unlisted: CommandError = CoreError::from(SyncError::RollbackTargetUnlisted {
        version_id: "Ver12345".into(),
    })
    .into();
    assert!(!unlisted.message.contains("Ver12345"));
}

#[test]
fn pack_gate_and_source_errors_map_codes_and_details() {
    let cases = [
        (
            CoreError::PackFileUnavailable {
                platform: "curseforge",
                project_id: "925200".into(),
                file_id: "5512345".into(),
                state: "withdrawn",
            },
            code::PACK_FILE_UNAVAILABLE,
            json!({
                "platform": "curseforge",
                "project_id": "925200",
                "file_id": "5512345",
                "state": "withdrawn",
            }),
        ),
        (
            CoreError::PackLinkInvalid {
                url: "https://example.com/pack".into(),
                reason: "unknown_host",
            },
            code::PACK_LINK_INVALID,
            json!({
                "url": "https://example.com/pack",
                "reason": "unknown_host",
            }),
        ),
        (
            CoreError::PackHashMismatch {
                expected: "0123456789abcdef0123456789abcdef".into(),
                actual: "fedcba9876543210fedcba9876543210".into(),
            },
            code::PACK_HASH_MISMATCH,
            json!({
                "expected": "0123456789abcdef0123456789abcdef",
                "actual": "fedcba9876543210fedcba9876543210",
            }),
        ),
        (
            CoreError::PackUpdatesSuspended {
                scope: "auto",
                platform: None,
            },
            code::PACK_UPDATES_SUSPENDED,
            json!({
                "scope": "auto",
                "platform": null,
            }),
        ),
        (
            CoreError::PackUpdatesSuspended {
                scope: "source",
                platform: Some(petalfall_core::Platform::CurseForge),
            },
            code::PACK_UPDATES_SUSPENDED,
            json!({
                "scope": "source",
                "platform": "curseforge",
            }),
        ),
        (
            CoreError::PackPreviewStale {
                id: "MyPack".into(),
            },
            code::PACK_PREVIEW_STALE,
            json!({ "id": "MyPack" }),
        ),
        (
            CoreError::PackRevoked {
                id: "MyPack".into(),
                scope: "version",
            },
            code::PACK_REVOKED,
            json!({
                "id": "MyPack",
                "scope": "version",
            }),
        ),
    ];

    for (core_err, expected_code, expected_detail) in cases {
        let message = core_err.to_string();
        let err: CommandError = core_err.into();
        assert_eq!(err.code, expected_code, "{message}");
        assert_eq!(err.message, message);
        assert_eq!(err.detail, Some(expected_detail), "{message}");
    }
}

#[test]
fn signed_sync_errors_map_all_codes_and_details() {
    use petalfall_base::minisign::SignatureError;
    use petalfall_core::pack_signed::publish::PublishRefusal;

    let cases = [
        (
            SignedSyncError::LinkInvalid("缺少公钥".into()),
            code::SIGNED_LINK_INVALID,
            Some(json!({ "reason": "缺少公钥" })),
        ),
        (
            SignedSyncError::Unreachable {
                url: "https://pack.example/manifest.json".into(),
                reason: "HTTP 503".into(),
            },
            code::SIGNED_MANIFEST_UNREACHABLE,
            Some(json!({
                "url": "https://pack.example/manifest.json",
                "reason": "HTTP 503",
            })),
        ),
        (
            SignedSyncError::Manifest(SyncManifestError::Invalid("缺少 format".into())),
            code::SIGNED_MANIFEST_INVALID,
            Some(json!({ "reason": "缺少 format" })),
        ),
        (
            SignedSyncError::Publish(PublishRefusal::FileTooLarge {
                path: "resourcepacks/big.zip".into(),
                size: 5_000_000_000,
                max: 4_294_967_296,
            }),
            code::SIGNED_MANIFEST_INVALID,
            Some(json!({
                "reason": "file_too_large",
                "path": "resourcepacks/big.zip",
                "size": 5_000_000_000_u64,
                "max": 4_294_967_296_u64,
            })),
        ),
        (
            SignedSyncError::Publish(PublishRefusal::FileChanged {
                path: PathBuf::from("D:/mc/config/a.toml"),
                expected_size: 1,
                expected_sha256: "aa".into(),
                actual_size: 2,
                actual_sha256: "bb".into(),
            }),
            code::SIGNED_MANIFEST_INVALID,
            Some(json!({ "reason": "file_changed", "path": "D:/mc/config/a.toml" })),
        ),
        (
            SignedSyncError::Manifest(SyncManifestError::Unsupported {
                capabilities: vec!["sync@2".into()],
            }),
            code::SIGNED_NEEDS_NEWER_LAUNCHER,
            Some(json!({ "capabilities": ["sync@2"] })),
        ),
        (
            SignedSyncError::Manifest(SyncManifestError::CommentMismatch("serial 不一致".into())),
            code::SIGNED_SIGNATURE_INVALID,
            Some(json!({ "reason": "serial 不一致" })),
        ),
        (
            SignedSyncError::UnknownSigner {
                key_id: Some("0123456789abcdef".into()),
            },
            code::SIGNED_UNKNOWN_SIGNER,
            Some(json!({ "key_id": "0123456789abcdef" })),
        ),
        (
            SignedSyncError::SignerRevoked,
            code::SIGNED_SIGNER_REVOKED,
            None,
        ),
        (
            SignedSyncError::PreviewStale,
            code::SIGNED_PREVIEW_STALE,
            None,
        ),
        (
            SignedSyncError::HostRefused("不在允许表内".into()),
            code::SIGNED_HOST_REFUSED,
            Some(json!({ "reason": "不在允许表内" })),
        ),
        (
            SignedSyncError::NotSubscribed("Lotus".into()),
            code::SIGNED_NOT_SUBSCRIBED,
            Some(json!({ "id": "Lotus" })),
        ),
        (
            SignedSyncError::IsolationOff,
            code::MODPACK_SYNC_ISOLATION_OFF,
            None,
        ),
        (
            SignedSyncError::RestrictedFilesDisabled { count: 3 },
            code::SIGNED_RESTRICTED_FILES_DISABLED,
            Some(json!({ "count": 3 })),
        ),
        (
            SignedSyncError::HttpOnlyDownloads {
                path: "mods/a.jar".into(),
            },
            code::SIGNED_HTTP_ONLY_DOWNLOADS,
            Some(json!({ "path": "mods/a.jar" })),
        ),
        (
            SignedSyncError::PassphraseWrong,
            code::PUBLISHER_PASSPHRASE_WRONG,
            None,
        ),
        (
            SignedSyncError::BackupRequired,
            code::PUBLISHER_BACKUP_REQUIRED,
            None,
        ),
        (
            SignedSyncError::BackupInvalid("不是 JSON".into()),
            code::PUBLISHER_BACKUP_INVALID,
            Some(json!({ "reason": "不是 JSON" })),
        ),
        (
            SignedSyncError::KeyMismatch,
            code::PUBLISHER_KEY_MISMATCH,
            None,
        ),
        (
            SignedSyncError::BackupPathMissing,
            code::INVALID_ARGUMENT,
            None,
        ),
        (
            SignedSyncError::PublisherExists("lotus-survival".into()),
            code::PUBLISHER_EXISTS,
            Some(json!({ "pack_id": "lotus-survival" })),
        ),
        (
            SignedSyncError::EpochExhausted,
            code::PUBLISHER_EPOCH_EXHAUSTED,
            None,
        ),
        (SignedSyncError::ClockOutOfRange, code::SYSTEM_CLOCK, None),
        (
            SignedSyncError::KeyOperationFailed("随机数源不可用".into()),
            code::PUBLISHER_KEY_FAILED,
            Some(json!({ "reason": "随机数源不可用" })),
        ),
        (
            SignedSyncError::SignerCorrupt("缺少私钥数据行".into()),
            code::PUBLISHER_SIGNER_CORRUPT,
            Some(json!({ "reason": "缺少私钥数据行" })),
        ),
        (
            SignedSyncError::DestinationNotEmpty(PathBuf::from("D:/out/pack")),
            code::PUBLISH_DESTINATION_NOT_EMPTY,
            Some(json!({ "path": "D:/out/pack" })),
        ),
    ];

    for (signed, expected_code, expected_detail) in cases {
        let err: CommandError = CoreError::from(signed).into();
        assert_eq!(err.code, expected_code);
        if let Some(expected_obj) = expected_detail {
            let actual = err.detail.expect("应携带 detail");
            for (key, value) in expected_obj.as_object().unwrap() {
                assert_eq!(&actual[key], value, "码 {expected_code} 字段 {key}");
            }
        } else if let Some(actual) = &err.detail {
            // 仅有 causes 链时允许保留，不应凭空插入额外字段。
            assert!(actual.as_object().unwrap().keys().all(|k| k == "causes"));
        }
    }

    // SignatureError 透传同样归到 signed_signature_invalid。
    let sig_err: CommandError = CoreError::from(SignedSyncError::Manifest(
        SyncManifestError::Signature(SignatureError::Invalid),
    ))
    .into();
    assert_eq!(sig_err.code, code::SIGNED_SIGNATURE_INVALID);
}
