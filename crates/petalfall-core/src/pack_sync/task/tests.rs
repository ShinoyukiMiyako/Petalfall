use std::io::Write;

use petalfall_instance::IsolationPolicy;
use petalfall_modpack::{PackFormat, PackLoader};
use sha1::{Digest, Sha1};
use sha2::Sha512;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::config::PetalfallConfig;
use crate::event::CoreEvent;
use crate::instances::tests::{petalfall_at, vanilla_json, write_version};
use crate::modpack::{ImportSelection, ModpackSource};
use crate::modpack_summary::tests::mount_edge_cdn;
use crate::pack_sync::hash::{Checksum, ChecksumAlgo};
use crate::pack_sync::model::{DiskFile, PathKey, StashClass};
use crate::pack_sync::policy::FilePolicy;
use crate::pack_sync::store::{DelistKind, DelistSignal, FileOrigin, Provenance};

// ---- 只看本文件逻辑的用例 ----

#[test]
fn loader_steps_are_inserted_only_when_the_loader_moves() {
    use InstallPhase::*;
    assert_eq!(
        update_phases(&LineChange::Same, Some(PackLoaderKind::Fabric)),
        [ModpackSyncPlan, ModpackSyncFetch, ModpackSyncApply]
    );
    let loader_version = LineChange::LoaderVersion {
        from: "0.15.0".into(),
        to: "0.16.0".into(),
    };
    assert_eq!(
        update_phases(&loader_version, Some(PackLoaderKind::Quilt)),
        [ModpackSyncPlan, Downloads, ModpackSyncApply]
    );
    assert_eq!(
        update_phases(&loader_version, Some(PackLoaderKind::NeoForge)),
        [
            ModpackSyncPlan,
            Downloads,
            LoaderQueue,
            LoaderProcessors,
            ModpackSyncApply
        ]
    );
    let to_vanilla = LineChange::Line {
        from: PackLine {
            minecraft: "1.20.1".into(),
            loader: Some(PackLoaderKind::Forge),
        },
        to: PackLine {
            minecraft: "1.21.1".into(),
            loader: None,
        },
        loader_from: Some("47.2.0".into()),
        loader_to: None,
    };
    assert_eq!(
        update_phases(&to_vanilla, None),
        [ModpackSyncPlan, Downloads, ModpackSyncApply]
    );
}

#[test]
fn rewriting_the_step_table_keeps_the_step_already_announced() {
    // 开工时只报了复核计划这一步，改写后的表必须在同一位置留着它，否则播报器按违约处理。
    let announcer = PhaseAnnouncer::new(None, update_phases(&LineChange::Same, None));
    announcer.enter(InstallPhase::ModpackSyncPlan);
    let line = LineChange::LoaderVersion {
        from: "21.1.1".into(),
        to: "21.1.9".into(),
    };
    let announcer = PhaseAnnouncer::resume(
        None,
        announcer.revise(update_phases(&line, Some(PackLoaderKind::NeoForge))),
    );
    for phase in [
        InstallPhase::Downloads,
        InstallPhase::LoaderQueue,
        InstallPhase::LoaderProcessors,
        InstallPhase::ModpackSyncApply,
    ] {
        announcer.enter(phase);
    }
    announcer.check().unwrap();
}

fn item(path: &str, action: Action, size: u64) -> PlanItem {
    PlanItem {
        key: PathKey::of(path),
        path: path.into(),
        action,
        policy: FilePolicy::Managed,
        origin: FileOrigin::Override,
        provenance: Provenance::Bundled,
        project_id: None,
        title: None,
        as_disabled: false,
        expect: None,
        size,
        notes: Vec::new(),
    }
}

#[test]
fn only_files_put_into_place_need_room_in_the_staging_area() {
    let items = [
        item("mods/a.jar", Action::Add, 100),
        item(
            "mods/b.jar",
            Action::Replace {
                stash: StashClass::Player,
            },
            20,
        ),
        item("mods/c.jar", Action::Remove, 4_000),
        item("mods/d.jar", Action::Unlink, 4_000),
        item("mods/e.jar", Action::Adopt, 4_000),
        item("mods/f.jar", Action::Keep, 4_000),
        item("mods/g.exe", Action::Skip, 4_000),
    ];
    assert_eq!(staged_bytes(&items), 120);
    assert_eq!(staged_bytes(&[]), 0);
}

fn version_ref(id: &str, published_at: Option<&str>) -> VersionRef {
    VersionRef {
        version_id: id.into(),
        version_number: None,
        name: None,
        published_at: published_at.map(str::to_owned),
    }
}

fn signal(version_id: &str) -> DelistSignal {
    DelistSignal {
        kind: Lenient::Known(DelistKind::Version),
        version_id: version_id.into(),
        seen_at: 1,
        extra: Default::default(),
    }
}

#[test]
fn a_downgrade_pauses_following_and_an_ordinary_update_leaves_the_pause_alone() {
    let mut subscription = Subscription::platform_default();
    settle_subscription(
        &mut subscription,
        &version_ref("old", Some("2026-01-01T00:00:00Z")),
        true,
        42,
    );
    let pause = subscription.paused.clone().unwrap();
    assert_eq!(pause.reason, Lenient::Known(PauseReason::Downgrade));
    assert_eq!(pause.at, 42);

    // 回滚留下的暂停：普通的更新不替玩家恢复，也不改原因。
    let mut subscription = Subscription::platform_default();
    subscription.paused = Some(Pause {
        reason: Lenient::Known(PauseReason::Rollback),
        at: 7,
        extra: Default::default(),
    });
    settle_subscription(&mut subscription, &version_ref("new", None), false, 42);
    assert_eq!(
        subscription.paused.unwrap().reason,
        Lenient::Known(PauseReason::Rollback)
    );
}

#[test]
fn a_delist_signal_is_cleared_once_the_instance_moves_off_that_version() {
    let mut subscription = Subscription::platform_default();
    subscription.delisted = Some(signal("gone"));
    settle_subscription(&mut subscription, &version_ref("gone", None), false, 1);
    assert_eq!(
        subscription.delisted,
        Some(signal("gone")),
        "换到的就是被撤下的那一版"
    );

    settle_subscription(&mut subscription, &version_ref("other", None), false, 1);
    assert_eq!(subscription.delisted, None);
}

#[test]
fn the_latest_seen_publish_time_only_moves_forward() {
    let mut subscription = Subscription::platform_default();
    settle_subscription(
        &mut subscription,
        &version_ref("b", Some("2026-02-01T00:00:00Z")),
        false,
        1,
    );
    assert_eq!(
        subscription.latest_seen_published_at.as_deref(),
        Some("2026-02-01T00:00:00Z")
    );
    settle_subscription(
        &mut subscription,
        &version_ref("a", Some("2026-01-01T00:00:00Z")),
        true,
        1,
    );
    assert_eq!(
        subscription.latest_seen_published_at.as_deref(),
        Some("2026-02-01T00:00:00Z"),
        "降级不把见过的最晚时刻往回拨"
    );
    settle_subscription(&mut subscription, &version_ref("c", None), false, 1);
    assert_eq!(
        subscription.latest_seen_published_at.as_deref(),
        Some("2026-02-01T00:00:00Z")
    );
}

fn modpack(
    platform: Option<Platform>,
    project_id: Option<&str>,
    version_id: Option<&str>,
) -> InstanceModpack {
    InstanceModpack {
        schema: 1,
        format: PackFormat::Modrinth,
        platform,
        project_id: project_id.map(str::to_owned),
        version_id: version_id.map(str::to_owned),
        name: "测试包".into(),
        version: Some("1.0.0".into()),
        minecraft: "1.21.1".into(),
        loader: None,
        remote_files: 0,
        override_files: 0,
        installed_at: 0,
        recommended_ram_mb: None,
        source_format: None,
    }
}

#[test]
fn platform_packs_with_a_project_and_version_are_bound() {
    let (binding, current) = binding_of(
        "包",
        &modpack(Some(Platform::Modrinth), Some("proj"), Some("v1")),
    )
    .unwrap();
    assert_eq!(
        binding,
        Binding {
            platform: Platform::Modrinth,
            project_id: "proj".into()
        }
    );
    assert_eq!(current, "v1");

    let (cf_binding, cf_current) = binding_of(
        "包",
        &modpack(Some(Platform::CurseForge), Some("700"), Some("7001")),
    )
    .unwrap();
    assert_eq!(
        cf_binding,
        Binding {
            platform: Platform::CurseForge,
            project_id: "700".into()
        }
    );
    assert_eq!(cf_current, "7001");

    for record in [
        modpack(None, None, None),
        modpack(Some(Platform::Modrinth), None, Some("v1")),
        modpack(Some(Platform::Modrinth), Some("proj"), None),
        modpack(Some(Platform::CurseForge), None, Some("7001")),
        modpack(Some(Platform::CurseForge), Some("700"), None),
    ] {
        assert!(
            matches!(binding_of("包", &record), Err(SyncError::NotPlatformPack { id }) if id == "包"),
            "{record:?}"
        );
    }
}

#[test]
fn a_backfill_read_is_reused_only_where_it_answers_the_request() {
    let file = |checksum: Checksum, sha1: Option<&str>| DiskFile {
        path: "mods/a.jar".into(),
        disabled: false,
        size: 3,
        mtime_ms: Some(1),
        checksum,
        sha1: sha1.map(str::to_owned),
    };
    let request = |algo, want_sha1| DiskRequest {
        key: PathKey::of("mods/a.jar"),
        path: "mods/a.jar".into(),
        algo,
        want_sha1,
    };
    let read = |file: DiskFile| DiskSnapshot {
        files: HashMap::from([(PathKey::of("mods/a.jar"), file)]),
        extra_mods: 0,
    };
    let keys = HashSet::from([PathKey::of("mods/a.jar")]);
    let crc = read(file(Checksum::crc32(7), None));
    assert!(already_read(
        &crc,
        &request(ChecksumAlgo::Crc32, false),
        &keys
    ));
    assert!(
        !already_read(&crc, &request(ChecksumAlgo::Sha1, false), &keys),
        "算法不同"
    );
    assert!(
        !already_read(&crc, &request(ChecksumAlgo::Crc32, true), &keys),
        "还要 sha1"
    );
    let with_sha1 = read(file(Checksum::crc32(7), Some("ab")));
    assert!(already_read(
        &with_sha1,
        &request(ChecksumAlgo::Crc32, true),
        &keys
    ));
    assert!(
        !already_read(
            &DiskSnapshot::default(),
            &request(ChecksumAlgo::Crc32, false),
            &keys
        ),
        "那次没读到（盘上没有）的落点照常再看"
    );
    let mut disabled_file = file(Checksum::crc32(7), None);
    disabled_file.disabled = true;
    let disabled_snap = read(disabled_file);
    let keys_with_disabled = HashSet::from([
        PathKey::of("mods/a.jar"),
        PathKey::of("mods/a.jar.disabled"),
    ]);
    assert!(
        !already_read(
            &disabled_snap,
            &request(ChecksumAlgo::Crc32, false),
            &keys_with_disabled
        ),
        "新版把停用名当作独立落点时，不能沿用之前按停用名退回找到的快照"
    );
}

#[tokio::test]
async fn an_instance_running_from_the_shared_game_dir_is_not_updated_in_place() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    petalfall.set_isolation_policy(IsolationPolicy::Disabled);
    write_version(petalfall.game_dir(), "原版", &vanilla_json("原版"));

    let err = petalfall
        .plan_modpack_update("原版", "pv2", &PlanChoices::default(), None)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CoreError::PackSync(SyncError::IsolationOff { id }) if id == "原版"),
        "{err:?}"
    );
    let err = petalfall
        .begin_modpack_update("原版", "pv2")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CoreError::PackSync(SyncError::IsolationOff { .. })),
        "{err:?}"
    );
}

// ---- 整条路径：导入一个 Modrinth 夹具包再就地更新（依赖计划、暂存、应用等各模块的实现） ----

const INSTANCE: &str = "樱花包";
const PROJECT: &str = "proj";

/// 假平台上的一个整合包版本。覆盖文件都是文本，内容就是字节。
struct Release {
    id: &'static str,
    number: &'static str,
    published: &'static str,
    fabric: Option<&'static str>,
    overrides: &'static [(&'static str, &'static str)],
}

const V1: Release = Release {
    id: "pv1",
    number: "1.0.0",
    published: "2026-01-01T00:00:00Z",
    fabric: None,
    overrides: &[("mods/a-1.jar", "a1"), ("config/a.toml", "x=1")],
};

/// 换掉一个 Mod、多一个 Mod、改一份配置。
const V2: Release = Release {
    id: "pv2",
    number: "2.0.0",
    published: "2026-02-01T00:00:00Z",
    fabric: None,
    overrides: &[
        ("mods/a-2.jar", "a2"),
        ("mods/b.jar", "b"),
        ("config/a.toml", "x=2"),
    ],
};

const FABRIC_OLD: Release = Release {
    id: "pf1",
    number: "1.0.0",
    published: "2026-01-01T00:00:00Z",
    fabric: Some("0.15.0"),
    overrides: &[("mods/a.jar", "a")],
};

/// 只升 Fabric 版本，文件不变。
const FABRIC_NEW: Release = Release {
    id: "pf2",
    number: "1.0.1",
    published: "2026-02-01T00:00:00Z",
    fabric: Some("0.16.0"),
    overrides: &[("mods/a.jar", "a")],
};

fn pack_bytes(release: &Release) -> Vec<u8> {
    let mut dependencies = serde_json::json!({ "minecraft": "test" });
    if let Some(fabric) = release.fabric {
        dependencies["fabric-loader"] = fabric.into();
    }
    let index = serde_json::json!({
        "formatVersion": 1, "game": "minecraft", "versionId": release.number, "name": "测试包",
        "files": [], "dependencies": dependencies
    });
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("modrinth.index.json", options).unwrap();
    writer
        .write_all(&serde_json::to_vec(&index).unwrap())
        .unwrap();
    for (path, text) in release.overrides {
        writer
            .start_file(format!("overrides/{path}"), options)
            .unwrap();
        writer.write_all(text.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn version_json(server: &MockServer, release: &Release, pack: &[u8]) -> serde_json::Value {
    let loaders: Vec<&str> = release.fabric.map(|_| "fabric").into_iter().collect();
    serde_json::json!({
        "id": release.id, "project_id": PROJECT, "name": release.number,
        "version_number": release.number, "version_type": "release", "status": "listed",
        "date_published": release.published, "game_versions": ["test"], "loaders": loaders,
        "files": [{
            "hashes": { "sha1": hex(&Sha1::digest(pack)), "sha512": hex(&Sha512::digest(pack)) },
            "url": format!("{}/edge/{}.mrpack", server.uri(), release.id),
            "filename": format!("{}.mrpack", release.id), "primary": true, "size": pack.len()
        }]
    })
}

/// 在假平台上挂出这几个版本：逐个版本的信息与包（包地址照线上 CDN 的脾气：只跳转，跳转终点认 Range），工程的
/// 版本列表，以及按哈希反查与取工程标题（覆盖文件没有 SHA-512，反查不到什么）。
async fn mount_releases(server: &MockServer, releases: &[&Release]) {
    let mut listed = Vec::new();
    for release in releases {
        let pack = pack_bytes(release);
        let json = version_json(server, release, &pack);
        Mock::given(method("GET"))
            .and(path(format!("/version/{}", release.id)))
            .respond_with(ResponseTemplate::new(200).set_body_json(&json))
            .mount(server)
            .await;
        mount_edge_cdn(
            server,
            &format!("/edge/{}.mrpack", release.id),
            &format!("/media/{}.mrpack", release.id),
            pack,
        )
        .await;
        listed.push(json);
    }
    Mock::given(method("GET"))
        .and(path(format!("/project/{PROJECT}/version")))
        .respond_with(ResponseTemplate::new(200).set_body_json(listed))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/projects"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .mount(server)
        .await;
}

/// 空壳原版 test：版本 JSON 没有下载与库，装原版只落版本 JSON。
async fn mount_vanilla(server: &MockServer) {
    let base = server.uri();
    Mock::given(method("GET"))
        .and(path("/manifest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
        )))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/test.json"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"id":"test","type":"release","mainClass":"net.minecraft.client.main.Main"}"#,
        ))
        .mount(server)
        .await;
}

/// Fabric `version` 的 profile；JVM 参数里带上版本号，好从实例 JSON 认出用的是哪一版。
async fn mount_fabric(server: &MockServer, version: &str) {
    Mock::given(method("GET"))
        .and(path(format!(
            "/v2/versions/loader/test/{version}/profile/json"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            r#"{{"id":"fabric-loader-{version}-test","inheritsFrom":"test","type":"release",
                    "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                    "arguments":{{"game":[],"jvm":["-Dpetalfall.test.loader={version}"]}},
                    "libraries":[]}}"#
        )))
        .mount(server)
        .await;
}

fn petalfall_on(root: &Path, server: &MockServer) -> Petalfall {
    let mut petalfall = Petalfall::for_test(
        PetalfallConfig::default(),
        root.join("data"),
        root.join("mc"),
    )
    .with_manifest_url(format!("{}/manifest.json", server.uri()))
    .with_fabric_base(server.uri())
    .with_modrinth_base(server.uri());
    // 全局不隔离：实例靠导入时强制打开的隔离过前置核对。
    petalfall.set_isolation_policy(IsolationPolicy::Disabled);
    petalfall
}

async fn import(petalfall: &Petalfall, version_id: &str) -> PathBuf {
    petalfall
        .install_modpack(
            &ModpackSource::Platform {
                platform: Platform::Modrinth,
                project_id: PROJECT.into(),
                version_id: version_id.into(),
            },
            Some(INSTANCE),
            &ImportSelection::default(),
            "task-import",
            None,
        )
        .await
        .unwrap()
        .version_dir
}

fn reason_keys(planned: &PlannedUpdate) -> Vec<String> {
    let mut keys: Vec<String> = planned.reasons.iter().map(ConfirmReason::key).collect();
    keys.sort();
    keys
}

/// 照界面的做法更新：取计划，确认它给出的全部理由，带着摘要哈希开工。
async fn update_to(
    petalfall: &Petalfall,
    version_id: &str,
    events: Option<&EventSink>,
) -> Result<(PlannedUpdate, SyncOutcome)> {
    let planned = petalfall
        .plan_modpack_update(INSTANCE, version_id, &PlanChoices::default(), None)
        .await?;
    let target = petalfall.begin_modpack_update(INSTANCE, version_id).await?;
    let request = UpdateRequest {
        digest: planned.digest.clone(),
        confirmed: reason_keys(&planned),
        choices: PlanChoices::default(),
    };
    let outcome = petalfall
        .update_modpack(INSTANCE, target, &request, "task-update", events)
        .await?;
    Ok((planned, outcome))
}

fn put(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|err| panic!("读 {} 失败：{err}", path.display()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_imported_pack_is_updated_in_place_to_the_next_version() {
    let server = MockServer::start().await;
    mount_vanilla(&server).await;
    mount_releases(&server, &[&V1, &V2]).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_on(tmp.path(), &server);
    let dir = import(&petalfall, "pv1").await;
    // 账本外的文件：玩家自己放的 Mod 与存档。
    put(&dir.join("mods/mine.jar"), b"mine");
    put(&dir.join("saves/world/level.dat"), b"world");

    let planned = petalfall
        .plan_modpack_update(INSTANCE, "pv2", &PlanChoices::default(), None)
        .await
        .unwrap();
    assert_eq!(
        reason_keys(&planned),
        ["content:mods/a-2.jar", "content:mods/b.jar"],
        "整合包自带、不在平台上的 Mod 要先问"
    );
    let target = petalfall
        .begin_modpack_update(INSTANCE, "pv2")
        .await
        .unwrap();
    assert_eq!(
        planned.pack_bytes, target.desired.pack.size,
        "只有一份配置要核对，远端读就够，整包留到更新时再下"
    );
    assert_eq!(target.natural_versions, ["test"]);
    let staging = StagingDir::for_target(&dir, &target.desired);
    let request = UpdateRequest {
        digest: planned.digest.clone(),
        confirmed: reason_keys(&planned),
        choices: PlanChoices::default(),
    };
    let outcome = petalfall
        .update_modpack(INSTANCE, target, &request, "task-update", None)
        .await
        .unwrap();

    assert_eq!(outcome.version.version_id, "pv2");
    assert!(!outcome.loader_changed);
    assert!(outcome.unlinked.is_empty());
    assert!(!dir.join("mods/a-1.jar").exists(), "新版不再带的 Mod 移走");
    assert_eq!(read(&dir.join("mods/a-2.jar")), b"a2");
    assert_eq!(read(&dir.join("mods/b.jar")), b"b");
    assert_eq!(
        read(&dir.join("config/a.toml")),
        b"x=2",
        "没改过的配置换成新版"
    );
    assert_eq!(read(&dir.join("mods/mine.jar")), b"mine");
    assert_eq!(read(&dir.join("saves/world/level.dat")), b"world");

    let modpack = read_instance_modpack(&dir).await.unwrap().unwrap();
    assert_eq!(modpack.version_id.as_deref(), Some("pv2"));
    assert_eq!(modpack.version.as_deref(), Some("2.0.0"));
    let ledger = store::load_state(&dir).await.unwrap().unwrap();
    assert_eq!(
        ledger.pack.version.map(|version| version.version_id),
        Some("pv2".to_owned())
    );
    let mut tracked: Vec<String> = ledger.files.into_iter().map(|file| file.path).collect();
    tracked.sort();
    assert_eq!(tracked, ["config/a.toml", "mods/a-2.jar", "mods/b.jar"]);
    assert!(store::load_journal(&dir).await.unwrap().is_none());
    let history = store::load_history(&dir).await.unwrap();
    assert_eq!(history.entries.len(), 1);
    let entry = &history.entries[0];
    assert_eq!(entry.id, outcome.history_id);
    assert_eq!(entry.kind, Lenient::Known(HistoryKind::Update));
    assert_eq!(
        entry.from.as_ref().map(|from| from.version_id.as_str()),
        Some("pv1")
    );
    assert_eq!(entry.to.version_id, "pv2");
    assert!(!staging.root.exists(), "做完删掉这次的暂存区");
    let subscription = store::load_subscription(&dir).await.unwrap().unwrap();
    assert_eq!(subscription.paused, None);
    assert_eq!(
        subscription.latest_seen_published_at.as_deref(),
        Some(V2.published)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_whose_plan_no_longer_matches_what_was_confirmed_is_refused() {
    let server = MockServer::start().await;
    mount_vanilla(&server).await;
    mount_releases(&server, &[&V1, &V2]).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_on(tmp.path(), &server);
    let dir = import(&petalfall, "pv1").await;
    let planned = petalfall
        .plan_modpack_update(INSTANCE, "pv2", &PlanChoices::default(), None)
        .await
        .unwrap();
    let keys = reason_keys(&planned);
    assert!(!keys.is_empty());

    for (digest, confirmed, unconfirmed_expected) in [
        ("0".repeat(64), keys.clone(), Vec::new()),
        (planned.digest.clone(), Vec::new(), keys.clone()),
    ] {
        let target = petalfall
            .begin_modpack_update(INSTANCE, "pv2")
            .await
            .unwrap();
        let request = UpdateRequest {
            digest,
            confirmed,
            choices: PlanChoices::default(),
        };
        let err = petalfall
            .update_modpack(INSTANCE, target, &request, "task-update", None)
            .await
            .unwrap_err();
        match err {
            CoreError::PackSync(SyncError::PlanChanged {
                digest,
                mut unconfirmed,
            }) => {
                assert_eq!(digest, planned.digest, "带回此刻的哈希");
                unconfirmed.sort();
                assert_eq!(unconfirmed, unconfirmed_expected);
            }
            other => panic!("应报计划已变：{other:?}"),
        }
    }

    assert_eq!(read(&dir.join("mods/a-1.jar")), b"a1", "被拒的更新不动实例");
    assert!(!dir.join("mods/a-2.jar").exists());
    assert_eq!(read(&dir.join("config/a.toml")), b"x=1");
    let modpack = read_instance_modpack(&dir).await.unwrap().unwrap();
    assert_eq!(modpack.version_id.as_deref(), Some("pv1"));
    assert!(store::load_journal(&dir).await.unwrap().is_none());
    assert!(store::load_history(&dir).await.unwrap().entries.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_config_can_take_the_pack_version_afterwards_and_rollback_brings_the_edit_back() {
    let server = MockServer::start().await;
    mount_vanilla(&server).await;
    mount_releases(&server, &[&V1, &V2]).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_on(tmp.path(), &server);
    let dir = import(&petalfall, "pv1").await;
    put(&dir.join("config/a.toml"), b"x=mine");
    update_to(&petalfall, "pv2", None).await.unwrap();
    assert_eq!(read(&dir.join("config/a.toml")), b"x=mine");
    assert_eq!(
        petalfall.adoptable_pack_files(INSTANCE).await.unwrap(),
        ["config/a.toml"]
    );

    // 清单过时（不在账本里的路径）时整次拒绝，什么都不动。
    let err = petalfall
        .adopt_pack_files(
            INSTANCE,
            &["config/a.toml".into(), "config/gone.toml".into()],
            "task-adopt",
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, CoreError::PackSync(SyncError::AdoptUnavailable)),
        "{err:?}"
    );
    assert_eq!(read(&dir.join("config/a.toml")), b"x=mine");

    let outcome = petalfall
        .adopt_pack_files(INSTANCE, &["config/a.toml".into()], "task-adopt", None)
        .await
        .unwrap();
    assert_eq!(outcome.version.version_id, "pv2");
    assert_eq!(read(&dir.join("config/a.toml")), b"x=2");
    assert!(
        petalfall
            .adoptable_pack_files(INSTANCE)
            .await
            .unwrap()
            .is_empty()
    );
    let ledger = store::load_state(&dir).await.unwrap().unwrap();
    let tracked = ledger.index()[&PathKey::of("config/a.toml")].clone();
    assert_eq!(tracked.written, tracked.pack, "账本记成整合包写下的样子");
    assert!(store::load_journal(&dir).await.unwrap().is_none());
    let history = store::load_history(&dir).await.unwrap();
    let entry = history.entries.last().unwrap();
    assert_eq!(entry.id, outcome.history_id);
    assert_eq!(entry.kind, Lenient::Known(HistoryKind::Adopt));
    assert_eq!(entry.to.version_id, "pv2");
    assert_eq!(entry.player_backed_up, ["config/a.toml"]);
    let modpack = read_instance_modpack(&dir).await.unwrap().unwrap();
    assert_eq!(modpack.version_id.as_deref(), Some("pv2"), "版本不变");

    let status = petalfall.modpack_sync_status(INSTANCE).await.unwrap();
    let target = status.rollback_target.unwrap();
    assert_eq!(target.version.version_id, "pv1");
    assert_eq!(target.adopted_backups.len(), 1);
    petalfall
        .rollback_modpack(INSTANCE, &target.pack_backup, true, "task-rb", None)
        .await
        .unwrap();
    assert_eq!(
        read(&dir.join("config/a.toml")),
        b"x=mine",
        "回到上一版时放回改用之前玩家那份"
    );
    assert_eq!(read(&dir.join("mods/a-1.jar")), b"a1");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updating_to_an_older_version_pauses_following() {
    let server = MockServer::start().await;
    mount_vanilla(&server).await;
    mount_releases(&server, &[&V1, &V2]).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_on(tmp.path(), &server);
    let dir = import(&petalfall, "pv2").await;

    let (planned, outcome) = update_to(&petalfall, "pv1", None).await.unwrap();

    assert!(
        reason_keys(&planned).contains(&"downgrade".to_owned()),
        "{:?}",
        planned.reasons
    );
    assert_eq!(outcome.version.version_id, "pv1");
    assert_eq!(read(&dir.join("mods/a-1.jar")), b"a1");
    assert!(!dir.join("mods/b.jar").exists());
    let pause = store::load_subscription(&dir)
        .await
        .unwrap()
        .and_then(|subscription| subscription.paused)
        .expect("降级之后应写下暂停");
    assert_eq!(pause.reason, Lenient::Known(PauseReason::Downgrade));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loader_version_bump_is_carried_out_by_the_update() {
    use InstallPhase::*;
    let server = MockServer::start().await;
    mount_vanilla(&server).await;
    mount_fabric(&server, "0.15.0").await;
    mount_fabric(&server, "0.16.0").await;
    mount_releases(&server, &[&FABRIC_OLD, &FABRIC_NEW]).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_on(tmp.path(), &server);
    let dir = import(&petalfall, "pf1").await;
    let target = petalfall
        .begin_modpack_update(INSTANCE, "pf2")
        .await
        .unwrap();
    assert_eq!(
        target.natural_versions,
        ["test", "fabric-loader-0.16.0-test"]
    );

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (_, outcome) = update_to(&petalfall, "pf2", Some(&tx)).await.unwrap();
    drop(tx);

    let mut announced = None;
    while let Ok(event) = rx.try_recv() {
        if let CoreEvent::Phase { plan, .. } = event {
            announced = Some(plan);
        }
    }
    assert_eq!(
        announced.expect("更新任务应报步骤"),
        [ModpackSyncPlan, Downloads, ModpackSyncApply]
    );
    assert!(outcome.loader_changed);
    let json: serde_json::Value =
        serde_json::from_slice(&read(&dir.join(format!("{INSTANCE}.json")))).unwrap();
    assert_eq!(json["id"], INSTANCE);
    assert_eq!(
        json["arguments"]["jvm"][0],
        "-Dpetalfall.test.loader=0.16.0"
    );
    let modpack = read_instance_modpack(&dir).await.unwrap().unwrap();
    assert_eq!(
        modpack.loader,
        Some(PackLoader {
            kind: PackLoaderKind::Fabric,
            version: "0.16.0".into()
        })
    );
    assert!(
        petalfall
            .game_dir()
            .join("versions/fabric-loader-0.16.0-test")
            .is_dir()
    );
    assert_eq!(read(&dir.join("mods/a.jar")), b"a");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_instance_without_a_ledger_whose_imported_version_is_gone_cannot_be_planned() {
    let server = MockServer::start().await;
    mount_vanilla(&server).await;
    mount_releases(&server, &[&V1, &V2]).await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_on(tmp.path(), &server);
    let dir = import(&petalfall, "pv1").await;
    // 这项功能之前导入的实例没有账本；当初那一版之后被作者删了。
    std::fs::remove_file(store::meta_dir(&dir).join(store::SYNC_STATE_FILE)).unwrap();
    server.reset().await;
    mount_releases(&server, &[&V2]).await;

    let err = petalfall
        .plan_modpack_update(INSTANCE, "pv2", &PlanChoices::default(), None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            &err,
            CoreError::PackSync(SyncError::BackfillUnavailable { version_id }) if version_id == "pv1"
        ),
        "{err:?}"
    );
    assert!(
        store::load_state(&dir).await.unwrap().is_none(),
        "计划不落账"
    );
}

/// CurseForge 整合包接入计划与开工取目标：支持补账（容忍旧版中已归档的依赖）、换线识别与降级判定。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curseforge_pack_plans_with_backfill_and_begins_update() {
    use petalfall_modplatform::file_status;

    let server = MockServer::start().await;
    let cf_zip = |mc: &str, version: &str, files: serde_json::Value, overrides: &[(&str, &str)]| {
        let manifest = serde_json::json!({
            "minecraft": { "version": mc, "modLoaders": [] },
            "manifestType": "minecraftModpack",
            "manifestVersion": 1,
            "name": "测试 CF 包",
            "version": version,
            "files": files,
            "overrides": "overrides"
        });
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("manifest.json", options).unwrap();
        writer
            .write_all(&serde_json::to_vec(&manifest).unwrap())
            .unwrap();
        for (rel, body) in overrides {
            writer
                .start_file(format!("overrides/{rel}"), options)
                .unwrap();
            writer.write_all(body.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    };

    let pack_v1 = cf_zip(
        "test",
        "1.0.0",
        serde_json::json!([{ "projectID": 801, "fileID": 8001, "required": true }]),
        &[("config/a.toml", "x=1")],
    );
    let pack_v2 = cf_zip(
        "test-2",
        "2.0.0",
        serde_json::json!([{ "projectID": 802, "fileID": 8002, "required": true }]),
        &[("config/a.toml", "x=2")],
    );

    let mount_cf_pack = |file_id: u32, date: &'static str, pack: Vec<u8>| {
        let server = &server;
        async move {
            let len = pack.len();
            let sha1 = hex(&Sha1::digest(&pack));
            let edge = format!("/edge/cf-{file_id}.zip");
            let media = format!("/media/cf-{file_id}.zip");
            Mock::given(method("GET"))
                .and(path(format!("/v1/mods/700/files/{file_id}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "data": {
                        "id": file_id,
                        "modId": 700,
                        "displayName": format!("Pack {file_id}"),
                        "fileName": format!("pack-{file_id}.zip"),
                        "releaseType": 1,
                        "hashes": [{ "value": sha1, "algo": 1 }],
                        "fileDate": date,
                        "fileLength": len,
                        "downloadCount": 10,
                        "downloadUrl": format!("{}{edge}", server.uri()),
                        "gameVersions": ["test"],
                        "dependencies": [],
                        "fileFingerprint": 1,
                        "fileStatus": file_status::APPROVED,
                        "isAvailable": true
                    }
                })))
                .mount(server)
                .await;
            mount_edge_cdn(server, &edge, &media, pack).await;
        }
    };
    mount_cf_pack(7001, "2026-01-01T00:00:00Z", pack_v1).await;
    mount_cf_pack(7002, "2026-02-01T00:00:00Z", pack_v2).await;

    let old_mod_bytes = b"old-mod";
    let new_mod_bytes = b"new-mod";
    Mock::given(method("POST"))
        .and(path("/v1/mods/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                {
                    "id": 8001,
                    "modId": 801,
                    "displayName": "Old Mod",
                    "fileName": "old.jar",
                    "releaseType": 1,
                    "hashes": [{ "value": hex(&Sha1::digest(old_mod_bytes)), "algo": 1 }],
                    "fileDate": "2025-12-01T00:00:00Z",
                    "fileLength": old_mod_bytes.len(),
                    "downloadCount": 1,
                    "downloadUrl": null,
                    "gameVersions": ["test"],
                    "dependencies": [],
                    "fileFingerprint": 1,
                    "fileStatus": file_status::ARCHIVED,
                    "isAvailable": false
                },
                {
                    "id": 8002,
                    "modId": 802,
                    "displayName": "New Mod",
                    "fileName": "new.jar",
                    "releaseType": 1,
                    "hashes": [{ "value": hex(&Sha1::digest(new_mod_bytes)), "algo": 1 }],
                    "fileDate": "2026-01-15T00:00:00Z",
                    "fileLength": new_mod_bytes.len(),
                    "downloadCount": 1,
                    "downloadUrl": format!("{}/files/new.jar", server.uri()),
                    "gameVersions": ["test-2"],
                    "dependencies": [],
                    "fileFingerprint": 2,
                    "fileStatus": file_status::RELEASED,
                    "isAvailable": true
                }
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/mods"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                { "id": 801, "name": "Old", "slug": "old", "summary": "", "classId": 6 },
                { "id": 802, "name": "New", "slug": "new", "summary": "", "classId": 6 }
            ]
        })))
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_on(tmp.path(), &server)
        .with_curseforge_base(server.uri())
        .with_curseforge_key("cf-key");
    let dir = petalfall.game_dir().join("versions").join("CF包");
    write_version(petalfall.game_dir(), "CF包", &vanilla_json("CF包"));
    petalfall_instance::VersionSettingsStore::for_version_dir(&dir)
        .save(&petalfall_instance::VersionSettings {
            isolation: petalfall_instance::IsolationOverride::Enabled,
            ..Default::default()
        })
        .await
        .unwrap();
    put(&dir.join("mods/old.jar"), old_mod_bytes);
    put(&dir.join("config/a.toml"), b"x=1");
    crate::modpack::write_instance_modpack(
        &dir,
        &InstanceModpack {
            schema: 1,
            format: PackFormat::CurseForge,
            platform: Some(Platform::CurseForge),
            project_id: Some("700".into()),
            version_id: Some("7001".into()),
            name: "测试 CF 包".into(),
            version: Some("1.0.0".into()),
            minecraft: "test".into(),
            loader: None,
            remote_files: 1,
            override_files: 1,
            installed_at: 0,
            recommended_ram_mb: None,
            source_format: None,
        },
    )
    .await
    .unwrap();

    // 无账本老实例：先按 Backfill 容忍旧版中已归档的 8001，再规划更新到 7002（并检出换线）。
    let planned = petalfall
        .plan_modpack_update("CF包", "7002", &PlanChoices::default(), None)
        .await
        .unwrap();
    assert!(planned.plan.backfill.is_some());
    assert!(
        matches!(
            planned.plan.line_change,
            LineChange::Line { ref from, ref to, .. }
                if from.minecraft == "test" && to.minecraft == "test-2"
        ),
        "{:?}",
        planned.plan.line_change
    );
    assert!(reason_keys(&planned).contains(&"line_change".to_owned()));
    assert!(
        !planned
            .reasons
            .iter()
            .any(|reason| matches!(reason, ConfirmReason::Content { .. })),
        "CurseForge 平台正常 Mod 不应误触内容确认项: {:?}",
        planned.reasons
    );
    let new_mod_entry = planned
        .plan
        .ledger_after
        .files
        .iter()
        .find(|file| file.path == "mods/new.jar")
        .expect("账本应记录新放入的 CurseForge 平台 Mod");
    assert_eq!(
        new_mod_entry.provenance,
        Lenient::Known(Provenance::Platform)
    );
    assert_eq!(new_mod_entry.project_id.as_deref(), Some("802"));
    assert_eq!(new_mod_entry.version_id.as_deref(), Some("8002"));
    assert_eq!(planned.summary.added.len(), 1);
    assert_eq!(planned.summary.added[0].title.as_deref(), Some("New"));
    assert_eq!(planned.summary.removed.len(), 1);
    assert_eq!(planned.summary.removed[0].title.as_deref(), Some("Old"));

    let target = petalfall
        .begin_modpack_update("CF包", "7002")
        .await
        .unwrap();
    assert_eq!(
        target.desired.binding.as_ref().map(|b| b.platform),
        Some(Platform::CurseForge)
    );
    assert_eq!(target.desired.version.version_id, "7002");
    assert_eq!(target.natural_versions, ["test-2"]);
}

/// CurseForge 同线更新端到端核验：平台正常 Mod 归为 `Provenance::Platform`、不误触 `GateRule::ModsDir`、
/// 同工程改名更新正确配对；覆盖层夹带的 `overrides/mods/*.jar` 仍归为 `Provenance::Bundled` 并触发确认。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curseforge_platform_mods_skip_mods_dir_gate_while_overrides_require_confirm() {
    use crate::pack_sync::policy::GateRule;
    use petalfall_modplatform::file_status;

    let server = MockServer::start().await;
    let cf_zip = |version: &str, files: serde_json::Value, overrides: &[(&str, &str)]| {
        let manifest = serde_json::json!({
            "minecraft": { "version": "test", "modLoaders": [] },
            "manifestType": "minecraftModpack",
            "manifestVersion": 1,
            "name": "测试 CF 同线包",
            "version": version,
            "files": files,
            "overrides": "overrides"
        });
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("manifest.json", options).unwrap();
        writer
            .write_all(&serde_json::to_vec(&manifest).unwrap())
            .unwrap();
        for (rel, body) in overrides {
            writer
                .start_file(format!("overrides/{rel}"), options)
                .unwrap();
            writer.write_all(body.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    };

    let pack_v1 = cf_zip(
        "1.0.0",
        serde_json::json!([{ "projectID": 901, "fileID": 9001, "required": true }]),
        &[("config/keep1.toml", "a=1"), ("config/keep2.toml", "b=2")],
    );
    let pack_v2_clean = cf_zip(
        "1.1.0",
        serde_json::json!([
            { "projectID": 901, "fileID": 9002, "required": true },
            { "projectID": 902, "fileID": 9003, "required": true }
        ]),
        &[("config/keep1.toml", "a=1"), ("config/keep2.toml", "b=2")],
    );
    let pack_v3_bundled = cf_zip(
        "1.2.0",
        serde_json::json!([
            { "projectID": 901, "fileID": 9002, "required": true }
        ]),
        &[
            ("config/keep1.toml", "a=1"),
            ("config/keep2.toml", "b=2"),
            ("mods/bundled.jar", "not-from-platform"),
        ],
    );

    let mount_cf_pack = |file_id: u32, date: &'static str, pack: Vec<u8>| {
        let server = &server;
        async move {
            let len = pack.len();
            let sha1 = hex(&Sha1::digest(&pack));
            let edge = format!("/edge/cf-line-{file_id}.zip");
            let media = format!("/media/cf-line-{file_id}.zip");
            Mock::given(method("GET"))
                .and(path(format!("/v1/mods/710/files/{file_id}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "data": {
                        "id": file_id,
                        "modId": 710,
                        "displayName": format!("Pack {file_id}"),
                        "fileName": format!("pack-{file_id}.zip"),
                        "releaseType": 1,
                        "hashes": [{ "value": sha1, "algo": 1 }],
                        "fileDate": date,
                        "fileLength": len,
                        "downloadCount": 10,
                        "downloadUrl": format!("{}{edge}", server.uri()),
                        "gameVersions": ["test"],
                        "dependencies": [],
                        "fileFingerprint": 1,
                        "fileStatus": file_status::APPROVED,
                        "isAvailable": true
                    }
                })))
                .mount(server)
                .await;
            mount_edge_cdn(server, &edge, &media, pack).await;
        }
    };
    mount_cf_pack(7101, "2026-01-01T00:00:00Z", pack_v1).await;
    mount_cf_pack(7102, "2026-02-01T00:00:00Z", pack_v2_clean).await;
    mount_cf_pack(7103, "2026-03-01T00:00:00Z", pack_v3_bundled).await;

    let foo_v1 = b"foo-v1-bytes";
    let foo_v2 = b"foo-v2-bytes";
    let bar_v1 = b"bar-v1-bytes";
    Mock::given(method("POST"))
        .and(path("/v1/mods/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                {
                    "id": 9001,
                    "modId": 901,
                    "displayName": "Foo 1.0",
                    "fileName": "foo-1.0.jar",
                    "releaseType": 1,
                    "hashes": [{ "value": hex(&Sha1::digest(foo_v1)), "algo": 1 }],
                    "fileDate": "2026-01-01T00:00:00Z",
                    "fileLength": foo_v1.len(),
                    "downloadCount": 100,
                    "downloadUrl": format!("{}/files/foo-1.0.jar", server.uri()),
                    "gameVersions": ["test"],
                    "dependencies": [],
                    "fileFingerprint": 1,
                    "fileStatus": file_status::RELEASED,
                    "isAvailable": true
                },
                {
                    "id": 9002,
                    "modId": 901,
                    "displayName": "Foo 2.0",
                    "fileName": "foo-2.0.jar",
                    "releaseType": 1,
                    "hashes": [{ "value": hex(&Sha1::digest(foo_v2)), "algo": 1 }],
                    "fileDate": "2026-01-20T00:00:00Z",
                    "fileLength": foo_v2.len(),
                    "downloadCount": 100,
                    "downloadUrl": format!("{}/files/foo-2.0.jar", server.uri()),
                    "gameVersions": ["test"],
                    "dependencies": [],
                    "fileFingerprint": 2,
                    "fileStatus": file_status::RELEASED,
                    "isAvailable": true
                },
                {
                    "id": 9003,
                    "modId": 902,
                    "displayName": "Bar 1.0",
                    "fileName": "bar-1.0.jar",
                    "releaseType": 1,
                    "hashes": [{ "value": hex(&Sha1::digest(bar_v1)), "algo": 1 }],
                    "fileDate": "2026-01-25T00:00:00Z",
                    "fileLength": bar_v1.len(),
                    "downloadCount": 100,
                    "downloadUrl": format!("{}/files/bar-1.0.jar", server.uri()),
                    "gameVersions": ["test"],
                    "dependencies": [],
                    "fileFingerprint": 3,
                    "fileStatus": file_status::RELEASED,
                    "isAvailable": true
                }
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/mods"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                { "id": 901, "name": "Foo Mod", "slug": "foo", "summary": "", "classId": 6 },
                { "id": 902, "name": "Bar Mod", "slug": "bar", "summary": "", "classId": 6 }
            ]
        })))
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_on(tmp.path(), &server)
        .with_curseforge_base(server.uri())
        .with_curseforge_key("cf-key");
    let dir = petalfall.game_dir().join("versions").join("CF同线");
    write_version(petalfall.game_dir(), "CF同线", &vanilla_json("CF同线"));
    petalfall_instance::VersionSettingsStore::for_version_dir(&dir)
        .save(&petalfall_instance::VersionSettings {
            isolation: petalfall_instance::IsolationOverride::Enabled,
            ..Default::default()
        })
        .await
        .unwrap();
    put(&dir.join("mods/foo-1.0.jar"), foo_v1);
    put(&dir.join("config/keep1.toml"), b"a=1");
    put(&dir.join("config/keep2.toml"), b"b=2");
    crate::modpack::write_instance_modpack(
        &dir,
        &InstanceModpack {
            schema: 1,
            format: PackFormat::CurseForge,
            platform: Some(Platform::CurseForge),
            project_id: Some("710".into()),
            version_id: Some("7101".into()),
            name: "测试 CF 同线包".into(),
            version: Some("1.0.0".into()),
            minecraft: "test".into(),
            loader: None,
            remote_files: 1,
            override_files: 0,
            installed_at: 0,
            recommended_ram_mb: None,
            source_format: None,
        },
    )
    .await
    .unwrap();

    let clean = petalfall
        .plan_modpack_update("CF同线", "7102", &PlanChoices::default(), None)
        .await
        .unwrap();
    assert!(
        clean.reasons.is_empty(),
        "同线 CurseForge 平台 Mod 更新不应产生确认理由: {:?}",
        clean.reasons
    );
    assert_eq!(clean.summary.updated.len(), 1);
    assert_eq!(clean.summary.updated[0].path, "mods/foo-2.0.jar");
    assert_eq!(clean.summary.updated[0].title.as_deref(), Some("Foo Mod"));
    assert_eq!(clean.summary.added.len(), 1);
    assert_eq!(clean.summary.added[0].path, "mods/bar-1.0.jar");
    assert_eq!(clean.summary.added[0].title.as_deref(), Some("Bar Mod"));
    assert!(clean.summary.removed.is_empty());
    assert!(
        clean
            .plan
            .ledger_after
            .files
            .iter()
            .filter(|file| file.path.starts_with("mods/"))
            .all(|file| {
                file.provenance == Lenient::Known(Provenance::Platform)
                    && file.project_id.is_some()
                    && file.version_id.is_some()
            })
    );

    let bundled = petalfall
        .plan_modpack_update("CF同线", "7103", &PlanChoices::default(), None)
        .await
        .unwrap();
    assert_eq!(
        bundled.reasons,
        vec![ConfirmReason::Content {
            path: "mods/bundled.jar".into(),
            rule: GateRule::ModsDir,
        }]
    );
    let bundled_entry = bundled
        .plan
        .ledger_after
        .files
        .iter()
        .find(|file| file.path == "mods/bundled.jar")
        .expect("覆盖层 jar 应入账");
    assert_eq!(
        bundled_entry.provenance,
        Lenient::Known(Provenance::Bundled)
    );
    assert_eq!(bundled_entry.project_id, None);
}

/// CurseForge 完整就地更新后，暂存阶段本地算出的包文件 SHA-512 必须回填进 `sync-state.json`，
/// 使 `modpack_sync_status` 返回 `pack_sha512_known = true` 且 `pack_version_link` 附带 `#petalfall-pack=`。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curseforge_update_persists_computed_pack_sha512_and_enables_hashed_link() {
    use crate::pack_sync::store::HashSource;
    use petalfall_modplatform::file_status;
    use sha2::Sha512;

    let server = MockServer::start().await;
    let cf_zip = |version: &str, files: serde_json::Value, overrides: &[(&str, &str)]| {
        let manifest = serde_json::json!({
            "minecraft": { "version": "test", "modLoaders": [] },
            "manifestType": "minecraftModpack",
            "manifestVersion": 1,
            "name": "测试 CF 落盘包",
            "version": version,
            "files": files,
            "overrides": "overrides"
        });
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("manifest.json", options).unwrap();
        writer
            .write_all(&serde_json::to_vec(&manifest).unwrap())
            .unwrap();
        for (rel, body) in overrides {
            writer
                .start_file(format!("overrides/{rel}"), options)
                .unwrap();
            writer.write_all(body.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    };

    let pack_v1 = cf_zip(
        "1.0.0",
        serde_json::json!([{ "projectID": 911, "fileID": 9101, "required": true }]),
        &[("config/keep1.toml", "a=1"), ("config/keep2.toml", "b=2")],
    );
    let pack_v2 = cf_zip(
        "1.1.0",
        serde_json::json!([{ "projectID": 911, "fileID": 9102, "required": true }]),
        &[("config/keep1.toml", "a=1"), ("config/keep2.toml", "b=2")],
    );
    let expected_v2_sha512 = hex(&Sha512::digest(&pack_v2));
    let expected_v2_size = pack_v2.len() as u64;

    let mount_cf_pack = |file_id: u32, date: &'static str, pack: Vec<u8>| {
        let server = &server;
        async move {
            let len = pack.len();
            let sha1 = hex(&Sha1::digest(&pack));
            let edge = format!("/edge/cf-persist-{file_id}.zip");
            let media = format!("/media/cf-persist-{file_id}.zip");
            Mock::given(method("GET"))
                .and(path(format!("/v1/mods/720/files/{file_id}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "data": {
                        "id": file_id,
                        "modId": 720,
                        "displayName": format!("Pack {file_id}"),
                        "fileName": format!("pack-{file_id}.zip"),
                        "releaseType": 1,
                        "hashes": [{ "value": sha1, "algo": 1 }],
                        "fileDate": date,
                        "fileLength": len,
                        "downloadCount": 10,
                        "downloadUrl": format!("{}{edge}", server.uri()),
                        "gameVersions": ["test"],
                        "dependencies": [],
                        "fileFingerprint": 1,
                        "fileStatus": file_status::APPROVED,
                        "isAvailable": true
                    }
                })))
                .mount(server)
                .await;
            mount_edge_cdn(server, &edge, &media, pack).await;
        }
    };
    mount_cf_pack(7201, "2026-01-01T00:00:00Z", pack_v1).await;
    mount_cf_pack(7202, "2026-02-01T00:00:00Z", pack_v2).await;

    let mod_v1 = b"mod-v1-bytes";
    let mod_v2 = b"mod-v2-bytes";
    Mock::given(method("GET"))
        .and(path("/files/mod-2.0.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(mod_v2.to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/720"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": {
                "id": 720,
                "name": "测试 CF 落盘包",
                "slug": "cf-persist-pack",
                "summary": "",
                "classId": 4471
            }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/mods/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                {
                    "id": 9101,
                    "modId": 911,
                    "displayName": "Mod 1.0",
                    "fileName": "mod-1.0.jar",
                    "releaseType": 1,
                    "hashes": [{ "value": hex(&Sha1::digest(mod_v1)), "algo": 1 }],
                    "fileDate": "2026-01-01T00:00:00Z",
                    "fileLength": mod_v1.len(),
                    "downloadCount": 100,
                    "downloadUrl": format!("{}/files/mod-1.0.jar", server.uri()),
                    "gameVersions": ["test"],
                    "dependencies": [],
                    "fileFingerprint": 1,
                    "fileStatus": file_status::RELEASED,
                    "isAvailable": true
                },
                {
                    "id": 9102,
                    "modId": 911,
                    "displayName": "Mod 2.0",
                    "fileName": "mod-2.0.jar",
                    "releaseType": 1,
                    "hashes": [{ "value": hex(&Sha1::digest(mod_v2)), "algo": 1 }],
                    "fileDate": "2026-01-20T00:00:00Z",
                    "fileLength": mod_v2.len(),
                    "downloadCount": 100,
                    "downloadUrl": format!("{}/files/mod-2.0.jar", server.uri()),
                    "gameVersions": ["test"],
                    "dependencies": [],
                    "fileFingerprint": 2,
                    "fileStatus": file_status::RELEASED,
                    "isAvailable": true
                }
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/mods"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                { "id": 911, "name": "Demo Mod", "slug": "demo-mod", "summary": "", "classId": 6 }
            ]
        })))
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_on(tmp.path(), &server)
        .with_curseforge_base(server.uri())
        .with_curseforge_key("cf-key");
    let dir = petalfall.game_dir().join("versions").join("CF落盘");
    write_version(petalfall.game_dir(), "CF落盘", &vanilla_json("CF落盘"));
    petalfall_instance::VersionSettingsStore::for_version_dir(&dir)
        .save(&petalfall_instance::VersionSettings {
            isolation: petalfall_instance::IsolationOverride::Enabled,
            ..Default::default()
        })
        .await
        .unwrap();
    put(&dir.join("mods/mod-1.0.jar"), mod_v1);
    put(&dir.join("config/keep1.toml"), b"a=1");
    put(&dir.join("config/keep2.toml"), b"b=2");
    crate::modpack::write_instance_modpack(
        &dir,
        &InstanceModpack {
            schema: 1,
            format: PackFormat::CurseForge,
            platform: Some(Platform::CurseForge),
            project_id: Some("720".into()),
            version_id: Some("7201".into()),
            name: "测试 CF 落盘包".into(),
            version: Some("1.0.0".into()),
            minecraft: "test".into(),
            loader: None,
            remote_files: 1,
            override_files: 2,
            installed_at: 0,
            recommended_ram_mb: None,
            source_format: None,
        },
    )
    .await
    .unwrap();

    let planned = petalfall
        .plan_modpack_update("CF落盘", "7202", &PlanChoices::default(), None)
        .await
        .unwrap();
    assert!(planned.reasons.is_empty(), "{:?}", planned.reasons);
    let target = petalfall
        .begin_modpack_update("CF落盘", "7202")
        .await
        .unwrap();
    petalfall
        .update_modpack(
            "CF落盘",
            target,
            &UpdateRequest {
                digest: planned.digest,
                confirmed: Vec::new(),
                choices: PlanChoices::default(),
            },
            "task-cf-sha512",
            None,
        )
        .await
        .unwrap();

    let saved = store::load_state(&dir)
        .await
        .unwrap()
        .expect("更新后应有账本");
    assert_eq!(
        saved.pack.sha512.as_deref(),
        Some(expected_v2_sha512.as_str())
    );
    assert_eq!(saved.pack.size, Some(expected_v2_size));
    assert_eq!(saved.pack.hash_source, Lenient::Known(HashSource::Computed));

    let status = petalfall.modpack_sync_status("CF落盘").await.unwrap();
    assert!(status.pack_sha512_known);

    let link = petalfall.pack_version_link("CF落盘").await.unwrap();
    assert!(link.hashed);
    assert!(
        link.url
            .ends_with(&format!("#petalfall-pack={}", &expected_v2_sha512[..32])),
        "版本链接应携带前 32 位十六进制包哈希：{}",
        link.url
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_pack_end_to_end_update_status_and_rollback_without_modpack_json() {
    let server = MockServer::start().await;
    let mod_v1 = b"signed-mod-v1-bytes";
    let mod_v2 = b"signed-mod-v2-bytes";
    let sha256_v1 = {
        let cs = crate::pack_sync::hash::checksum_bytes(mod_v1, ChecksumAlgo::Sha256);
        cs.as_str().strip_prefix("sha256:").unwrap().to_owned()
    };
    let sha256_v2 = {
        let cs = crate::pack_sync::hash::checksum_bytes(mod_v2, ChecksumAlgo::Sha256);
        cs.as_str().strip_prefix("sha256:").unwrap().to_owned()
    };

    Mock::given(method("GET"))
        .and(path(format!("/files/{}/{}", &sha256_v1[..2], sha256_v1)))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(mod_v1.as_slice()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/files/{}/{}", &sha256_v2[..2], sha256_v2)))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(mod_v2.as_slice()))
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    petalfall.set_isolation_policy(IsolationPolicy::All);
    let id = "签名包";
    write_version(petalfall.game_dir(), id, &vanilla_json("1.21.1"));
    let version_dir = petalfall.game_dir().join("versions").join(id);

    let key = petalfall_base::minisign::generate_key("pass").unwrap();
    let manifest_url = Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
    let files_base = format!("{}/files/", server.uri());

    let sign_v = |serial: u64, sha256: &str, size: u64, moved_to: Option<&str>| {
        let mut body = serde_json::json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "lotus", "name": "莲花服" },
            "release": { "epoch": 1, "serial": serial, "version": format!("1.{serial}.0") },
            "game": { "minecraft": "1.21.1" },
            "recommended": { "memory_mb": 6144, "java_major": 21 },
            "files_base": files_base,
            "hosts": ["extra.lotus.example.org"],
            "files": [{
                "path": "mods/core.jar",
                "sha256": sha256,
                "size": size,
                "policy": "managed"
            }]
        });
        if let Some(to) = moved_to {
            body["moved_to"] = serde_json::json!(to);
        }
        let bytes = serde_json::to_vec_pretty(&body).unwrap();
        let parsed =
            petalfall_modpack::sync_manifest::parse_sync_manifest(&bytes, &manifest_url).unwrap();
        let comment = petalfall_modpack::sync_manifest::trusted_comment_for(&parsed);
        let sig =
            petalfall_base::minisign::sign_detached(&key.secret, "pass", &bytes, &comment).unwrap();
        petalfall_modpack::sync_manifest::open_signed_manifest(
            &bytes,
            &sig,
            &key.public,
            &manifest_url,
        )
        .unwrap()
    };

    let binding = SignedBinding {
        schema: crate::pack_signed::BINDING_SCHEMA,
        manifest_url: manifest_url.to_string(),
        signer: key.public.as_base64().to_owned(),
        epoch: 1,
        next_key: None,
        backup_keys: Vec::new(),
        mode: crate::pack_signed::SignedMode::Auto,
        groups: Vec::new(),
        known_groups: Vec::new(),
        confirmed_hosts: Vec::new(),
        allow_lan: true,
        paused: false,
        applied: None,
        recommended_memory_mb: None,
        java_major: None,
        subscribed_at: 1_767_225_600,
        checked_at_ms: None,
    };
    crate::pack_signed::write_binding(&version_dir, &binding)
        .await
        .unwrap();

    // 1. 首次对齐到 v1（无 modpack.json，无既有账本）。
    let seen_v1 = sign_v(1, &sha256_v1, mod_v1.len() as u64, None);
    crate::pack_signed::write_seen(&version_dir, &seen_v1)
        .await
        .unwrap();
    let planned1 = petalfall
        .plan_modpack_update(id, "signed-1-1", &PlanChoices::default(), None)
        .await
        .unwrap();
    assert!(planned1.reasons.is_empty());

    // 未确认新主机（extra.lotus.example.org）时，直接调用 update_modpack 必须被拒绝。
    let target1_unconfirmed = petalfall
        .begin_modpack_update(id, "signed-1-1")
        .await
        .unwrap();
    let err = petalfall
        .update_modpack(
            id,
            target1_unconfirmed,
            &UpdateRequest {
                digest: planned1.digest.clone(),
                confirmed: Vec::new(),
                choices: PlanChoices::default(),
            },
            "task-s1-reject",
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CoreError::PackSync(SyncError::PlanChanged { ref unconfirmed, .. })
                if unconfirmed.iter().any(|k| k == SIGNED_NEW_HOSTS_CONFIRM_KEY)
        ),
        "未确认新主机应被拒绝，实际：{err:?}"
    );
    let unchanged = read_binding(&version_dir).await.unwrap().unwrap();
    assert!(unchanged.confirmed_hosts.is_empty());

    // 显式确认新主机后正常完成首次对齐。
    let target1 = petalfall
        .begin_modpack_update(id, "signed-1-1")
        .await
        .unwrap();
    petalfall
        .update_modpack(
            id,
            target1,
            &UpdateRequest {
                digest: planned1.digest,
                confirmed: vec![SIGNED_NEW_HOSTS_CONFIRM_KEY.to_owned()],
                choices: PlanChoices::default(),
            },
            "task-s1",
            None,
        )
        .await
        .unwrap();

    assert_eq!(
        std::fs::read(version_dir.join("mods/core.jar")).unwrap(),
        mod_v1
    );
    assert!(
        read_instance_modpack(&version_dir).await.unwrap().is_none(),
        "签名档实例绝不写出 modpack.json"
    );
    let after1 = read_binding(&version_dir).await.unwrap().unwrap();
    assert_eq!(
        after1.applied,
        Some(petalfall_modpack::sync_manifest::ReleaseStamp {
            epoch: 1,
            serial: 1,
        })
    );
    assert_eq!(after1.recommended_memory_mb, Some(6144));
    assert_eq!(after1.java_major, Some(21));
    assert!(
        after1
            .confirmed_hosts
            .contains(&"extra.lotus.example.org".to_owned())
    );

    // 2. 更新到 v2（附带 moved_to），验证经门禁登记的新主机确认后可更新并保留旧主机。
    let seen_v2 = sign_v(
        2,
        &sha256_v2,
        mod_v2.len() as u64,
        Some("https://moved.lotus.example.org/manifest.json"),
    );
    crate::pack_signed::write_seen(&version_dir, &seen_v2)
        .await
        .unwrap();
    let planned2 = petalfall
        .plan_modpack_update(id, "signed-1-2", &PlanChoices::default(), None)
        .await
        .unwrap();
    // 模拟 pack_gate 返回 Confirm(NewHosts) 时登记的待确认凭证。
    crate::pack_signed::source::record_signed_host_confirmation(
        &version_dir,
        "signed-1-2",
        &planned2.digest,
        &["moved.lotus.example.org".to_owned()],
        Some("https://moved.lotus.example.org/manifest.json"),
    );
    let target2 = petalfall
        .begin_modpack_update(id, "signed-1-2")
        .await
        .unwrap();
    petalfall
        .update_modpack(
            id,
            target2,
            &UpdateRequest {
                digest: planned2.digest,
                confirmed: Vec::new(),
                choices: PlanChoices::default(),
            },
            "task-s2",
            None,
        )
        .await
        .unwrap();

    assert_eq!(
        std::fs::read(version_dir.join("mods/core.jar")).unwrap(),
        mod_v2
    );
    let after2 = read_binding(&version_dir).await.unwrap().unwrap();
    assert_eq!(
        after2.manifest_url,
        "https://moved.lotus.example.org/manifest.json"
    );
    assert!(
        after2
            .confirmed_hosts
            .contains(&"moved.lotus.example.org".to_owned())
    );
    assert!(
        after2.confirmed_hosts.contains(&"127.0.0.1".to_owned()),
        "迁址后应保留旧清单主机在 confirmed_hosts 中以便兼容旧 seen.json"
    );
    // 迁址后旧 seen.json 仍可通过 read_seen_with_fallback 校验。
    let new_url = Url::parse(&after2.manifest_url).unwrap();
    assert!(
        read_seen_with_fallback(&version_dir, &key.public, &new_url, &after2.confirmed_hosts)
            .await
            .unwrap()
            .is_some()
    );
    let moved_status = petalfall
        .get_signed_status_with(id, &|_: &SignerKey| false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        moved_status.state,
        crate::pack_signed::subscribe::SignedState::Ok,
        "迁址已落地，旧 seen.json 里的 moved_to 指向当前地址，卡上不再是已迁址"
    );

    // modpack_sync_status 在无 modpack.json 时返回 managed_mods 与 rollback_target。
    let status = petalfall.modpack_sync_status(id).await.unwrap();
    assert_eq!(status.binding, None);
    assert_eq!(status.managed_mods.len(), 1);
    assert_eq!(status.managed_mods[0].path, "mods/core.jar");
    let rb_target = status.rollback_target.expect("更新后应可回到上一版");
    assert_eq!(rb_target.version.version_id, "signed-1-1");

    // 回滚到 v1：文件还原、paused 置真、仍不产生 modpack.json。
    petalfall
        .rollback_modpack(id, &rb_target.pack_backup, false, "task-rb", None)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(version_dir.join("mods/core.jar")).unwrap(),
        mod_v1
    );
    assert!(read_instance_modpack(&version_dir).await.unwrap().is_none());
    let after_rb = read_binding(&version_dir).await.unwrap().unwrap();
    assert!(after_rb.paused);
    assert_eq!(
        after_rb.applied,
        Some(petalfall_modpack::sync_manifest::ReleaseStamp {
            epoch: 1,
            serial: 1,
        })
    );
    let history = petalfall.modpack_update_history(id).await.unwrap();
    assert_eq!(history.len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signed_pack_config_kept_on_update_can_take_the_pack_version_afterwards() {
    let server = MockServer::start().await;
    let jar = b"signed-core-jar".as_slice();
    let cfg_v1 = b"x=1".as_slice();
    let cfg_v2 = b"x=2".as_slice();
    let sha256 = |bytes: &[u8]| {
        crate::pack_sync::hash::checksum_bytes(bytes, ChecksumAlgo::Sha256)
            .as_str()
            .strip_prefix("sha256:")
            .unwrap()
            .to_owned()
    };
    for body in [jar, cfg_v1, cfg_v2] {
        let hex = sha256(body);
        Mock::given(method("GET"))
            .and(path(format!("/files/{}/{}", &hex[..2], hex)))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&server)
            .await;
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    petalfall.set_isolation_policy(IsolationPolicy::All);
    let id = "签名包";
    write_version(petalfall.game_dir(), id, &vanilla_json("1.21.1"));
    let dir = petalfall.game_dir().join("versions").join(id);

    let key = petalfall_base::minisign::generate_key("pass").unwrap();
    let manifest_url = Url::parse(&format!("{}/manifest.json", server.uri())).unwrap();
    let files_base = format!("{}/files/", server.uri());
    let sign_v = |serial: u64, cfg: &[u8]| {
        let body = serde_json::json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": "lotus", "name": "莲花服" },
            "release": { "epoch": 1, "serial": serial, "version": format!("1.{serial}.0") },
            "game": { "minecraft": "1.21.1" },
            "files_base": files_base,
            "files": [
                { "path": "mods/core.jar", "sha256": sha256(jar), "size": jar.len(), "policy": "managed" },
                { "path": "config/a.toml", "sha256": sha256(cfg), "size": cfg.len(), "policy": "soft" }
            ]
        });
        let bytes = serde_json::to_vec_pretty(&body).unwrap();
        let parsed =
            petalfall_modpack::sync_manifest::parse_sync_manifest(&bytes, &manifest_url).unwrap();
        let comment = petalfall_modpack::sync_manifest::trusted_comment_for(&parsed);
        let sig =
            petalfall_base::minisign::sign_detached(&key.secret, "pass", &bytes, &comment).unwrap();
        petalfall_modpack::sync_manifest::open_signed_manifest(
            &bytes,
            &sig,
            &key.public,
            &manifest_url,
        )
        .unwrap()
    };
    let binding = SignedBinding {
        schema: crate::pack_signed::BINDING_SCHEMA,
        manifest_url: manifest_url.to_string(),
        signer: key.public.as_base64().to_owned(),
        epoch: 1,
        next_key: None,
        backup_keys: Vec::new(),
        mode: crate::pack_signed::SignedMode::Auto,
        groups: Vec::new(),
        known_groups: Vec::new(),
        confirmed_hosts: Vec::new(),
        allow_lan: true,
        paused: false,
        applied: None,
        recommended_memory_mb: None,
        java_major: None,
        subscribed_at: 1_767_225_600,
        checked_at_ms: None,
    };
    crate::pack_signed::write_binding(&dir, &binding)
        .await
        .unwrap();
    let align = |version_id: &'static str, task_id: &'static str| {
        let petalfall = &petalfall;
        async move {
            let planned = petalfall
                .plan_modpack_update(id, version_id, &PlanChoices::default(), None)
                .await
                .unwrap();
            let target = petalfall
                .begin_modpack_update(id, version_id)
                .await
                .unwrap();
            petalfall
                .update_modpack(
                    id,
                    target,
                    &UpdateRequest {
                        digest: planned.digest,
                        confirmed: vec![SIGNED_NEW_HOSTS_CONFIRM_KEY.to_owned()],
                        choices: PlanChoices::default(),
                    },
                    task_id,
                    None,
                )
                .await
                .unwrap();
        }
    };

    crate::pack_signed::write_seen(&dir, &sign_v(1, cfg_v1))
        .await
        .unwrap();
    align("signed-1-1", "task-s1").await;
    std::fs::write(dir.join("config/a.toml"), b"x=mine").unwrap();
    crate::pack_signed::write_seen(&dir, &sign_v(2, cfg_v2))
        .await
        .unwrap();
    align("signed-1-2", "task-s2").await;
    assert_eq!(std::fs::read(dir.join("config/a.toml")).unwrap(), b"x=mine");
    assert_eq!(
        petalfall.adoptable_pack_files(id).await.unwrap(),
        ["config/a.toml"]
    );

    let outcome = petalfall
        .adopt_pack_files(id, &["config/a.toml".into()], "task-adopt", None)
        .await
        .unwrap();
    assert_eq!(outcome.version.version_id, "signed-1-2");
    assert_eq!(std::fs::read(dir.join("config/a.toml")).unwrap(), cfg_v2);
    assert!(petalfall.adoptable_pack_files(id).await.unwrap().is_empty());
    assert!(
        read_instance_modpack(&dir).await.unwrap().is_none(),
        "签名档实例绝不写出 modpack.json"
    );
    let bound = read_binding(&dir).await.unwrap().unwrap();
    assert_eq!(
        bound.applied,
        Some(petalfall_modpack::sync_manifest::ReleaseStamp {
            epoch: 1,
            serial: 2,
        })
    );
    let history = store::load_history(&dir).await.unwrap();
    let entry = history.entries.last().unwrap();
    assert_eq!(entry.kind, Lenient::Known(HistoryKind::Adopt));
    assert_eq!(entry.player_backed_up, ["config/a.toml"]);

    let target = petalfall
        .modpack_sync_status(id)
        .await
        .unwrap()
        .rollback_target
        .expect("更新后应可回到上一版");
    assert_eq!(target.version.version_id, "signed-1-1");
    assert_eq!(target.adopted_backups.len(), 1);
    petalfall
        .rollback_modpack(id, &target.pack_backup, false, "task-rb", None)
        .await
        .unwrap();
    assert_eq!(std::fs::read(dir.join("config/a.toml")).unwrap(), b"x=mine");
    assert!(
        petalfall.adoptable_pack_files(id).await.unwrap().is_empty(),
        "缓存的已验签清单仍是回去之前那一版，取不到当前版本的内容，不列"
    );
}

#[tokio::test]
async fn finish_modpack_update_complete_settles_all_signed_binding_fields() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let game_dir = dir.path().join(".minecraft");
    std::fs::create_dir_all(&data_dir).unwrap();
    let id = "续做签名包";
    let version_dir = game_dir.join("versions").join(id);
    std::fs::create_dir_all(&version_dir).unwrap();
    std::fs::write(
        version_dir.join(format!("{id}.json")),
        serde_json::to_vec(&serde_json::json!({ "id": id, "type": "release" })).unwrap(),
    )
    .unwrap();

    let key = petalfall_base::minisign::generate_key("finish-signed-pass").unwrap();
    let initial_binding = SignedBinding {
        schema: crate::pack_signed::BINDING_SCHEMA,
        manifest_url: "https://old.lotus.example.org/manifest.json".into(),
        signer: key.public.as_base64().to_owned(),
        epoch: 1,
        next_key: None,
        backup_keys: Vec::new(),
        mode: crate::pack_signed::SignedMode::Auto,
        groups: vec!["shaders".into()],
        known_groups: vec!["shaders".into()],
        confirmed_hosts: Vec::new(),
        allow_lan: false,
        paused: true,
        applied: Some(petalfall_modpack::sync_manifest::ReleaseStamp {
            epoch: 1,
            serial: 1,
        }),
        recommended_memory_mb: Some(4096),
        java_major: Some(17),
        subscribed_at: 1_767_225_600,
        checked_at_ms: None,
    };
    crate::pack_signed::write_binding(&version_dir, &initial_binding)
        .await
        .unwrap();

    let stamp = petalfall_modpack::sync_manifest::ReleaseStamp {
        epoch: 1,
        serial: 2,
    };
    let desired = DesiredState {
        binding: None,
        signed: Some(super::super::model::SignedDesired {
            pack_id: "lotus".into(),
            stamp: stamp.clone(),
            manifest_url: initial_binding.manifest_url.clone(),
            moved_to: Some("https://new.lotus.example.org/manifest.json".into()),
            confirmed_hosts_add: vec![
                "cdn2.lotus.example.org".into(),
                "new.lotus.example.org".into(),
            ],
            java_major: Some(21),
            new_known_groups: vec!["shaders".into(), "music".into(), "voice".into()],
            new_selected_groups: vec!["shaders".into(), "music".into()],
            update_notes: Some("修复若干问题".into()),
        }),
        version: VersionRef {
            version_id: "signed-1-2".into(),
            version_number: Some("2.0.0".into()),
            name: Some("Lotus".into()),
            published_at: None,
        },
        pack: PackFile {
            url: String::new(),
            file_name: String::new(),
            sha1: None,
            sha512: None,
            size: 0,
            send_cdn_credential: false,
        },
        name: "Lotus".into(),
        minecraft: "1.21.1".into(),
        loader: None,
        recommended_ram_mb: Some(8192),
        source_format: None,
        files: Vec::new(),
        remote_files: 0,
        override_files: 0,
    };
    let ledger_before = SyncState {
        format: SYNC_STATE_FORMAT,
        established: Lenient::Known(Established::Import),
        established_at: 100,
        pack: PackRecord {
            platform: None,
            project_id: None,
            version: Some(VersionRef {
                version_id: "signed-1-1".into(),
                version_number: Some("1.0.0".into()),
                name: Some("Lotus".into()),
                published_at: None,
            }),
            sha512: None,
            size: None,
            hash_source: Lenient::Known(HashSource::Computed),
            minecraft: "1.21.1".into(),
            loader: None,
            extra: Default::default(),
        },
        files: Vec::new(),
        extra: Default::default(),
    };
    let mut ledger_after = ledger_before.clone();
    ledger_after.pack.version = Some(desired.version.clone());

    let plan = super::super::model::Plan {
        from: ledger_before.pack.version.clone(),
        target: desired.version.clone(),
        target_key: desired.key(),
        line_change: LineChange::Same,
        items: Vec::new(),
        unchanged: 0,
        tracked_before: 0,
        download_bytes: 0,
        ledger_after,
        backfill: None,
    };
    let staging = StagingDir::for_target(&version_dir, &desired);
    let history = summary::history_entry(
        "u-finish",
        200,
        HistoryKind::Update,
        &plan,
        &super::super::model::PlanSummary::default(),
    );
    let (journal, _backups) = apply::build_journal(
        &version_dir,
        id,
        JournalInputs {
            update_id: "u-finish",
            task_id: "t-finish",
            kind: JournalKind::Update,
            plan: &plan,
            staged: &super::super::model::StagedSet::default(),
            staged_pack: None,
            staging: &staging,
            loader: None,
            ledger_before: Some(&ledger_before),
            modpack_before: None,
            desired: &desired,
            history,
            now: 200,
        },
    )
    .await
    .unwrap();
    store::save_journal(&version_dir, &journal).await.unwrap();

    let mut petalfall = Petalfall::for_test(
        crate::config::PetalfallConfig::default(),
        data_dir,
        game_dir,
    );
    petalfall.set_isolation_policy(petalfall_instance::IsolationPolicy::All);
    petalfall
        .finish_modpack_update(id, super::super::model::FinishMode::Complete, None)
        .await
        .unwrap();

    let settled = read_binding(&version_dir).await.unwrap().unwrap();
    assert_eq!(settled.applied, Some(stamp));
    assert!(!settled.paused, "续做完成应解除 paused");
    assert!(!settled.allow_lan, "迁址不得放大 allow_lan");
    assert_eq!(
        settled.manifest_url,
        "https://new.lotus.example.org/manifest.json"
    );
    assert!(
        settled
            .confirmed_hosts
            .contains(&"old.lotus.example.org".to_owned())
    );
    assert!(
        settled
            .confirmed_hosts
            .contains(&"cdn2.lotus.example.org".to_owned())
    );
    assert!(
        settled
            .confirmed_hosts
            .contains(&"new.lotus.example.org".to_owned())
    );
    assert_eq!(settled.recommended_memory_mb, Some(8192));
    assert_eq!(settled.java_major, Some(21));
    assert_eq!(settled.known_groups, vec!["shaders", "music", "voice"]);
    assert_eq!(settled.groups, vec!["shaders", "music"]);
    assert!(read_instance_modpack(&version_dir).await.unwrap().is_none());
    let history = store::load_history(&version_dir).await.unwrap();
    assert_eq!(
        history.entries.last().unwrap().update_notes.as_deref(),
        Some("修复若干问题"),
        "更新记录里要留一份这一版的更新说明"
    );
}
