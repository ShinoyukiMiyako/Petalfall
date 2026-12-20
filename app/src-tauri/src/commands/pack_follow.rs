//! 平台整合包链接解析、版本链接生成、自动跟随确认与转成普通实例命令。

use std::time::{SystemTime, UNIX_EPOCH};

use petalfall_core::pack_sync::store::load_state;
use petalfall_core::{
    is_safe_instance_id, parse_pack_link, read_instance_modpack, AutoFollowPreview, CoreError,
    DetachOutcome, InstancePackFacts, LedgerFileHash, PackLink, PackLinkPreview, RevocationHit,
    VersionLink,
};
use tauri::{AppHandle, State};

use crate::commands::instances::{InstanceActivity, InstanceLocks};
use crate::commands::CommandError;
use crate::facade::Facade;
use crate::revocation::RevocationState;

/// 解析平台整合包链接（工程页或版本页）并拉取预览事实。
#[tauri::command]
pub async fn resolve_pack_link(
    url: String,
    facade: State<'_, Facade>,
) -> Result<PackLinkPreview, CommandError> {
    resolve_pack_link_with(&facade, &url).await
}

pub(crate) async fn resolve_pack_link_with(
    facade: &Facade,
    url: &str,
) -> Result<PackLinkPreview, CommandError> {
    let link = parse_pack_link(url).map_err(|err| CoreError::PackLinkInvalid {
        url: url.to_owned(),
        reason: err.as_str(),
    })?;
    if matches!(link, PackLink::SignedSubscription) {
        return Err(CoreError::PackLinkInvalid {
            url: url.to_owned(),
            reason: "signed_subscription",
        }
        .into());
    }
    let petalfall = facade.snapshot().await;
    petalfall
        .resolve_pack_link(&link, url)
        .await
        .map_err(Into::into)
}

/// 生成实例当前版本的平台链接（有包哈希记录时附带校验片段）。
#[tauri::command]
pub async fn pack_version_link(
    id: String,
    facade: State<'_, Facade>,
) -> Result<VersionLink, CommandError> {
    pack_version_link_with(&facade, &id).await
}

pub(crate) async fn pack_version_link_with(
    facade: &Facade,
    id: &str,
) -> Result<VersionLink, CommandError> {
    let petalfall = facade.snapshot().await;
    petalfall.pack_version_link(id).await.map_err(Into::into)
}

/// 生成首次开启「自动」跟随前展示的确认预览与摘要。
#[tauri::command]
pub async fn auto_follow_preview(
    id: String,
    facade: State<'_, Facade>,
) -> Result<AutoFollowPreview, CommandError> {
    auto_follow_preview_with(&facade, &id).await
}

pub(crate) async fn auto_follow_preview_with(
    facade: &Facade,
    id: &str,
) -> Result<AutoFollowPreview, CommandError> {
    let petalfall = facade.snapshot().await;
    petalfall.auto_follow_preview(id).await.map_err(Into::into)
}

/// 校验预览摘要后开启实例的「自动」跟随，并写入归属快照与延迟设置。
#[tauri::command]
pub async fn enable_auto_follow(
    app: AppHandle,
    id: String,
    digest: String,
    delay_24h: bool,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    enable_auto_follow_with(
        &facade,
        &revocations,
        &locks,
        &app.package_info().version,
        &id,
        &digest,
        delay_24h,
        current_unix_ms(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn enable_auto_follow_with(
    facade: &Facade,
    revocations: &RevocationState,
    locks: &InstanceLocks,
    launcher_version: &semver::Version,
    id: &str,
    digest: &str,
    delay_24h: bool,
    now_ms: u64,
) -> Result<(), CommandError> {
    let petalfall = facade.snapshot().await;
    let revocation_list = revocations.current(facade).await;
    let switches = revocation_list
        .as_ref()
        .map(|list| list.switches_for(launcher_version));

    if let Some(switches) = &switches {
        if switches.stop_apply {
            return Err(CoreError::PackUpdatesSuspended {
                scope: "apply",
                platform: None,
            }
            .into());
        }
        if switches.stop_auto {
            return Err(CoreError::PackUpdatesSuspended {
                scope: "auto",
                platform: None,
            }
            .into());
        }
    }

    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;

    if let (Some(list), Some(switches)) = (revocation_list.as_deref(), switches.as_ref()) {
        if is_safe_instance_id(id) {
            let instance_dir = petalfall.game_dir().join("versions").join(id);
            if let Ok(Some(modpack)) = read_instance_modpack(&instance_dir).await {
                if let Some(platform) = modpack.platform {
                    if switches.stopped_sources.contains(&platform) {
                        return Err(CoreError::PackUpdatesSuspended {
                            scope: "source",
                            platform: Some(platform),
                        }
                        .into());
                    }
                    if let Some(project_id) = modpack.project_id.as_deref() {
                        let ledger_hashes: Vec<LedgerFileHash> =
                            match load_state(&instance_dir).await {
                                Ok(Some(state)) => state
                                    .files
                                    .into_iter()
                                    .filter(|file| !file.kept_away)
                                    .map(|file| LedgerFileHash {
                                        path: file.path,
                                        sha1: file.sha1,
                                        sha512: file.sha512,
                                    })
                                    .collect(),
                                _ => Vec::new(),
                            };
                        let facts = InstancePackFacts {
                            platform,
                            project_id,
                            version_id: modpack.version_id.as_deref(),
                            files: &ledger_hashes,
                        };
                        if let Some(hit) = list.match_instance(&facts) {
                            let scope = match hit {
                                RevocationHit::Project => "project",
                                RevocationHit::Version => "version",
                                RevocationHit::File { .. } => "file",
                            };
                            return Err(CoreError::PackRevoked {
                                id: id.to_owned(),
                                scope,
                            }
                            .into());
                        }
                    }
                }
            }
        }
    }

    petalfall
        .enable_auto_follow(id, digest, delay_24h, now_ms)
        .await
        .map_err(Into::into)
}

/// 开关「新版本发布满 24 小时再自动应用」。
#[tauri::command]
pub async fn set_auto_follow_delay(
    id: String,
    delay_24h: bool,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    set_auto_follow_delay_with(&facade, &locks, &id, delay_24h).await
}

pub(crate) async fn set_auto_follow_delay_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    delay_24h: bool,
) -> Result<(), CommandError> {
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    petalfall
        .set_auto_follow_delay(id, delay_24h)
        .await
        .map_err(Into::into)
}

/// 停用整合包受管 Mod 并移出整合包元数据，将实例转为普通实例。
#[tauri::command]
pub async fn detach_modpack(
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<DetachOutcome, CommandError> {
    detach_modpack_with(&facade, &locks, &id).await
}

pub(crate) async fn detach_modpack_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
) -> Result<DetachOutcome, CommandError> {
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    petalfall.detach_modpack(id).await.map_err(Into::into)
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use petalfall_core::pack_sync::hash::{checksum_bytes, ChecksumAlgo};
    use petalfall_core::pack_sync::model::VersionRef;
    use petalfall_core::pack_sync::policy::FilePolicy;
    use petalfall_core::pack_sync::store::{
        load_subscription, meta_dir, save_state, Established, FileOrigin, HashSource, LedgerFile,
        Lenient, PackRecord, Provenance, SyncState, SYNC_STATE_FORMAT,
    };
    use petalfall_core::{
        FollowLevel, InstanceModpack, IsolationPolicy, PackFormat, PackLoader, PackLoaderKind,
        Petalfall, PetalfallConfig, Platform, RevocationKillSwitch, RevocationList, RevokedHash,
        RevokedProject, RevokedVersion, SwitchLevel,
    };
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::commands::error::code;

    const INSTANCE: &str = "Petal Pack";
    const PACK_SHA512: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const MOD_SHA1: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    struct Fixture {
        _tmp: tempfile::TempDir,
        facade: Facade,
        dir: PathBuf,
    }

    async fn setup_fixture(base: &str) -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_path_buf();
        let game_dir = tmp.path().join(".minecraft");
        let config = PetalfallConfig {
            game_directory: Some(game_dir.clone()),
            isolation_policy: IsolationPolicy::All,
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::open(config, data_dir.clone(), data_dir.join("config.json"))
            .unwrap()
            .with_platform_bases(base, base);
        let dir = game_dir.join("versions").join(INSTANCE);
        tokio::fs::create_dir_all(dir.join("mods")).await.unwrap();
        tokio::fs::create_dir_all(meta_dir(&dir)).await.unwrap();
        tokio::fs::write(
            dir.join(format!("{INSTANCE}.json")),
            br#"{"id":"Petal Pack","inheritsFrom":"1.20.1"}"#,
        )
        .await
        .unwrap();
        Fixture {
            _tmp: tmp,
            facade: Facade::new(petalfall),
            dir,
        }
    }

    async fn write_modrinth_instance(dir: &Path) {
        let modpack = InstanceModpack {
            schema: 1,
            format: PackFormat::Modrinth,
            platform: Some(Platform::Modrinth),
            project_id: Some("PackMR01".into()),
            version_id: Some("v1".into()),
            name: "Petal Pack".into(),
            version: Some("1.0.0".into()),
            minecraft: "1.20.1".into(),
            loader: Some(PackLoader {
                kind: PackLoaderKind::Fabric,
                version: "0.16.0".into(),
            }),
            remote_files: 1,
            override_files: 0,
            installed_at: 1_767_225_600,
            recommended_ram_mb: None,
            source_format: None,
        };
        tokio::fs::write(
            meta_dir(dir).join("modpack.json"),
            serde_json::to_vec_pretty(&modpack).unwrap(),
        )
        .await
        .unwrap();

        let cs = checksum_bytes(b"mod-content", ChecksumAlgo::Sha1);
        let state = SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                platform: Some(Platform::Modrinth),
                project_id: Some("PackMR01".into()),
                version: Some(VersionRef {
                    version_id: "v1".into(),
                    version_number: Some("1.0.0".into()),
                    name: Some("1.0.0".into()),
                    published_at: Some("2026-01-01T00:00:00Z".into()),
                }),
                sha512: Some(PACK_SHA512.into()),
                size: Some(1024),
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.20.1".into(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: "0.16.0".into(),
                }),
                extra: Default::default(),
            },
            files: vec![LedgerFile {
                path: "mods/sodium.jar".into(),
                origin: Lenient::Known(FileOrigin::Remote),
                policy: Lenient::Known(FilePolicy::Managed),
                pack: cs.clone(),
                pack_size: 11,
                written: cs,
                size: 11,
                mtime_ms: None,
                sha512: None,
                sha1: Some(MOD_SHA1.into()),
                provenance: Lenient::Known(Provenance::Platform),
                project_id: Some("AANobbMI".into()),
                version_id: None,
                from_version: None,
                kept_away: false,
                extra: Default::default(),
            }],
            extra: Default::default(),
        };
        save_state(dir, &state).await.unwrap();
        tokio::fs::write(dir.join("mods").join("sodium.jar"), b"mod-content")
            .await
            .unwrap();
    }

    async fn mount_modrinth_pack_mocks(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path("/project/PackMR01"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "PackMR01",
                "slug": "petal-pack",
                "title": "Petal Pack",
                "description": "desc",
                "project_type": "modpack",
                "downloads": 5000,
                "published": "2025-06-01T00:00:00Z",
                "team": "team-petal",
                "organization": null,
                "status": "approved",
            })))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/PackMR01/members"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "team_id": "team-petal",
                    "user": { "username": "Alice" },
                    "role": "Owner",
                    "ordering": 0
                }
            ])))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/PackMR01/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "id": "v1",
                    "project_id": "PackMR01",
                    "name": "Petal Pack 1.0.0",
                    "version_number": "1.0.0",
                    "version_type": "release",
                    "status": "listed",
                    "date_published": "2026-01-01T00:00:00Z",
                    "game_versions": ["1.20.1"],
                    "loaders": ["fabric"],
                    "files": [{
                        "hashes": { "sha1": "0".repeat(40), "sha512": PACK_SHA512 },
                        "url": "https://cdn.modrinth.com/data/PackMR01/versions/v1/pack.mrpack",
                        "filename": "pack-1.0.0.mrpack",
                        "primary": true,
                        "size": 1024
                    }]
                }
            ])))
            .mount(server)
            .await;
    }

    fn empty_revocation_list() -> RevocationList {
        RevocationList {
            serial: 1,
            issued_at: "2026-12-01T00:00:00Z".into(),
            projects: Vec::new(),
            versions: Vec::new(),
            hashes: Vec::new(),
            signer_keys: Vec::new(),
            switches: Vec::new(),
        }
    }

    #[tokio::test]
    async fn resolve_pack_link_maps_invalid_and_signed_links_to_pack_link_invalid() {
        let server = MockServer::start().await;
        let fx = setup_fixture(&server.uri()).await;

        for (url, expected_reason) in [
            ("not a url", "not_url"),
            ("http://modrinth.com/modpack/foo", "not_https"),
            ("https://example.com/modpack/foo", "unknown_host"),
            ("https://modrinth.com/mod/sodium", "not_modpack"),
            (
                "https://modrinth.com/modpack/foo#petalfall-pack=1234",
                "bad_pack_hash",
            ),
            (
                "https://modrinth.com/modpack/foo#petalfall-key=abcdef",
                "signed_subscription",
            ),
        ] {
            let err = resolve_pack_link_with(&fx.facade, url).await.unwrap_err();
            assert_eq!(err.code, code::PACK_LINK_INVALID, "url={url}");
            assert_eq!(
                err.detail,
                Some(json!({ "url": url, "reason": expected_reason })),
                "url={url}"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resolve_pack_link_and_pack_version_link_roundtrip() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/petal-pack"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "PackMR01",
                "slug": "petal-pack",
                "title": "Petal Pack",
                "description": "desc",
                "project_type": "modpack",
                "downloads": 5000,
                "published": "2025-06-01T00:00:00Z",
                "team": "team-petal",
                "organization": null,
                "status": "approved",
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/PackMR01/members"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {
                    "team_id": "team-petal",
                    "user": { "username": "Alice" },
                    "role": "Owner",
                    "ordering": 0
                }
            ])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/PackMR01/version/1.0.0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "v1",
                "project_id": "PackMR01",
                "name": "Petal Pack 1.0.0",
                "version_number": "1.0.0",
                "version_type": "release",
                "status": "listed",
                "date_published": "2026-01-01T00:00:00Z",
                "files": [{
                    "hashes": { "sha1": "0".repeat(40), "sha512": PACK_SHA512 },
                    "url": "https://cdn.modrinth.com/data/PackMR01/versions/v1/pack.mrpack",
                    "filename": "pack-1.0.0.mrpack",
                    "primary": true,
                    "size": 1024
                }]
            })))
            .mount(&server)
            .await;

        let fx = setup_fixture(&server.uri()).await;
        write_modrinth_instance(&fx.dir).await;

        let prefix = &PACK_SHA512[..32];
        let input = format!(
            "https://modrinth.com/modpack/petal-pack/version/1.0.0#petalfall-pack={prefix}"
        );
        let preview = resolve_pack_link_with(&fx.facade, &input).await.unwrap();
        assert_eq!(preview.platform, Platform::Modrinth);
        assert_eq!(preview.project_id, "PackMR01");
        assert!(preview.resolved_from_slug);
        assert_eq!(preview.version_id.as_deref(), Some("v1"));
        assert_eq!(preview.pack_hash_matches, Some(true));

        let shared = pack_version_link_with(&fx.facade, INSTANCE).await.unwrap();
        assert!(shared.hashed);
        assert_eq!(
            shared.url,
            format!("https://modrinth.com/modpack/PackMR01/version/v1#petalfall-pack={prefix}")
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn preview_enable_delay_and_stale_digest_error_shape() {
        let server = MockServer::start().await;
        mount_modrinth_pack_mocks(&server).await;

        let fx = setup_fixture(&server.uri()).await;
        write_modrinth_instance(&fx.dir).await;
        let revocations = RevocationState::with_list(empty_revocation_list(), Some(1_000));
        let locks = InstanceLocks::default();
        let launcher_version = semver::Version::new(1, 0, 0);

        let preview = auto_follow_preview_with(&fx.facade, INSTANCE)
            .await
            .unwrap();
        assert_eq!(preview.project_id, "PackMR01");
        assert_eq!(preview.platform_files, 1);

        let stale = enable_auto_follow_with(
            &fx.facade,
            &revocations,
            &locks,
            &launcher_version,
            INSTANCE,
            "stale-digest",
            true,
            1_770_000_000_000,
        )
        .await
        .unwrap_err();
        assert_eq!(stale.code, code::PACK_PREVIEW_STALE);
        assert_eq!(stale.detail, Some(json!({ "id": INSTANCE })));

        enable_auto_follow_with(
            &fx.facade,
            &revocations,
            &locks,
            &launcher_version,
            INSTANCE,
            &preview.digest,
            true,
            1_770_000_000_000,
        )
        .await
        .unwrap();
        let saved = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert_eq!(saved.level, Lenient::Known(FollowLevel::Auto));
        assert!(saved.delay_24h);

        set_auto_follow_delay_with(&fx.facade, &locks, INSTANCE, false)
            .await
            .unwrap();
        let updated = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert!(!updated.delay_24h);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn enable_auto_follow_rejects_remote_switches_with_expected_code_and_detail() {
        let server = MockServer::start().await;
        mount_modrinth_pack_mocks(&server).await;

        let fx = setup_fixture(&server.uri()).await;
        write_modrinth_instance(&fx.dir).await;
        let locks = InstanceLocks::default();
        let launcher_version = semver::Version::new(1, 0, 0);

        for (level, expected_scope, expected_platform) in [
            (SwitchLevel::StopAuto, "auto", json!(null)),
            (SwitchLevel::StopApply, "apply", json!(null)),
            (
                SwitchLevel::StopSource(Platform::Modrinth),
                "source",
                json!("modrinth"),
            ),
        ] {
            let mut list = empty_revocation_list();
            list.switches.push(RevocationKillSwitch {
                level,
                from: None,
                to: None,
            });
            let revocations = RevocationState::with_list(list, Some(1_000));
            let err = enable_auto_follow_with(
                &fx.facade,
                &revocations,
                &locks,
                &launcher_version,
                INSTANCE,
                "any-digest",
                false,
                1_770_000_000_000,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::PACK_UPDATES_SUSPENDED);
            assert_eq!(
                err.detail,
                Some(json!({ "scope": expected_scope, "platform": expected_platform }))
            );
        }

        // 停用 CurseForge 来源不应阻止 Modrinth 实例开启自动更新。
        let preview = auto_follow_preview_with(&fx.facade, INSTANCE)
            .await
            .unwrap();
        let mut cf_only = empty_revocation_list();
        cf_only.switches.push(RevocationKillSwitch {
            level: SwitchLevel::StopSource(Platform::CurseForge),
            from: None,
            to: None,
        });
        let revocations = RevocationState::with_list(cf_only, Some(1_000));
        enable_auto_follow_with(
            &fx.facade,
            &revocations,
            &locks,
            &launcher_version,
            INSTANCE,
            &preview.digest,
            false,
            1_770_000_000_000,
        )
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn enable_auto_follow_evaluates_switch_version_bounds_with_runtime_version() {
        let server = MockServer::start().await;
        mount_modrinth_pack_mocks(&server).await;

        let fx = setup_fixture(&server.uri()).await;
        write_modrinth_instance(&fx.dir).await;
        let locks = InstanceLocks::default();
        let v_release = semver::Version::parse("1.0.0").unwrap();
        let v_dev = semver::Version::parse("1.0.0-dev.1").unwrap();
        let v_old = semver::Version::parse("0.9.9").unwrap();

        // from: "1.0.0-dev.1" 应拦截 1.0.0-dev.1 与 1.0.0，不能因恒定 0.1.0 被绕过。
        let mut from_list = empty_revocation_list();
        from_list.switches.push(RevocationKillSwitch {
            level: SwitchLevel::StopAuto,
            from: Some(v_dev.clone()),
            to: None,
        });
        let from_revocations = RevocationState::with_list(from_list, Some(1_000));
        for current in [&v_dev, &v_release] {
            let err = enable_auto_follow_with(
                &fx.facade,
                &from_revocations,
                &locks,
                current,
                INSTANCE,
                "any-digest",
                false,
                1_770_000_000_000,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::PACK_UPDATES_SUSPENDED);
            assert_eq!(
                err.detail,
                Some(json!({ "scope": "auto", "platform": null }))
            );
        }

        // to: "0.9.9" 应只拦旧版 0.9.9，不能误拦 1.0.0。
        let mut to_list = empty_revocation_list();
        to_list.switches.push(RevocationKillSwitch {
            level: SwitchLevel::StopApply,
            from: None,
            to: Some(v_old.clone()),
        });
        let to_revocations = RevocationState::with_list(to_list, Some(1_000));
        let blocked_old = enable_auto_follow_with(
            &fx.facade,
            &to_revocations,
            &locks,
            &v_old,
            INSTANCE,
            "any-digest",
            false,
            1_770_000_000_000,
        )
        .await
        .unwrap_err();
        assert_eq!(blocked_old.code, code::PACK_UPDATES_SUSPENDED);
        assert_eq!(
            blocked_old.detail,
            Some(json!({ "scope": "apply", "platform": null }))
        );

        let preview = auto_follow_preview_with(&fx.facade, INSTANCE)
            .await
            .unwrap();
        enable_auto_follow_with(
            &fx.facade,
            &to_revocations,
            &locks,
            &v_release,
            INSTANCE,
            &preview.digest,
            false,
            1_770_000_000_000,
        )
        .await
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn enable_auto_follow_rejects_revoked_project_version_and_file() {
        let server = MockServer::start().await;
        let fx = setup_fixture(&server.uri()).await;
        write_modrinth_instance(&fx.dir).await;
        let locks = InstanceLocks::default();
        let launcher_version = semver::Version::new(1, 0, 0);

        // 工程吊销
        {
            let mut list = empty_revocation_list();
            list.projects.push(RevokedProject {
                platform: Platform::Modrinth,
                project_id: "PackMR01".into(),
            });
            let revocations = RevocationState::with_list(list, Some(1_000));
            let err = enable_auto_follow_with(
                &fx.facade,
                &revocations,
                &locks,
                &launcher_version,
                INSTANCE,
                "any-digest",
                false,
                1_770_000_000_000,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::PACK_REVOKED);
            assert_eq!(
                err.detail,
                Some(json!({ "id": INSTANCE, "scope": "project" }))
            );
        }

        // 版本吊销
        {
            let mut list = empty_revocation_list();
            list.versions.push(RevokedVersion {
                platform: Platform::Modrinth,
                project_id: "PackMR01".into(),
                version_id: "v1".into(),
            });
            let revocations = RevocationState::with_list(list, Some(1_000));
            let err = enable_auto_follow_with(
                &fx.facade,
                &revocations,
                &locks,
                &launcher_version,
                INSTANCE,
                "any-digest",
                false,
                1_770_000_000_000,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::PACK_REVOKED);
            assert_eq!(
                err.detail,
                Some(json!({ "id": INSTANCE, "scope": "version" }))
            );
        }

        // 文件哈希吊销
        {
            let mut list = empty_revocation_list();
            list.hashes.push(RevokedHash {
                sha1: Some(MOD_SHA1.into()),
                sha512: None,
            });
            let revocations = RevocationState::with_list(list, Some(1_000));
            let err = enable_auto_follow_with(
                &fx.facade,
                &revocations,
                &locks,
                &launcher_version,
                INSTANCE,
                "any-digest",
                false,
                1_770_000_000_000,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::PACK_REVOKED);
            assert_eq!(err.detail, Some(json!({ "id": INSTANCE, "scope": "file" })));
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn enable_auto_follow_and_set_delay_report_instance_busy_on_lock_conflict() {
        let server = MockServer::start().await;
        mount_modrinth_pack_mocks(&server).await;

        let fx = setup_fixture(&server.uri()).await;
        write_modrinth_instance(&fx.dir).await;
        let revocations = RevocationState::with_list(empty_revocation_list(), Some(1_000));
        let locks = InstanceLocks::default();
        let launcher_version = semver::Version::new(1, 0, 0);

        let preview = auto_follow_preview_with(&fx.facade, INSTANCE)
            .await
            .unwrap();

        let game_dir = fx.facade.snapshot().await.game_dir().to_path_buf();
        let hold = locks
            .in_dir(&game_dir)
            .acquire(INSTANCE, InstanceActivity::Installing)
            .unwrap();

        let busy_enable = enable_auto_follow_with(
            &fx.facade,
            &revocations,
            &locks,
            &launcher_version,
            INSTANCE,
            &preview.digest,
            true,
            1_770_000_000_000,
        )
        .await
        .unwrap_err();
        assert_eq!(busy_enable.code, code::INSTANCE_BUSY);
        assert_eq!(
            busy_enable.detail,
            Some(json!({ "id": INSTANCE, "activity": "installing" }))
        );
        assert!(load_subscription(&fx.dir).await.unwrap().is_none());

        let busy_delay = set_auto_follow_delay_with(&fx.facade, &locks, INSTANCE, true)
            .await
            .unwrap_err();
        assert_eq!(busy_delay.code, code::INSTANCE_BUSY);
        assert_eq!(
            busy_delay.detail,
            Some(json!({ "id": INSTANCE, "activity": "installing" }))
        );
        assert!(load_subscription(&fx.dir).await.unwrap().is_none());

        drop(hold);

        enable_auto_follow_with(
            &fx.facade,
            &revocations,
            &locks,
            &launcher_version,
            INSTANCE,
            &preview.digest,
            true,
            1_770_000_000_000,
        )
        .await
        .unwrap();
        set_auto_follow_delay_with(&fx.facade, &locks, INSTANCE, false)
            .await
            .unwrap();
        let saved = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert_eq!(saved.level, Lenient::Known(FollowLevel::Auto));
        assert!(!saved.delay_24h);
    }

    #[tokio::test]
    async fn detach_modpack_reports_instance_busy_on_lock_conflict_and_succeeds_after_release() {
        let server = MockServer::start().await;
        let fx = setup_fixture(&server.uri()).await;
        write_modrinth_instance(&fx.dir).await;
        let locks = InstanceLocks::default();

        let game_dir = fx.facade.snapshot().await.game_dir().to_path_buf();
        let hold = locks
            .in_dir(&game_dir)
            .acquire(INSTANCE, InstanceActivity::Installing)
            .unwrap();

        let busy = detach_modpack_with(&fx.facade, &locks, INSTANCE)
            .await
            .unwrap_err();
        assert_eq!(busy.code, code::INSTANCE_BUSY);
        assert_eq!(
            busy.detail,
            Some(json!({ "id": INSTANCE, "activity": "installing" }))
        );
        assert!(read_instance_modpack(&fx.dir).await.unwrap().is_some());

        drop(hold);

        let outcome = detach_modpack_with(&fx.facade, &locks, INSTANCE)
            .await
            .unwrap();
        assert_eq!(outcome.disabled, 1);
        assert!(read_instance_modpack(&fx.dir).await.unwrap().is_none());
        assert!(fx.dir.join("mods").join("sodium.jar.disabled").is_file());
    }
}
