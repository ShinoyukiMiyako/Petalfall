use super::*;
use crate::config::PetalfallConfig;
use petalfall_instance::{
    IncompleteKind, IncompleteOutcome, InstallSpec, IsolationOverride, IsolationPolicy,
};
use serde_json::json;
use std::sync::Mutex;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use petalfall_release::data_format::{StampFile, StampRead, parse_stamp};
use tokio::time::Instant;

use crate::data_format::testing::{GuardFixture, LookFn, with_fixture};
use crate::data_format::{DATA_FORMAT, DirLook, STAMP_FILE, StampProblem};
use crate::error::GameDirProblem;
use crate::folders::DIR_PROBE_TIMEOUT;

pub(crate) fn petalfall_at(root: &Path) -> Petalfall {
    Petalfall::for_test(
        PetalfallConfig::default(),
        root.to_path_buf(),
        root.join(".minecraft"),
    )
}

pub(crate) fn write_version(game_dir: &Path, id: &str, json: &str) -> PathBuf {
    let dir = game_dir.join("versions").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{id}.json")), json).unwrap();
    dir
}

pub(crate) fn vanilla_json(id: &str) -> String {
    format!(
        r#"{{"id":"{id}","type":"release","mainClass":"net.minecraft.client.main.Main",
                "javaVersion":{{"component":"java-runtime-delta","majorVersion":21}}}}"#
    )
}

fn fabric_json(id: &str, parent: &str) -> String {
    format!(
        r#"{{"id":"{id}","inheritsFrom":"{parent}","type":"release",
                "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                "libraries":[{{"name":"net.fabricmc:fabric-loader:0.16.10"}}]}}"#
    )
}

/// 记下要处理的目录，然后真的删掉（测试里不往用户回收站里塞东西）。
#[derive(Clone, Default)]
pub(crate) struct RecordingDisposer(Arc<Mutex<Vec<PathBuf>>>);

impl Disposer for RecordingDisposer {
    fn dispose(&self, dir: &Path) -> petalfall_instance::Result<()> {
        self.0.lock().unwrap().push(dir.to_path_buf());
        std::fs::remove_dir_all(dir).map_err(|source| InstanceError::Io {
            path: dir.to_path_buf(),
            source,
        })
    }
}

#[tokio::test]
async fn list_instances_reports_versions_broken_entries_settings_and_markers() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    let modded = write_version(&game, "模组", &fabric_json("模组", "1.21.1"));
    std::fs::create_dir_all(modded.join("mods")).unwrap();
    for name in ["a.jar", "b.jar.disabled", "notes.txt"] {
        std::fs::write(modded.join("mods").join(name), b"x").unwrap();
    }
    for world in ["生存", "创造"] {
        std::fs::create_dir_all(modded.join("saves").join(world)).unwrap();
    }
    // 原版不隔离：公共目录里的存档算在原版头上，不算进隔离的模组实例。
    std::fs::create_dir_all(game.join("saves").join("公共存档")).unwrap();
    std::fs::create_dir_all(game.join("resourcepacks").join("公共材质")).unwrap();
    std::fs::write(game.join("resourcepacks").join("Fresh.zip"), b"PK").unwrap();
    VersionSettingsStore::for_version_dir(&modded)
        .save(&VersionSettings {
            description: Some("周末一起玩".into()),
            cover: Some("cherry_planks".into()),
            ..VersionSettings::default()
        })
        .await
        .unwrap();
    let broken = game.join("versions").join("Broken");
    std::fs::create_dir_all(&broken).unwrap();
    MarkerStore::for_version_dir(&broken)
        .save(&IncompleteMarker::pending(
            IncompleteKind::Install {
                spec: InstallSpec {
                    mc_version: "1.20.1".into(),
                    loader: None,
                    loader_version: None,
                    use_template: false,
                    optifine: None,
                },
            },
            42,
        ))
        .await
        .unwrap();

    let list = petalfall.list_instances().await.unwrap();
    let ids: Vec<&str> = list.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, vec!["1.21.1", "Broken", "模组"]);

    let InstanceVersion::Ready(vanilla) = &list[0].version else {
        panic!("原版应可用：{:?}", list[0].version);
    };
    assert_eq!(vanilla.mc_version.as_deref(), Some("1.21.1"));
    assert_eq!(vanilla.java_major, Some(21));
    assert!(vanilla.loaders.is_empty());
    // 原版正式版按默认档位不隔离，数的是公共 mods 目录（不存在为 0）。
    assert_eq!(vanilla.mod_count, Some(0));
    assert_eq!(vanilla.world_count, Some(1));
    assert_eq!(vanilla.resource_pack_count, Some(2));
    assert_eq!(vanilla.isolated, Some(false));
    assert!(list[0].incomplete.is_none());
    assert_eq!(list[0].modpack, Readable::Read(None));
    assert_eq!(list[0].last_crash_at, Readable::Read(None));

    assert_eq!(
        list[1].version,
        InstanceVersion::Broken(BrokenReason::MissingJson)
    );
    let Some(Readable::Read(marker)) = &list[1].incomplete else {
        panic!("应带未完成标记：{:?}", list[1].incomplete);
    };
    assert_eq!(marker.outcome, IncompleteOutcome::Pending);
    assert_eq!(marker.started_at, 42);

    let InstanceVersion::Ready(fabric) = &list[2].version else {
        panic!("模组实例应可用");
    };
    assert_eq!(fabric.mc_version.as_deref(), Some("1.21.1"));
    assert_eq!(fabric.java_major, Some(21), "沿继承链取原版声明的 Java");
    assert_eq!(
        fabric.loaders[0].kind,
        petalfall_version::LoaderKind::Fabric
    );
    assert_eq!(fabric.mod_count, Some(2), "只数 .jar 与 .jar.disabled");
    assert_eq!(fabric.world_count, Some(2));
    assert_eq!(fabric.resource_pack_count, Some(0), "公共目录的资源包不算");
    assert_eq!(fabric.isolated, Some(true), "装了加载器的实例默认隔离");
    let Readable::Read(settings) = &list[2].settings else {
        panic!("设置应可读");
    };
    assert_eq!(settings.description.as_deref(), Some("周末一起玩"));
    assert!(list.iter().all(|i| i.created_at.is_some()));
}

#[tokio::test]
async fn corrupt_settings_are_reported_per_instance_instead_of_failing_the_list() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let dir = write_version(petalfall.game_dir(), "1.21.1", &vanilla_json("1.21.1"));
    std::fs::create_dir_all(dir.join(PETALFALL_META_DIR)).unwrap();
    std::fs::write(dir.join(PETALFALL_META_DIR).join("settings.json"), b"{oops").unwrap();

    let list = petalfall.list_instances().await.unwrap();
    assert!(matches!(list[0].settings, Readable::Unreadable(_)));
    let InstanceVersion::Ready(ready) = &list[0].version else {
        panic!("版本 JSON 本身是好的");
    };
    assert_eq!(ready.mod_count, None, "定不了工作目录就不数");
    assert_eq!(ready.world_count, None);
    assert_eq!(ready.resource_pack_count, None);
    assert_eq!(ready.isolated, None);
}

/// 工作目录里的 `mods`、`saves`、`resourcepacks` 打不开（这里是同名普通文件）：只有这个实例数不出来，
/// 别的实例照常。
#[tokio::test]
async fn unreadable_working_dir_is_reported_per_instance_instead_of_failing_the_list() {
    for blocked in ["mods", "saves", "resourcepacks"] {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
        let bad = write_version(&game, "模组", &fabric_json("模组", "1.21.1"));
        std::fs::write(bad.join(blocked), b"not a directory").unwrap();

        let list = petalfall.list_instances().await.unwrap();

        let ids: Vec<&str> = list.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["1.21.1", "模组"]);
        let InstanceVersion::Ready(ready) = &list[1].version else {
            panic!("版本 JSON 本身是好的");
        };
        assert_eq!(ready.mod_count, None, "{blocked}");
        assert_eq!(ready.world_count, None, "{blocked}");
        assert_eq!(ready.resource_pack_count, None, "{blocked}");
        assert_eq!(ready.isolated, None, "{blocked}");
        let Some(FailureReason::Io { path, .. }) = &list[1].dir_error else {
            panic!("应报读不出目录：{:?}", list[1].dir_error);
        };
        assert_eq!(path, &bad.join(blocked));
        let InstanceVersion::Ready(healthy) = &list[0].version else {
            panic!("原版应可用");
        };
        assert_eq!(healthy.mod_count, Some(0), "{blocked}");
        assert_eq!(list[0].dir_error, None, "{blocked}");
    }
}

/// 列表里的资源包数要与内容页读到的资源包一样多：概览卡按前者画读到之前的占位，按后者画读到的行，
/// 差一个就会在读到时跳一行。随机摆几类条目，两边都要等于按口径算出的数。
#[tokio::test]
async fn listed_resource_pack_count_matches_the_instance_content() {
    let seed = fastrand::get_seed();
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    let modded = write_version(&game, "模组", &fabric_json("模组", "1.21.1"));
    let packs = modded.join("resourcepacks");
    std::fs::create_dir_all(&packs).unwrap();
    let zips = fastrand::usize(0..6);
    let upper_zips = fastrand::usize(0..3);
    let folders = fastrand::usize(0..4);
    let others = fastrand::usize(0..4);
    for i in 0..zips {
        std::fs::write(packs.join(format!("材质{i}.zip")), b"PK").unwrap();
    }
    for i in 0..upper_zips {
        std::fs::write(packs.join(format!("PACK{i}.ZIP")), b"PK").unwrap();
    }
    for i in 0..folders {
        std::fs::create_dir_all(packs.join(format!("文件夹{i}"))).unwrap();
    }
    for i in 0..others {
        std::fs::write(packs.join(format!("说明{i}.txt")), b"x").unwrap();
    }
    // 模组实例隔离，公共目录的资源包不算在它头上。
    std::fs::create_dir_all(game.join("resourcepacks").join("公共材质")).unwrap();
    let expected = zips + upper_zips + folders;
    let context =
        format!("seed {seed}: {zips} zip, {upper_zips} ZIP, {folders} 文件夹, {others} 其它");

    let list = petalfall.list_instances().await.unwrap();
    let modded = list.iter().find(|i| i.id == "模组").unwrap();
    let InstanceVersion::Ready(ready) = &modded.version else {
        panic!("模组实例应可用：{:?}", modded.version);
    };
    assert_eq!(
        ready.resource_pack_count,
        Some(expected as u32),
        "{context}"
    );
    let content = petalfall.instance_content("模组").await.unwrap();
    assert_eq!(content.resource_packs.len(), expected, "{context}");
}

/// 列出目录之后实例目录就没了（别处正删着它）：这一项拿不到创建时刻，整张列表照常出来。
#[tokio::test]
async fn instance_dir_vanishing_mid_scan_does_not_fail_the_summary() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let gone = petalfall.game_dir().join("versions").join("刚删掉");
    let entry = Entry::Broken(BrokenVersion {
        id: "刚删掉".into(),
        dir: gone.clone(),
        reason: BrokenReason::MissingJson,
    });

    let summary = summarize(
        petalfall.game_dir(),
        petalfall.config().isolation_policy,
        entry,
    )
    .await;

    assert_eq!(summary.id, "刚删掉");
    assert_eq!(summary.created_at, None);
    assert!(
        matches!(&summary.dir_error, Some(FailureReason::Io { path, .. }) if *path == gone),
        "{:?}",
        summary.dir_error
    );
}

/// 版本 JSON 读不出来的实例在列表里是损坏项，带上原因；同目录下别的实例不受影响。
#[tokio::test]
async fn unreadable_version_json_lists_as_broken_with_its_reason() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    std::fs::create_dir_all(game.join("versions").join("被占").join("被占.json")).unwrap();

    let list = petalfall.list_instances().await.unwrap();

    let ids: Vec<&str> = list.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, vec!["1.21.1", "被占"]);
    assert!(matches!(list[0].version, InstanceVersion::Ready(_)));
    let InstanceVersion::Broken(reason) = &list[1].version else {
        panic!("应为损坏：{:?}", list[1].version);
    };
    let text = broken_reason_text(reason);
    assert!(text.starts_with("无法读取版本 JSON："), "{text}");
    assert!(text.contains("被占.json"), "{text}");
}

/// 版本 JSON 写坏了：概览横幅与实例卡片上「版本 JSON」只说一次，后面跟着坏在哪里。
#[tokio::test]
async fn corrupt_version_json_reason_names_the_subject_once() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    write_version(petalfall.game_dir(), "写坏了", "{ this is not json }");

    let list = petalfall.list_instances().await.unwrap();

    let InstanceVersion::Broken(reason) = &list[0].version else {
        panic!("应为损坏：{:?}", list[0].version);
    };
    assert_eq!(
        broken_reason_text(reason),
        "版本 JSON 损坏：key must be a string at line 1 column 3"
    );
}

/// 整合包来源与最近崩溃时刻随列表给出；这两份附属文件坏了只标在这个实例上，列表照常返回。
#[tokio::test]
async fn list_instances_carries_modpack_origin_and_last_crash() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    let pack = write_version(&game, "整合包", &vanilla_json("整合包"));
    let meta = pack.join(PETALFALL_META_DIR);
    std::fs::create_dir_all(&meta).unwrap();
    std::fs::write(
        meta.join("modpack.json"),
        serde_json::to_vec(&json!({
            "schema": 1, "format": "modrinth", "platform": "modrinth",
            "project_id": "1KVo5zza", "version_id": "abc123",
            "name": "Fabulously Optimized", "version": "6.4.0", "minecraft": "1.21.1",
            "loader": null, "remote_files": 80, "override_files": 12, "installed_at": 1
        }))
        .unwrap(),
    )
    .unwrap();
    crate::crashdiag::save_crash_report(
        &pack,
        &crate::crashdiag::CrashReport {
            at: Some(1_700_000_000_000),
            exit_code: Some(-1),
            session_started_at: None,
            log_path: None,
            diagnoses: Vec::new(),
            suspects: Vec::new(),
            java: None,
            max_memory_mb: None,
            warnings: Vec::new(),
            exit_code_note: None,
            scanned_files: Vec::new(),
        },
    )
    .await
    .unwrap();
    let bad = write_version(&game, "坏记录", &vanilla_json("坏记录"));
    let bad_meta = bad.join(PETALFALL_META_DIR);
    std::fs::create_dir_all(&bad_meta).unwrap();
    std::fs::write(bad_meta.join("modpack.json"), b"{oops").unwrap();
    std::fs::write(
        bad_meta.join(crate::crashdiag::CRASH_REPORT_FILE),
        br#"{"format":99,"report":{"at":5}}"#,
    )
    .unwrap();

    let list = petalfall.list_instances().await.unwrap();
    let by_id = |id: &str| list.iter().find(|i| i.id == id).unwrap();
    let Readable::Read(Some(modpack)) = &by_id("整合包").modpack else {
        panic!("应读出整合包信息：{:?}", by_id("整合包").modpack);
    };
    assert_eq!(
        modpack.platform,
        Some(petalfall_modplatform::Platform::Modrinth)
    );
    assert_eq!(modpack.project_id.as_deref(), Some("1KVo5zza"));
    assert_eq!(modpack.name, "Fabulously Optimized");
    assert_eq!(modpack.version.as_deref(), Some("6.4.0"));
    assert_eq!(
        by_id("整合包").last_crash_at,
        Readable::Read(Some(1_700_000_000_000))
    );

    let Readable::Unreadable(modpack_reason) = &by_id("坏记录").modpack else {
        panic!("modpack.json 坏了应报读不出：{:?}", by_id("坏记录").modpack);
    };
    // 顶层文案只有路径，JSON 的行列在原因链里，界面与日志都要看得到
    assert!(
        matches!(modpack_reason, FailureReason::Json { error, .. } if error.contains("line 1")),
        "{modpack_reason:?}"
    );
    let crash_file = bad_meta.join(crate::crashdiag::CRASH_REPORT_FILE);
    let Readable::Unreadable(reason) = &by_id("坏记录").last_crash_at else {
        panic!("格式版本不对应报读不出");
    };
    assert_eq!(
        reason.to_string(),
        format!(
            "解析 崩溃报告 失败: {}：格式版本为 99，当前只支持 [1, 2]",
            crash_file.display()
        )
    );
}

#[test]
fn java_major_is_none_when_the_parent_version_is_missing() {
    let child: VersionJson = serde_json::from_str(&fabric_json("f", "1.21.1")).unwrap();
    let old: VersionJson = serde_json::from_str(r#"{"id":"1.5.2","type":"release"}"#).unwrap();
    let by_id: HashMap<&str, &VersionJson> = HashMap::from([("1.5.2", &old)]);
    assert_eq!(declared_java(&child, &by_id), None);
    assert_eq!(declared_java(&old, &by_id), Some(LEGACY_JAVA_MAJOR));
}

/// 摘自官方 1.21.1 的游戏参数开头与两个直达块；其余块与此无关。
fn quick_play_vanilla_json(id: &str) -> String {
    format!(
        r#"{{"id":"{id}","type":"release","mainClass":"net.minecraft.client.main.Main",
                "javaVersion":{{"component":"java-runtime-delta","majorVersion":21}},
                "arguments":{{"game":["--username","${{auth_player_name}}",
                    {{"rules":[{{"action":"allow","features":{{"is_quick_play_singleplayer":true}}}}],"value":["--quickPlaySingleplayer","${{quickPlaySingleplayer}}"]}},
                    {{"rules":[{{"action":"allow","features":{{"is_quick_play_multiplayer":true}}}}],"value":["--quickPlayMultiplayer","${{quickPlayMultiplayer}}"]}}
                ]}}}}"#
    )
}

#[tokio::test]
async fn list_instances_reports_quick_play_support_along_the_inheritance_chain() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.21.1", &quick_play_vanilla_json("1.21.1"));
    write_version(&game, "织布机", &fabric_json("织布机", "1.21.1"));
    write_version(
        &game,
        "1.12.2",
        r#"{"id":"1.12.2","type":"release","mainClass":"net.minecraft.client.main.Main",
                "minecraftArguments":"--username ${auth_player_name} --version ${version_name}"}"#,
    );
    write_version(&game, "孤儿", &fabric_json("孤儿", "1.20.6"));

    let list = petalfall.list_instances().await.unwrap();
    let support = |id: &str| -> Option<QuickPlaySupport> {
        match &list.iter().find(|i| i.id == id).unwrap().version {
            InstanceVersion::Ready(ready) => ready.quick_play,
            InstanceVersion::Broken(reason) => panic!("{id} 不该损坏：{reason:?}"),
        }
    };
    let both = QuickPlaySupport {
        singleplayer: true,
        multiplayer: true,
    };
    assert_eq!(support("1.21.1"), Some(both));
    // 加载器层自己没有直达块，继承来的原版块照样算。
    assert_eq!(support("织布机"), Some(both));
    assert_eq!(
        support("1.12.2"),
        Some(QuickPlaySupport {
            singleplayer: false,
            multiplayer: true,
        })
    );
    assert_eq!(support("孤儿"), None);
}

const NATURAL_NEOFORGE: &str = "neoforge-21.1.265";

/// NeoForge 安装器写的版本 JSON：版本号在启动参数里。
fn neoforge_json(id: &str, parent: &str) -> String {
    format!(
        r#"{{"id":"{id}","inheritsFrom":"{parent}","type":"release",
                "mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher",
                "arguments":{{"game":["--fml.neoForgeVersion","21.1.265"],"jvm":[]}},
                "libraries":[{{"name":"net.neoforged:bus:8.0.5"}}]}}"#
    )
}

/// 导入整合包时写进实例元数据目录的记录。
fn write_pack_info(instance_dir: &Path, minecraft: &str) {
    let meta = instance_dir.join(PETALFALL_META_DIR);
    std::fs::create_dir_all(&meta).unwrap();
    std::fs::write(
        meta.join("modpack.json"),
        serde_json::to_vec(&json!({
            "schema": 1, "format": "modrinth", "platform": null, "project_id": null,
            "version_id": null, "name": "周末整合包", "version": "1.0.0",
            "minecraft": minecraft,
            "loader": {"kind": "neoforge", "version": "21.1.265"},
            "remote_files": 0, "override_files": 0, "installed_at": 1
        }))
        .unwrap(),
    )
    .unwrap();
}

/// 写下依赖版本记录，内容与导入记下的同一形状。
pub(crate) fn write_base_record(game_dir: &Path, ids: &[&str]) {
    let meta = game_dir.join(PETALFALL_META_DIR);
    std::fs::create_dir_all(&meta).unwrap();
    std::fs::write(
        meta.join("base-versions.json"),
        serde_json::to_vec(&json!({ "versions": ids })).unwrap(),
    )
    .unwrap();
}

async fn listed_ids(petalfall: &Petalfall) -> Vec<String> {
    let list = petalfall.list_instances().await.unwrap();
    list.into_iter().map(|instance| instance.id).collect()
}

fn assert_duplicate_name(err: &CoreError) {
    assert!(
        matches!(
            err,
            CoreError::Instance(InstanceError::InvalidName {
                violation: NameViolation::Duplicate,
                ..
            })
        ),
        "{err:?}"
    );
}

/// 导入 NeoForge 整合包后盘上的样子：原版与加载器版本是这次新落下的，都在记录里。玩家只建了一个实例，列表里
/// 就只有这一个；目录留着、名字占着，继承链照常算它们，实例的 Java 与直达方式穿过隐藏的原版算出来。依赖检查
/// 只点玩家处理得了的：继承着原版的加载器版本没人用、实例库里也找不到，不算。
#[tokio::test]
async fn recorded_base_versions_stay_out_of_the_list() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    let vanilla = write_version(&game, "1.21.1", &quick_play_vanilla_json("1.21.1"));
    let natural = write_version(
        &game,
        NATURAL_NEOFORGE,
        &neoforge_json(NATURAL_NEOFORGE, "1.21.1"),
    );
    let pack = write_version(&game, "周末整合包", &neoforge_json("周末整合包", "1.21.1"));
    write_pack_info(&pack, "1.21.1");
    write_base_record(&game, &["1.21.1", NATURAL_NEOFORGE]);

    let list = petalfall.list_instances().await.unwrap();
    let ids: Vec<&str> = list.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["周末整合包"]);
    let InstanceVersion::Ready(ready) = &list[0].version else {
        panic!("整合包实例应可用：{:?}", list[0].version);
    };
    assert_eq!(ready.java_major, Some(21));
    assert_eq!(
        ready.quick_play,
        Some(QuickPlaySupport {
            singleplayer: true,
            multiplayer: true,
        })
    );

    assert!(vanilla.join("1.21.1.json").is_file());
    assert!(natural.join(format!("{NATURAL_NEOFORGE}.json")).is_file());
    assert_eq!(
        petalfall.instance_names().await.unwrap(),
        ["1.21.1", NATURAL_NEOFORGE, "周末整合包"]
    );
    for taken in ["1.21.1", NATURAL_NEOFORGE] {
        let err = petalfall.check_new_instance_name(taken).await.unwrap_err();
        assert_duplicate_name(&err);
    }
    assert_eq!(
        petalfall.inheritance_chain("周末整合包").await.unwrap(),
        ["1.21.1"]
    );
    let preview = petalfall.deletion_preview("1.21.1").await.unwrap();
    assert_eq!(preview.dependents, ["周末整合包"]);
}

/// 别的启动器的游戏目录里已有同款原版与加载器版本：导入时目录原本就在，不进记录，它们是玩家的，整合包用上它们
/// 也不藏，整合包删掉后还在。
#[tokio::test]
async fn versions_that_were_already_there_stay_listed_next_to_a_pack_using_them() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    write_version(
        &game,
        NATURAL_NEOFORGE,
        &neoforge_json(NATURAL_NEOFORGE, "1.21.1"),
    );
    let pack = write_version(&game, "周末整合包", &neoforge_json("周末整合包", "1.21.1"));
    write_pack_info(&pack, "1.21.1");
    write_base_record(&game, &[]);

    assert_eq!(
        listed_ids(&petalfall).await,
        ["1.21.1", NATURAL_NEOFORGE, "周末整合包"]
    );

    std::fs::remove_dir_all(&pack).unwrap();

    assert_eq!(listed_ids(&petalfall).await, ["1.21.1", NATURAL_NEOFORGE]);
}

/// 被继承的自然加载器版本不列出，但它仍是继承链上的一环：Java 与直达方式穿过它算到原版，删除与改名
/// 照样被依赖检查挡住。
#[tokio::test]
async fn hidden_loader_version_stays_on_the_chain_and_behind_the_dependents_check() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.21.1", &quick_play_vanilla_json("1.21.1"));
    let natural = write_version(
        &game,
        NATURAL_NEOFORGE,
        &neoforge_json(NATURAL_NEOFORGE, "1.21.1"),
    );
    write_version(
        &game,
        "光影叠加",
        &format!(r#"{{"id":"光影叠加","inheritsFrom":"{NATURAL_NEOFORGE}","type":"release"}}"#),
    );

    let list = petalfall.list_instances().await.unwrap();
    let ids: Vec<&str> = list.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["1.21.1", "光影叠加"]);
    let InstanceVersion::Ready(on_top) = &list[1].version else {
        panic!("叠在加载器版本上的实例应可用：{:?}", list[1].version);
    };
    assert_eq!(on_top.java_major, Some(21));
    assert_eq!(
        on_top.quick_play,
        Some(QuickPlaySupport {
            singleplayer: true,
            multiplayer: true,
        })
    );

    assert_eq!(
        petalfall.inheritance_chain("光影叠加").await.unwrap(),
        [NATURAL_NEOFORGE, "1.21.1"]
    );
    let preview = petalfall.deletion_preview(NATURAL_NEOFORGE).await.unwrap();
    assert_eq!(preview.dependents, ["光影叠加"]);
    for refused in [
        petalfall
            .delete_instance_files(NATURAL_NEOFORGE, RecordingDisposer::default())
            .await
            .map(|_| ()),
        petalfall
            .rename_instance_files(NATURAL_NEOFORGE, "新名字")
            .await,
    ] {
        let err = refused.unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::Instance(InstanceError::HasDependents { dependents, .. })
                    if dependents == &["光影叠加".to_owned()]
            ),
            "{err:?}"
        );
    }
    assert!(natural.is_dir(), "目录不该被动过");
}

/// 这些目录都是玩家的：官方安装器装的版本没有谁继承它，它就是玩家在玩的那个，玩家建了个同款加载器的实例
/// 也不改变这一点。下面几个被别的实例继承着，但目录上有东西说明它是实例，或者名字压根不是加载器版本。
#[tokio::test]
async fn loader_versions_that_belong_to_the_player_stay_in_the_list() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));

    let official = "fabric-loader-0.16.10-1.21.1";
    write_version(&game, official, &fabric_json(official, "1.21.1"));
    let built = write_version(
        &game,
        "周末生存",
        r#"{"id":"周末生存","clientVersion":"1.21.1","type":"release",
                "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.10"}]}"#,
    );
    petalfall_instance::InstallRecordStore::for_version_dir(&built)
        .save(&InstallSpec {
            mc_version: "1.21.1".into(),
            loader: Some("fabric".into()),
            loader_version: Some("0.16.10".into()),
            use_template: false,
            optifine: None,
        })
        .await
        .unwrap();

    let configured = write_version(
        &game,
        NATURAL_NEOFORGE,
        &neoforge_json(NATURAL_NEOFORGE, "1.21.1"),
    );
    VersionSettingsStore::for_version_dir(&configured)
        .save(&VersionSettings {
            description: Some("玩家写过介绍".into()),
            ..VersionSettings::default()
        })
        .await
        .unwrap();
    let with_saves = "fabric-loader-0.15.11-1.21.1";
    let dir = write_version(
        &game,
        with_saves,
        &fabric_json(with_saves, "1.21.1").replace("0.16.10", "0.15.11"),
    );
    std::fs::create_dir_all(dir.join("saves").join("新世界")).unwrap();
    // 名字是加载器版本的样子，但版本 JSON 是合并的：这是新建实例写出的样子，玩家可以这样起名。
    let named_like_one = "fabric-loader-0.14.0-1.21.1";
    write_version(
        &game,
        named_like_one,
        &format!(
            r#"{{"id":"{named_like_one}","clientVersion":"1.21.1","type":"release",
                    "libraries":[{{"name":"net.fabricmc:fabric-loader:0.14.0"}}]}}"#
        ),
    );
    write_version(&game, "我的存档版", &fabric_json("我的存档版", "1.21.1"));
    // 整合包本身不藏任何目录，隐藏只看记录与继承。
    let pack = write_version(&game, "同原版的包", &neoforge_json("同原版的包", "1.21.1"));
    write_pack_info(&pack, "1.21.1");
    let pack = write_version(
        &game,
        "同加载器的包",
        &fabric_json("同加载器的包", "1.20.1"),
    );
    write_pack_info(&pack, "1.20.1");
    for (index, parent) in [NATURAL_NEOFORGE, with_saves, named_like_one, "我的存档版"]
        .into_iter()
        .enumerate()
    {
        let id = format!("叠加{index}");
        write_version(
            &game,
            &id,
            &format!(r#"{{"id":"{id}","inheritsFrom":"{parent}","type":"release"}}"#),
        );
    }

    assert_eq!(
        listed_ids(&petalfall).await,
        [
            "1.21.1",
            named_like_one,
            with_saves,
            official,
            NATURAL_NEOFORGE,
            "叠加0",
            "叠加1",
            "叠加2",
            "叠加3",
            "同加载器的包",
            "同原版的包",
            "周末生存",
            "我的存档版",
        ]
    );
}

/// 最后一个用它们的整合包删掉后，记录里的版本也不回到列表：它们是导入落下的，玩家没建过。
#[tokio::test]
async fn recorded_versions_stay_hidden_once_nothing_uses_them() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    write_version(
        &game,
        NATURAL_NEOFORGE,
        &neoforge_json(NATURAL_NEOFORGE, "1.21.1"),
    );
    let pack = write_version(&game, "周末整合包", &neoforge_json("周末整合包", "1.21.1"));
    write_pack_info(&pack, "1.21.1");
    write_base_record(&game, &["1.21.1", NATURAL_NEOFORGE]);
    assert_eq!(listed_ids(&petalfall).await, ["周末整合包"]);

    std::fs::remove_dir_all(&pack).unwrap();

    assert!(listed_ids(&petalfall).await.is_empty());
}

/// 导入下载途中原版目录还没有版本 JSON，进程被杀后也会这样留下：记录里的目录不因此露出来，不在记录里的
/// 照常列成损坏。
#[tokio::test]
async fn recorded_directory_without_a_version_json_stays_hidden() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    for dir in ["正在下载的原版", "别的坏目录"] {
        std::fs::create_dir_all(game.join("versions").join(dir)).unwrap();
    }
    write_base_record(&game, &["正在下载的原版"]);

    assert_eq!(listed_ids(&petalfall).await, ["别的坏目录"]);
}

/// 记录里的目录在启动器之外被删掉后，玩家可以用这个名字建实例：目录上有实例痕迹，它就是实例，不隐藏。
#[tokio::test]
async fn instance_under_a_recorded_name_is_listed() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    let built = write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    petalfall_instance::InstallRecordStore::for_version_dir(&built)
        .save(&InstallSpec {
            mc_version: "1.21.1".into(),
            loader: None,
            loader_version: None,
            use_template: false,
            optifine: None,
        })
        .await
        .unwrap();
    write_base_record(&game, &["1.21.1"]);

    assert_eq!(listed_ids(&petalfall).await, ["1.21.1"]);
}

/// 并行的导入各记各的，谁都不能盖掉别人记下的 id。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_records_keep_every_id() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let mut ids: Vec<String> = (0..16).map(|i| format!("base-{i:02}")).collect();
    let mut set = JoinSet::new();
    for id in &ids {
        let (petalfall, id) = (petalfall.clone(), id.clone());
        set.spawn(async move { petalfall.record_base_versions(&[id]).await });
    }
    while let Some(joined) = set.join_next().await {
        joined.unwrap().unwrap();
    }

    let mut kept = read_base_record(petalfall.game_dir())
        .await
        .unwrap()
        .versions;
    kept.sort();
    ids.sort();
    assert_eq!(kept, ids);
}

/// 记录读不懂时导入不该失败：作废重记，这次记下的目录照样隐藏，同一个 id 只记一次。
#[tokio::test]
async fn unreadable_base_record_is_rewritten_by_the_next_record() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    let meta = game.join(PETALFALL_META_DIR);
    std::fs::create_dir_all(&meta).unwrap();
    std::fs::write(meta.join("base-versions.json"), b"{oops").unwrap();
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    write_version(&game, "1.20.1", &vanilla_json("1.20.1"));

    for _ in 0..2 {
        petalfall
            .record_base_versions(&["1.21.1".to_owned()])
            .await
            .unwrap();
    }

    assert_eq!(listed_ids(&petalfall).await, ["1.20.1"]);
    assert_eq!(read_base_record(&game).await.unwrap().versions, ["1.21.1"]);
}

/// 往指定游戏目录的依赖版本记录里补记：原有的保留，重复的只记一次，门面当前目录的记录不碰；那边还没有记录
/// 文件时新建。
#[tokio::test]
async fn base_versions_are_recorded_under_the_given_game_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let target = tmp.path().join("目标").join(".minecraft");
    write_base_record(&target, &["1.20.1"]);

    let ids: Vec<String> = ["1.21.1", "1.20.1", "neoforge-21.1.265", "1.21.1"]
        .map(str::to_owned)
        .to_vec();
    record_base_versions_in(&target, &ids).await.unwrap();
    assert_eq!(
        read_base_record(&target).await.unwrap().versions,
        ["1.20.1", "1.21.1", "neoforge-21.1.265"]
    );
    assert!(!base_record_path(petalfall.game_dir()).exists());

    let fresh = tmp.path().join("新盘").join(".minecraft");
    record_base_versions_in(&fresh, &["1.21.1".to_owned()])
        .await
        .unwrap();
    assert_eq!(read_base_record(&fresh).await.unwrap().versions, ["1.21.1"]);
}

/// 基底版本以版本 JSON 为落下的标志：复制到一半只留下 jar 的目录、空目录、JSON 的位置是个目录的、目录都没有的
/// 一律收回；JSON 在的留着；不在这次 ids 里的记录不碰。收回之后那些半截目录照常列成损坏，玩家看得见、删得掉。
#[tokio::test]
async fn unlanded_bases_are_judged_by_their_version_json() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    let half = game.join("versions").join("1.20.1");
    std::fs::create_dir_all(&half).unwrap();
    std::fs::write(half.join("1.20.1.jar"), b"client").unwrap();
    std::fs::create_dir_all(game.join("versions").join("空目录")).unwrap();
    std::fs::create_dir_all(game.join("versions").join("怪目录").join("怪目录.json")).unwrap();
    write_base_record(
        &game,
        &["别人的", "1.21.1", "1.20.1", "空目录", "怪目录", "没建的"],
    );
    assert!(listed_ids(&petalfall).await.is_empty());

    let ids: Vec<String> = ["1.21.1", "1.20.1", "空目录", "怪目录", "没建的"]
        .map(str::to_owned)
        .to_vec();
    petalfall.forget_unlanded_base_versions(&ids).await.unwrap();

    assert_eq!(
        read_base_record(&game).await.unwrap().versions,
        ["别人的", "1.21.1"]
    );
    let mut listed = listed_ids(&petalfall).await;
    listed.sort();
    assert_eq!(listed, ["1.20.1", "怪目录", "空目录"]);
}

/// 无条件去掉给定 id：目录与版本 JSON 都在也去掉（移过去的实例不能被目标里陈旧的同名记录藏起来），不在记录里的
/// id 不算错，别的 id 与别的游戏目录的记录不碰；那边还没有记录文件时不凭空建出来。
#[tokio::test]
async fn forgetting_base_versions_drops_exactly_the_given_ids() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let target = petalfall.game_dir().to_path_buf();
    let elsewhere = tmp.path().join("别处").join(".minecraft");
    write_version(&target, "1.21.1", &vanilla_json("1.21.1"));
    write_version(&target, "移过来的", &vanilla_json("移过来的"));
    write_base_record(&target, &["1.21.1", "移过来的", "neoforge-21.1.265"]);
    write_base_record(&elsewhere, &["移过来的"]);
    assert!(listed_ids(&petalfall).await.is_empty());

    let ids = ["移过来的".to_owned(), "不在记录里的".to_owned()];
    forget_base_versions_in(&target, &ids).await.unwrap();

    assert_eq!(
        read_base_record(&target).await.unwrap().versions,
        ["1.21.1", "neoforge-21.1.265"]
    );
    assert_eq!(
        read_base_record(&elsewhere).await.unwrap().versions,
        ["移过来的"]
    );
    assert_eq!(listed_ids(&petalfall).await, ["移过来的"]);

    let fresh = tmp.path().join("新盘").join(".minecraft");
    forget_base_versions_in(&fresh, &ids).await.unwrap();
    assert!(!base_record_path(&fresh).exists());
}

/// 记录里的名字下有个玩过的实例（带实例痕迹，所以列着），写一个这样的实例。
fn played_recorded_instance(game: &Path) {
    let dir = write_version(game, "1.21.1", &vanilla_json("1.21.1"));
    std::fs::create_dir_all(dir.join(PETALFALL_META_DIR)).unwrap();
    write_base_record(game, &["1.21.1", NATURAL_NEOFORGE]);
}

/// 删掉记录里那个名字下的实例之后，记录里不再有这个名字，别的照留：日后别的启动器装出同名、没有实例痕迹的版本
/// 照常列出，不被当成依赖版本藏起来。
#[tokio::test]
async fn deleting_an_instance_drops_its_name_from_the_base_record() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    played_recorded_instance(&game);
    assert_eq!(listed_ids(&petalfall).await, ["1.21.1"]);

    assert!(
        petalfall
            .delete_instance_files("1.21.1", RecordingDisposer::default())
            .await
            .unwrap()
    );

    assert_eq!(
        read_base_record(&game).await.unwrap().versions,
        [NATURAL_NEOFORGE]
    );
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    assert_eq!(listed_ids(&petalfall).await, ["1.21.1"]);
}

/// 改名之后记录里去掉旧名，新名不记，别的照留：旧名下日后别的启动器装出的版本照常列出，改了名的实例也照常列着。
#[tokio::test]
async fn renaming_an_instance_drops_its_old_name_from_the_base_record() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    played_recorded_instance(&game);

    petalfall
        .rename_instance_files("1.21.1", "生存服")
        .await
        .unwrap();

    assert_eq!(
        read_base_record(&game).await.unwrap().versions,
        [NATURAL_NEOFORGE]
    );
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    let mut listed = listed_ids(&petalfall).await;
    listed.sort();
    assert_eq!(listed, ["1.21.1", "生存服"]);
}

/// 收下装上订阅器之后当前线程打出的日志（不带颜色）。
#[derive(Clone)]
pub(crate) struct Captured(Arc<Mutex<Vec<u8>>>);

impl Captured {
    /// tracing-core 只登记着一个调度器时，日志点头一回被走到就按走到它的那条线程的默认调度器定兴趣并全局缓存：
    /// 并行的别的用例先走到同一个日志点，会把它缓存成「不启用」。先常驻登记一个级别上限为 OFF 的调度器，兴趣就
    /// 按所有存活的调度器合起来算。
    pub(crate) fn new() -> Self {
        use tracing_subscriber::layer::SubscriberExt as _;
        static GATE: std::sync::OnceLock<tracing::Dispatch> = std::sync::OnceLock::new();
        GATE.get_or_init(|| {
            tracing::Dispatch::new(
                tracing_subscriber::registry().with(tracing_subscriber::filter::LevelFilter::OFF),
            )
        });
        Self(Arc::default())
    }

    /// 在当前线程上装一个把日志写到这里的订阅器，守卫放掉时卸下。
    pub(crate) fn install(&self) -> tracing::subscriber::DefaultGuard {
        let writer = self.clone();
        tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_ansi(false)
                .with_max_level(tracing::Level::INFO)
                .with_writer(move || writer.clone())
                .finish(),
        )
    }

    pub(crate) fn lines_with(&self, needle: &str) -> Vec<String> {
        String::from_utf8(self.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .filter(|line| line.contains(needle))
            .map(str::to_owned)
            .collect()
    }
}

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// 依赖版本记录读不懂时，一次依赖检查不管有几个继承者、几层，只读一次记录、只记一条 warn；继承者都按玩家的算。
#[tokio::test]
async fn an_unreadable_base_record_is_read_and_warned_once_per_dependency_check() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    for id in ["叠加甲", "叠加乙", "叠加丙"] {
        write_version(&game, id, &fabric_json(id, "1.21.1"));
    }
    let meta = game.join(PETALFALL_META_DIR);
    std::fs::create_dir_all(&meta).unwrap();
    std::fs::write(meta.join("base-versions.json"), b"{oops").unwrap();
    let scan = discover_versions(&game).await.unwrap();
    let captured = Captured::new();

    let mut blocking = {
        let _guard = captured.install();
        blocking_dependents(&game, &scan, "1.21.1").await
    };

    blocking.sort();
    assert_eq!(blocking, ["叠加丙", "叠加乙", "叠加甲"]);
    let warned = captured.lines_with("依赖版本记录读不出来");
    assert_eq!(warned.len(), 1, "{warned:?}");
}

/// 记录读不懂时认不出哪些是依赖版本：宁可多列一个，也不把看不清的目录藏起来；继承规则不看记录，列表照常返回。
#[tokio::test]
async fn unreadable_base_record_hides_nothing_of_its_own() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    write_version(
        &game,
        NATURAL_NEOFORGE,
        &neoforge_json(NATURAL_NEOFORGE, "1.21.1"),
    );
    write_version(
        &game,
        "光影叠加",
        &format!(r#"{{"id":"光影叠加","inheritsFrom":"{NATURAL_NEOFORGE}","type":"release"}}"#),
    );
    let meta = game.join(PETALFALL_META_DIR);
    std::fs::create_dir_all(&meta).unwrap();
    std::fs::write(meta.join("base-versions.json"), b"{oops").unwrap();

    assert_eq!(listed_ids(&petalfall).await, ["1.21.1", "光影叠加"]);
}

#[test]
fn quick_play_is_none_when_the_parent_version_is_missing() {
    let child: VersionJson = serde_json::from_str(&fabric_json("f", "1.21.1")).unwrap();
    let positional: VersionJson = serde_json::from_str(
        r#"{"id":"1.5.2","type":"release","minecraftArguments":"${auth_player_name} ${auth_session}"}"#,
    )
    .unwrap();
    let by_id: HashMap<&str, &VersionJson> = HashMap::from([("1.5.2", &positional)]);
    assert_eq!(chain_quick_play(&child, &by_id), None);
    assert_eq!(
        chain_quick_play(&positional, &by_id),
        Some(QuickPlaySupport::default())
    );
}

#[tokio::test]
async fn settings_roundtrip_and_invalid_values_are_rejected_without_writing() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    write_version(petalfall.game_dir(), "1.21.1", &vanilla_json("1.21.1"));

    let wanted = VersionSettings {
        memory_mb: Some(6144),
        isolation: IsolationOverride::Enabled,
        ..VersionSettings::default()
    };
    petalfall
        .set_instance_settings("1.21.1", &wanted)
        .await
        .unwrap();
    assert_eq!(petalfall.instance_settings("1.21.1").await.unwrap(), wanted);

    let bad = VersionSettings {
        memory_mb: Some(1000),
        ..VersionSettings::default()
    };
    let err = petalfall
        .set_instance_settings("1.21.1", &bad)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CoreError::Instance(InstanceError::InvalidSettings {
                field: "memory_mb",
                ..
            })
        ),
        "实际：{err:?}"
    );
    assert_eq!(petalfall.instance_settings("1.21.1").await.unwrap(), wanted);

    let missing = petalfall.instance_settings("nope").await.unwrap_err();
    assert!(matches!(missing, CoreError::VersionNotInstalled { .. }));
    let unsafe_id = petalfall.instance_settings("../x").await.unwrap_err();
    assert!(matches!(
        unsafe_id,
        CoreError::Instance(InstanceError::InvalidId { .. })
    ));
}

#[tokio::test]
async fn working_dir_follows_the_instance_isolation_override() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    petalfall.set_isolation_policy(IsolationPolicy::Disabled);
    write_version(petalfall.game_dir(), "1.21.1", &vanilla_json("1.21.1"));
    let shared = petalfall.resolve_working_dir("1.21.1").await.unwrap();
    assert_eq!(shared.working_dir, petalfall.game_dir());

    petalfall
        .set_instance_settings(
            "1.21.1",
            &VersionSettings {
                isolation: IsolationOverride::Enabled,
                ..VersionSettings::default()
            },
        )
        .await
        .unwrap();
    let isolated = petalfall.resolve_working_dir("1.21.1").await.unwrap();
    assert!(isolated.isolated);
    assert_eq!(
        isolated.working_dir,
        petalfall.game_dir().join("versions").join("1.21.1")
    );

    let broken_dir = petalfall.game_dir().join("versions").join("坏的");
    std::fs::create_dir_all(&broken_dir).unwrap();
    let err = petalfall.resolve_working_dir("坏的").await.unwrap_err();
    assert!(matches!(
        err,
        CoreError::Instance(InstanceError::Broken { .. })
    ));
}

#[tokio::test]
async fn delete_moves_the_directory_out_and_forget_prunes_pins_and_selection() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    let dir = write_version(petalfall.game_dir(), "旧世界", &vanilla_json("1.21.1"));
    std::fs::create_dir_all(dir.join("saves").join("w")).unwrap();
    write_version(petalfall.game_dir(), "1.20.1", &vanilla_json("1.20.1"));
    petalfall.set_sidebar_pins(vec!["1.20.1".into(), "旧世界".into()]);
    petalfall.set_selected_version(Some("旧世界".into()));

    let preview = petalfall.deletion_preview("旧世界").await.unwrap();
    assert_eq!(preview.worlds.len(), 1);
    assert_eq!(preview.worlds[0].dir_name, "w");
    assert!(preview.size_bytes > 0);
    assert!(preview.dependents.is_empty());
    assert_eq!(
        preview.backups_dir,
        petalfall
            .game_dir()
            .join(PETALFALL_META_DIR)
            .join("backups")
            .join("instances")
            .join("旧世界")
    );
    assert_eq!(preview.backup_count, 0);

    let disposer = RecordingDisposer::default();
    assert!(
        petalfall
            .delete_instance_files("旧世界", disposer.clone())
            .await
            .unwrap()
    );
    assert!(!dir.exists());
    assert_eq!(*disposer.0.lock().unwrap(), vec![dir.clone()]);
    assert!(petalfall.forget_instance("旧世界"));
    assert_eq!(petalfall.config().sidebar_pins, vec!["1.20.1".to_owned()]);
    assert_eq!(petalfall.config().selected_version, None);

    // 再删一次是幂等的空操作，配置也不再变化。
    assert!(
        !petalfall
            .delete_instance_files("旧世界", disposer.clone())
            .await
            .unwrap()
    );
    assert!(!petalfall.forget_instance("旧世界"));
    assert_eq!(disposer.0.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn delete_and_rename_are_refused_while_another_instance_inherits_from_it() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let parent = write_version(petalfall.game_dir(), "1.21.1", &vanilla_json("1.21.1"));
    write_version(petalfall.game_dir(), "fab", &fabric_json("fab", "1.21.1"));

    let preview = petalfall.deletion_preview("1.21.1").await.unwrap();
    assert_eq!(preview.dependents, vec!["fab".to_owned()]);
    let err = petalfall
        .delete_instance_files("1.21.1", RecordingDisposer::default())
        .await
        .unwrap_err();
    match err {
        CoreError::Instance(InstanceError::HasDependents { id, dependents }) => {
            assert_eq!(id, "1.21.1");
            assert_eq!(dependents, vec!["fab".to_owned()]);
        }
        other => panic!("应报有依赖，实际：{other:?}"),
    }
    assert!(parent.exists());
    let err = petalfall
        .rename_instance_files("1.21.1", "原版")
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::Instance(InstanceError::HasDependents { .. })
    ));
    assert!(parent.exists());
}

/// 启动器自己落下、没人玩过、自己也没人继承的依赖版本目录不拦它继承的实例：实例库不列它，玩家处理不了它，
/// 也没有实例靠它运行。不在依赖版本记录里、下面还挂着版本、或被当实例玩过的照样拦。
#[tokio::test]
async fn an_unused_launcher_dropped_dependency_version_does_not_hold_its_base() {
    const LOADER: &str = "fabric-loader-0.16.10-1.21.1";
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    let base = write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    let loader = write_version(&game, LOADER, &fabric_json(LOADER, "1.21.1"));
    // 删除预览、删除与改名三处口径一致：要么都点出它，要么都不拦。
    let held_by = || async {
        let preview = petalfall.deletion_preview("1.21.1").await.unwrap();
        for refused in [
            petalfall
                .delete_instance_files("1.21.1", RecordingDisposer::default())
                .await
                .map(|_| ()),
            petalfall.rename_instance_files("1.21.1", "原版").await,
        ] {
            match refused.unwrap_err() {
                CoreError::Instance(InstanceError::HasDependents { id, dependents }) => {
                    assert_eq!(id, "1.21.1");
                    assert_eq!(dependents, preview.dependents);
                }
                other => panic!("应报有依赖，实际：{other:?}"),
            }
        }
        assert!(base.is_dir(), "目录不该被动过");
        preview.dependents
    };

    // 不在依赖版本记录里：别的启动器装的加载器版本，玩家在实例库里看得见它。
    assert_eq!(held_by().await, [LOADER]);

    petalfall
        .record_base_versions(&[LOADER.to_owned()])
        .await
        .unwrap();
    // 记录里有它，可它下面挂着一个版本：那个版本靠它运行。
    let child = write_version(&game, "叠加", &fabric_json("叠加", LOADER));
    assert_eq!(held_by().await, [LOADER]);
    // 挂在它下面的也是启动器落下、没人玩过的（移动实例带过来的多层基底，实例走了之后就是这样）：整串不拦。
    petalfall
        .record_base_versions(&["叠加".to_owned()])
        .await
        .unwrap();
    let preview = petalfall.deletion_preview("1.21.1").await.unwrap();
    assert!(preview.dependents.is_empty(), "{:?}", preview.dependents);
    std::fs::remove_dir_all(&child).unwrap();
    // 依赖版本记录读不出来：看不清哪些是启动器落下的，照样拦。
    let record = game.join(PETALFALL_META_DIR).join("base-versions.json");
    let recorded = std::fs::read(&record).unwrap();
    std::fs::write(&record, b"{oops").unwrap();
    assert_eq!(held_by().await, [LOADER]);
    std::fs::write(&record, recorded).unwrap();
    // 记录里有它，可被当实例玩过（有启动器的元数据目录）：按玩家的算。
    let meta = loader.join(PETALFALL_META_DIR);
    std::fs::create_dir_all(&meta).unwrap();
    assert_eq!(held_by().await, [LOADER]);
    std::fs::remove_dir_all(&meta).unwrap();

    // 记录里有它、没人玩过、也没人继承：不拦。改名之后它留在原处悬空着。
    assert!(
        petalfall
            .deletion_preview("1.21.1")
            .await
            .unwrap()
            .dependents
            .is_empty()
    );
    petalfall
        .rename_instance_files("1.21.1", "原版")
        .await
        .unwrap();
    assert!(!base.exists());
    assert!(game.join("versions/原版/原版.json").is_file());
    assert!(loader.join(format!("{LOADER}.json")).is_file());

    // 删除同理。
    let base = write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    assert!(
        petalfall
            .delete_instance_files("1.21.1", RecordingDisposer::default())
            .await
            .unwrap()
    );
    assert!(!base.exists());
    assert!(loader.join(format!("{LOADER}.json")).is_file());
}

#[tokio::test]
async fn inheritance_chain_lists_the_bases_up_to_the_root_and_stops_where_the_chain_breaks() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.20.1", &vanilla_json("1.20.1"));
    write_version(
        &game,
        "fabric-1.20.1",
        &fabric_json("fabric-1.20.1", "1.20.1"),
    );
    // 加载器版本上再叠一层（OptiFine 装在 Fabric 版本上的传统布局）。
    write_version(&game, "叠层", &fabric_json("叠层", "fabric-1.20.1"));

    assert_eq!(
        petalfall.inheritance_chain("叠层").await.unwrap(),
        vec!["fabric-1.20.1".to_owned(), "1.20.1".to_owned()]
    );
    assert_eq!(
        petalfall.inheritance_chain("fabric-1.20.1").await.unwrap(),
        vec!["1.20.1".to_owned()]
    );
    assert!(
        petalfall
            .inheritance_chain("1.20.1")
            .await
            .unwrap()
            .is_empty()
    );
    // 自包含的实例与盘上没有的 id：没有基底。
    assert!(
        petalfall
            .inheritance_chain("没有这个")
            .await
            .unwrap()
            .is_empty()
    );
    // 空白的 inheritsFrom 按没有处理。
    write_version(
        &game,
        "空白",
        r#"{"id":"空白","inheritsFrom":"  ","type":"release","mainClass":"M"}"#,
    );
    assert!(
        petalfall
            .inheritance_chain("空白")
            .await
            .unwrap()
            .is_empty()
    );

    // 父版本不在或 JSON 坏了：它的 id 照样收进来，链停在它那里。
    write_version(&game, "孤儿", &fabric_json("孤儿", "1.19.4"));
    assert_eq!(
        petalfall.inheritance_chain("孤儿").await.unwrap(),
        vec!["1.19.4".to_owned()]
    );
    write_version(&game, "坏父", "{ not json");
    write_version(&game, "坏子", &fabric_json("坏子", "坏父"));
    assert_eq!(
        petalfall.inheritance_chain("坏子").await.unwrap(),
        vec!["坏父".to_owned()]
    );

    // 环（含只差大小写的环）在回到走过的 id 时停下，不把自己算作基底。
    write_version(&game, "环A", &fabric_json("环A", "环b"));
    write_version(&game, "环b", &fabric_json("环b", "环a"));
    assert_eq!(
        petalfall.inheritance_chain("环A").await.unwrap(),
        vec!["环b".to_owned()]
    );
    // 盘上的 inheritsFrom 指向游戏目录之外时收下这个 id 但不去读它。
    write_version(&game, "越界", &fabric_json("越界", "../../secret"));
    assert_eq!(
        petalfall.inheritance_chain("越界").await.unwrap(),
        vec!["../../secret".to_owned()]
    );

    let err = petalfall.inheritance_chain("../x").await.unwrap_err();
    assert!(matches!(
        err,
        CoreError::Instance(InstanceError::InvalidId { .. })
    ));
    assert!(matches!(
        petalfall.repair_chain("../x").await.unwrap_err(),
        CoreError::Instance(InstanceError::InvalidId { .. })
    ));

    // 补全占基底用的链与上面相同：两者只在实例自己的版本 JSON 读盘出错时不同（见下一个用例）。
    assert_eq!(
        petalfall.repair_chain("叠层").await.unwrap(),
        vec!["fabric-1.20.1".to_owned(), "1.20.1".to_owned()]
    );
    assert_eq!(
        petalfall.repair_chain("坏子").await.unwrap(),
        vec!["坏父".to_owned()]
    );
}

/// 版本 JSON 读盘出错（这里是那个位置上放了个目录）：启动、移动要的链照实报错；补全要的链在读不出来的是
/// 实例自己时报不可补全，原因与列表给的同一句（整合包没导入完的是重新导入那句），读不出来的是基底时照样报
/// 读盘错误。
#[tokio::test]
async fn repair_chain_refuses_when_the_instance_own_json_cannot_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    let versions = game.join("versions");
    let own_json = versions.join("读不出").join("读不出.json");
    std::fs::create_dir_all(&own_json).unwrap();
    std::fs::create_dir_all(versions.join("导到一半").join("导到一半.json")).unwrap();
    MarkerStore::for_version_dir(&versions.join("导到一半"))
        .save(&IncompleteMarker::pending(
            IncompleteKind::Modpack {
                task_id: "mp#1".into(),
            },
            1_700_000_000_000,
        ))
        .await
        .unwrap();

    let err = petalfall.inheritance_chain("读不出").await.unwrap_err();
    assert!(
        matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, .. }) if *path == own_json),
        "{err:?}"
    );
    let list = petalfall.list_instances().await.unwrap();
    for (id, reason) in [
        (
            "读不出",
            format!(
                "无法读取版本 JSON：文件 IO 失败: {}：{}",
                own_json.display(),
                std::fs::read(&own_json).unwrap_err()
            ),
        ),
        (
            "导到一半",
            "整合包未导入完成，缺失的 Mod 与配置无法补全。请删除此实例后重新导入".to_owned(),
        ),
    ] {
        let listed = list.iter().find(|i| i.id == id).unwrap();
        assert_eq!(
            listed.unrepairable.as_ref().map(|u| u.reason.as_str()),
            Some(reason.as_str()),
            "{id} 在列表上"
        );
        match petalfall.repair_chain(id).await {
            Err(CoreError::NotRepairable {
                id: got,
                reason: why,
            }) => {
                assert_eq!(
                    (got.as_str(), why.to_string()),
                    (id, reason),
                    "{id} 补全读链"
                );
            }
            other => panic!("{id} 补全读链应报不可补全：{other:?}"),
        }
    }

    let base_json = versions.join("坏基底").join("坏基底.json");
    std::fs::create_dir_all(&base_json).unwrap();
    write_version(
        &game,
        "叠在坏基底上",
        &fabric_json("叠在坏基底上", "坏基底"),
    );
    for chain in [
        petalfall.inheritance_chain("叠在坏基底上").await,
        petalfall.repair_chain("叠在坏基底上").await,
    ] {
        let err = chain.unwrap_err();
        assert!(
            matches!(&err, CoreError::Base(petalfall_base::Error::Io { path, .. }) if *path == base_json),
            "{err:?}"
        );
    }
}

/// 列表的 `bases` 从扫描结果走、不逐个读版本 JSON，启动占基底走的是 `inheritance_chain`、补全走的是
/// `repair_chain`（读得出的链与前者相同）：几边要断在同一环，界面提前说的才是任务真会撞上的那个基底。
#[tokio::test]
async fn listed_bases_are_the_inheritance_chain_the_locks_are_taken_along() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.20.1", &vanilla_json("1.20.1"));
    write_version(
        &game,
        "fabric-1.20.1",
        &fabric_json("fabric-1.20.1", "1.20.1"),
    );
    write_version(&game, "叠层", &fabric_json("叠层", "fabric-1.20.1"));
    write_version(
        &game,
        "空白",
        r#"{"id":"空白","inheritsFrom":"  ","type":"release","mainClass":"M"}"#,
    );
    write_version(&game, "孤儿", &fabric_json("孤儿", "1.19.4"));
    write_version(&game, "坏父", "{ not json");
    write_version(&game, "坏子", &fabric_json("坏子", "坏父"));
    write_version(&game, "环A", &fabric_json("环A", "环b"));
    write_version(&game, "环b", &fabric_json("环b", "环a"));
    write_version(&game, "越界", &fabric_json("越界", "../../secret"));

    let bases_of = |list: &[InstanceSummary], id: &str| -> Vec<String> {
        let found = list.iter().find(|i| i.id == id).unwrap();
        let InstanceVersion::Ready(ready) = &found.version else {
            panic!("{id} 应可用：{:?}", found.version);
        };
        ready.bases.clone()
    };
    let list = petalfall.list_instances().await.unwrap();
    assert_eq!(
        bases_of(&list, "叠层"),
        ["fabric-1.20.1".to_owned(), "1.20.1".to_owned()],
        "由近及远"
    );
    for id in [
        "1.20.1",
        "fabric-1.20.1",
        "叠层",
        "空白",
        "孤儿",
        "坏子",
        "环A",
        "环b",
        "越界",
    ] {
        assert_eq!(
            bases_of(&list, id),
            petalfall.inheritance_chain(id).await.unwrap(),
            "{id}"
        );
        assert_eq!(
            bases_of(&list, id),
            petalfall.repair_chain(id).await.unwrap(),
            "{id} 补全"
        );
    }
}

#[tokio::test]
async fn rename_moves_directory_json_jar_and_natives_and_keeps_the_mc_version() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    let old_dir = write_version(
        petalfall.game_dir(),
        "1.21.1",
        r#"{"id":"1.21.1","type":"release","mainClass":"M","x-unmodelled":{"keep":true}}"#,
    );
    std::fs::write(old_dir.join("1.21.1.jar"), b"jar").unwrap();
    std::fs::create_dir_all(old_dir.join("1.21.1-natives")).unwrap();
    std::fs::create_dir_all(old_dir.join("saves").join("w")).unwrap();
    petalfall.set_sidebar_pins(vec!["a".into(), "1.21.1".into()]);
    petalfall.set_selected_version(Some("1.21.1".into()));

    petalfall
        .rename_instance_files("1.21.1", "生存服")
        .await
        .unwrap();
    assert!(petalfall.rename_instance_refs("1.21.1", "生存服"));

    let new_dir = petalfall.game_dir().join("versions").join("生存服");
    assert!(!old_dir.exists());
    assert_eq!(std::fs::read(new_dir.join("生存服.jar")).unwrap(), b"jar");
    assert!(new_dir.join("生存服-natives").is_dir());
    assert!(new_dir.join("saves").join("w").is_dir());
    assert!(!new_dir.join("1.21.1.json").exists());
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(new_dir.join("生存服.json")).unwrap()).unwrap();
    assert_eq!(json["id"], "生存服");
    assert_eq!(json["clientVersion"], "1.21.1");
    assert_eq!(json["x-unmodelled"]["keep"], true, "未建模字段原样保留");
    let leftovers: Vec<_> = walk(&new_dir)
        .into_iter()
        .filter(|p| p.to_string_lossy().contains(RENAME_STAGED_SUFFIX))
        .collect();
    assert!(leftovers.is_empty(), "暂存文件应已删除：{leftovers:?}");

    assert_eq!(
        petalfall.config().sidebar_pins,
        vec!["a".to_owned(), "生存服".to_owned()]
    );
    assert_eq!(
        petalfall.config().selected_version.as_deref(),
        Some("生存服")
    );

    let list = petalfall.list_instances().await.unwrap();
    let InstanceVersion::Ready(ready) = &list[0].version else {
        panic!("改名后的实例应可用");
    };
    assert_eq!(list[0].id, "生存服");
    assert_eq!(ready.mc_version.as_deref(), Some("1.21.1"));
}

#[tokio::test]
async fn rename_only_changing_case_keeps_the_json() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    write_version(petalfall.game_dir(), "survival", &vanilla_json("1.21.1"));
    petalfall
        .rename_instance_files("survival", "Survival")
        .await
        .unwrap();
    let dir = petalfall.game_dir().join("versions").join("Survival");
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("Survival.json")).unwrap()).unwrap();
    assert_eq!(json["id"], "Survival");
    let names = petalfall.instance_names().await.unwrap();
    assert_eq!(names, vec!["Survival".to_owned()]);
}

#[tokio::test]
async fn rename_validates_the_new_name_and_rolls_back_on_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let dir = write_version(petalfall.game_dir(), "a", &vanilla_json("1.21.1"));
    write_version(petalfall.game_dir(), "B", &vanilla_json("1.20.1"));

    for (name, expected) in [
        ("b", NameViolation::Duplicate),
        ("CON", NameViolation::ReservedByWindows),
        ("x ", NameViolation::ReservedByWindows),
        ("a/b", NameViolation::IllegalChar),
    ] {
        let err = petalfall
            .rename_instance_files("a", name)
            .await
            .unwrap_err();
        match err {
            CoreError::Instance(InstanceError::InvalidName { violation, .. }) => {
                assert_eq!(violation, expected, "{name:?}")
            }
            other => panic!("{name:?} 应报名称不合法，实际：{other:?}"),
        }
    }
    assert!(dir.join("a.json").is_file());

    // 版本 JSON 损坏：改写 id 失败，目录改名要还原。
    std::fs::write(dir.join("a.json"), b"{broken").unwrap();
    let err = petalfall.rename_instance_files("a", "c").await.unwrap_err();
    assert!(
        matches!(err, CoreError::Instance(InstanceError::Json { .. })),
        "实际：{err:?}"
    );
    assert!(dir.join("a.json").is_file(), "失败后目录与 JSON 应还原");
    assert!(!petalfall.game_dir().join("versions").join("c").exists());
}

/// 改名已经全部做完、只剩删暂存的旧 JSON：删不掉不能报错，目录已是新名字，报错的话调用方就不再同步游玩
/// 记录、备份与配置引用，它们全都还指着旧名字。
#[test]
fn rename_succeeds_when_the_staged_json_cannot_be_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let old_dir = write_version(tmp.path(), "旧名", &vanilla_json("旧名"));
    std::fs::write(old_dir.join("旧名.jar"), b"jar").unwrap();
    let new_dir = tmp.path().join("versions").join("新名");

    rename_with(&old_dir, &new_dir, "旧名", "新名", |staged| {
        assert!(staged.is_file(), "暂存文件应在：{}", staged.display());
        Err(std::io::ErrorKind::PermissionDenied.into())
    })
    .unwrap();

    assert!(!old_dir.exists());
    assert_eq!(std::fs::read(new_dir.join("新名.jar")).unwrap(), b"jar");
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(new_dir.join("新名.json")).unwrap()).unwrap();
    assert_eq!(json["id"], "新名");
}

/// 继承链、实例锁与 Windows 的目录名都不分大小写：`inheritsFrom` 写的大小写与目录名不同时，那个实例照样
/// 靠这个目录运行，删除与改名不能放行。
#[tokio::test]
async fn dependents_are_found_regardless_of_case() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    let base = write_version(&game, "Vanilla-1.21", &vanilla_json("Vanilla-1.21"));
    write_version(&game, "fab", &fabric_json("fab", "vanilla-1.21"));

    let preview = petalfall.deletion_preview("Vanilla-1.21").await.unwrap();
    assert_eq!(preview.dependents, vec!["fab".to_owned()]);
    for err in [
        petalfall
            .delete_instance_files("Vanilla-1.21", RecordingDisposer::default())
            .await
            .unwrap_err(),
        petalfall
            .rename_instance_files("Vanilla-1.21", "底座")
            .await
            .unwrap_err(),
    ] {
        assert!(
            matches!(
                &err,
                CoreError::Instance(InstanceError::HasDependents { dependents, .. })
                    if dependents == &["fab".to_owned()]
            ),
            "实际：{err:?}"
        );
    }
    assert!(base.is_dir());
}

/// 备份清单坏了是备份自己的问题：删除预览照常给出，份数改数盘上的备份文件。否则确认框打不开，实例就删不掉了。
#[tokio::test]
async fn a_corrupt_backup_index_does_not_block_the_deletion_preview() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    write_version(petalfall.game_dir(), "生存", &vanilla_json("生存"));
    let world = petalfall
        .instance_backups_dir("生存")
        .unwrap()
        .join("新的世界");
    std::fs::create_dir_all(&world).unwrap();
    std::fs::write(world.join("index.json"), "{ broken").unwrap();
    for name in [
        "1761900000000-manual.zip",
        "1761900000001-auto.zip",
        "1761900000002-manual.zip.part",
        "说明.txt",
    ] {
        std::fs::write(world.join(name), b"x").unwrap();
    }

    let preview = petalfall.deletion_preview("生存").await.unwrap();
    assert_eq!(preview.backup_count, 2);
    assert_eq!(preview.backups_dir, world.parent().unwrap());
}

fn pinned(address: &str, instance: Option<&str>) -> crate::config::PinnedServer {
    crate::config::PinnedServer {
        name: address.to_owned(),
        address: address.to_owned(),
        instance: instance.map(str::to_owned),
    }
}

fn pinned_instances(petalfall: &Petalfall) -> Vec<(String, Option<String>)> {
    petalfall
        .pinned_servers()
        .iter()
        .map(|s| (s.address.clone(), s.instance.clone()))
        .collect()
}

/// 只有固定服务器记住了这个实例（没有侧栏固定、不是当前选中）时，改名与删除也要报配置有变化，
/// 调用方才会落盘。
#[test]
fn rename_and_forget_carry_the_pinned_server_bindings() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    petalfall
        .set_pinned_servers(vec![
            pinned("a.example", Some("生存")),
            pinned("b.example", Some("创造")),
            pinned("c.example", None),
        ])
        .unwrap();

    assert!(petalfall.rename_instance_refs("生存", "生存 1.21.1"));
    assert_eq!(
        pinned_instances(&petalfall),
        vec![
            ("a.example".to_owned(), Some("生存 1.21.1".to_owned())),
            ("b.example".to_owned(), Some("创造".to_owned())),
            ("c.example".to_owned(), None),
        ]
    );
    assert!(!petalfall.rename_instance_refs("生存", "又一个"));

    assert!(petalfall.forget_instance("生存 1.21.1"));
    assert_eq!(
        pinned_instances(&petalfall),
        vec![
            ("a.example".to_owned(), None),
            ("b.example".to_owned(), Some("创造".to_owned())),
            ("c.example".to_owned(), None),
        ]
    );
    assert!(!petalfall.forget_instance("生存 1.21.1"));
}

fn parked(path: &str, pins: &[&str], selected: Option<&str>) -> crate::config::ParkedDirectory {
    crate::config::ParkedDirectory {
        path: PathBuf::from(path),
        sidebar_pins: pins.iter().map(|pin| (*pin).to_owned()).collect(),
        selected_version: selected.map(str::to_owned),
    }
}

/// 从当前目录移走（路径写法不同也算）：同删除，侧栏固定、当前选中、固定服务器记住的它都清掉；收起的别的目录
/// 里同名的引用不动，那是另一个实例。
#[test]
fn moving_out_of_the_current_directory_forgets_like_a_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    petalfall.set_sidebar_pins(vec!["生存".to_owned(), "建筑".to_owned()]);
    petalfall.set_selected_version(Some("生存".to_owned()));
    petalfall
        .set_pinned_servers(vec![
            pinned("a.example", Some("生存")),
            pinned("b.example", Some("建筑")),
        ])
        .unwrap();
    let elsewhere = parked("E:/PCL2/.minecraft", &["生存"], Some("生存"));
    petalfall.config_mut().parked_directories = vec![elsewhere.clone()];
    let current = PathBuf::from(
        petalfall
            .game_dir()
            .display()
            .to_string()
            .to_uppercase()
            .replace('\\', "/"),
    );

    assert!(petalfall.forget_moved_instance("生存", &current));
    assert_eq!(petalfall.config().sidebar_pins, vec!["建筑".to_owned()]);
    assert_eq!(petalfall.config().selected_version, None);
    assert_eq!(
        pinned_instances(&petalfall),
        vec![
            ("a.example".to_owned(), None),
            ("b.example".to_owned(), Some("建筑".to_owned())),
        ]
    );
    assert_eq!(petalfall.config().parked_directories, vec![elsewhere]);
    assert!(!petalfall.forget_moved_instance("生存", &current));
}

/// 从收起的目录移走：只改那条记录的固定与选中，当前目录的固定、选中与固定服务器都不动；改完固定与选中都空了的
/// 整条删掉，同切换目录时收起它们的规则。
#[test]
fn moving_out_of_a_parked_directory_only_edits_that_record() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    petalfall.set_sidebar_pins(vec!["生存".to_owned()]);
    petalfall.set_selected_version(Some("生存".to_owned()));
    petalfall
        .set_pinned_servers(vec![pinned("a.example", Some("生存"))])
        .unwrap();
    let hmcl = parked("E:/HMCL/.minecraft", &["生存"], None);
    petalfall.config_mut().parked_directories = vec![
        parked("E:/PCL2/.minecraft", &["生存", "创造"], Some("生存")),
        hmcl.clone(),
    ];

    assert!(petalfall.forget_moved_instance("生存", Path::new("e:\\pcl2\\.minecraft\\")));
    assert_eq!(
        petalfall.config().parked_directories,
        vec![parked("E:/PCL2/.minecraft", &["创造"], None), hmcl.clone()]
    );
    assert_eq!(petalfall.config().sidebar_pins, vec!["生存".to_owned()]);
    assert_eq!(petalfall.config().selected_version.as_deref(), Some("生存"));
    assert_eq!(
        pinned_instances(&petalfall),
        vec![("a.example".to_owned(), Some("生存".to_owned()))]
    );
    assert!(!petalfall.forget_moved_instance("生存", Path::new("E:/PCL2/.minecraft")));

    assert!(petalfall.forget_moved_instance("生存", Path::new("E:/HMCL/.minecraft")));
    assert_eq!(
        petalfall.config().parked_directories,
        vec![parked("E:/PCL2/.minecraft", &["创造"], None)]
    );
    petalfall
        .config_mut()
        .parked_directories
        .push(parked("F:/mc", &[], Some("只选中")));
    assert!(petalfall.forget_moved_instance("只选中", Path::new("F:/mc")));
    assert_eq!(
        petalfall.config().parked_directories,
        vec![parked("E:/PCL2/.minecraft", &["创造"], None)]
    );
    assert!(!petalfall.forget_moved_instance("生存", Path::new("G:/没记过/.minecraft")));
}

/// 改名途中切走了当前目录：只改改名所在的那个收起目录那条的固定与选中，当前目录里同名的引用、固定服务器与别的
/// 收起目录都不动；改名所在的仍是当前目录时同 rename_instance_refs，连固定服务器一起改。
#[test]
fn renaming_in_a_parked_directory_only_edits_that_record() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    petalfall.set_sidebar_pins(vec!["生存".to_owned()]);
    petalfall.set_selected_version(Some("生存".to_owned()));
    petalfall
        .set_pinned_servers(vec![pinned("a.example", Some("生存"))])
        .unwrap();
    let hmcl = parked("E:/HMCL/.minecraft", &["生存"], Some("生存"));
    petalfall.config_mut().parked_directories = vec![
        parked("E:/PCL2/.minecraft", &["创造", "生存"], Some("生存")),
        hmcl.clone(),
    ];

    assert!(petalfall.rename_moved_instance_refs(
        "生存",
        "生存二",
        Path::new("e:\\pcl2\\.minecraft\\")
    ));
    assert_eq!(
        petalfall.config().parked_directories,
        vec![
            parked("E:/PCL2/.minecraft", &["创造", "生存二"], Some("生存二")),
            hmcl
        ]
    );
    assert_eq!(petalfall.config().sidebar_pins, vec!["生存".to_owned()]);
    assert_eq!(petalfall.config().selected_version.as_deref(), Some("生存"));
    assert_eq!(
        pinned_instances(&petalfall),
        vec![("a.example".to_owned(), Some("生存".to_owned()))]
    );
    // 那条里已经没有旧名，也没有与新名字同名的固定：不报变化。再用「生存二」当新名字就是改名占住同名旧固定的名字，
    // 那一项会被当成旧固定去掉。
    assert!(!petalfall.rename_moved_instance_refs(
        "生存",
        "生存四",
        Path::new("E:/PCL2/.minecraft")
    ));
    assert!(!petalfall.rename_moved_instance_refs(
        "生存",
        "生存二",
        Path::new("G:/没记过/.minecraft")
    ));

    let current = petalfall.game_dir().to_path_buf();
    assert!(petalfall.rename_moved_instance_refs("生存", "生存三", &current));
    assert_eq!(petalfall.config().sidebar_pins, vec!["生存三".to_owned()]);
    assert_eq!(
        petalfall.config().selected_version.as_deref(),
        Some("生存三")
    );
    assert_eq!(
        pinned_instances(&petalfall),
        vec![("a.example".to_owned(), Some("生存三".to_owned()))]
    );
}

#[tokio::test]
async fn sidebar_pins_reject_overflow_duplicates_and_unknown_ids() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    let ids: Vec<String> = (1..=6).map(|i| format!("i{i}")).collect();
    for id in &ids {
        write_version(petalfall.game_dir(), id, &vanilla_json("1.21.1"));
    }
    petalfall
        .validate_sidebar_pins(&ids[..MAX_SIDEBAR_PINS])
        .await
        .unwrap();

    let pins_err = |err: CoreError| match err {
        CoreError::Instance(InstanceError::InvalidPins { reason, id }) => (reason, id),
        other => panic!("应报固定列表不合法，实际：{other:?}"),
    };
    let too_many = petalfall.validate_sidebar_pins(&ids).await.unwrap_err();
    assert_eq!(pins_err(too_many), (PinsViolation::TooMany, None));
    let dup = petalfall
        .validate_sidebar_pins(&["i1".into(), "i2".into(), "i1".into()])
        .await
        .unwrap_err();
    assert_eq!(pins_err(dup), (PinsViolation::Duplicate, Some("i1".into())));
    let missing = petalfall
        .validate_sidebar_pins(&["i1".into(), "ghost".into()])
        .await
        .unwrap_err();
    assert_eq!(
        pins_err(missing),
        (PinsViolation::NotFound, Some("ghost".into()))
    );

    petalfall.set_sidebar_pins(vec!["i2".into(), "gone".into(), "i1".into()]);
    let read = petalfall.read_sidebar_pins().await.unwrap();
    assert_eq!(read.shown, vec!["i2".to_owned(), "i1".to_owned()]);
    assert_eq!(read.gone, vec!["gone".to_owned()]);
}

/// 固定过的目录后来不列出了：侧栏看不见它，它也不该占名额，但目录还在，不从配置里清掉。损坏的实例照常列在
/// 实例库里，固定着就还算。
#[tokio::test]
async fn hidden_versions_take_no_sidebar_pin_slot() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    write_version(
        &game,
        NATURAL_NEOFORGE,
        &neoforge_json(NATURAL_NEOFORGE, "1.21.1"),
    );
    write_version(
        &game,
        "光影叠加",
        &format!(r#"{{"id":"光影叠加","inheritsFrom":"{NATURAL_NEOFORGE}","type":"release"}}"#),
    );
    write_base_record(&game, &["1.21.1"]);
    std::fs::create_dir_all(game.join("versions").join("坏的")).unwrap();
    let visible: Vec<String> = (1..=3).map(|i| format!("i{i}")).collect();
    for id in &visible {
        write_version(&game, id, &vanilla_json("1.21.1"));
    }
    let mut pins = vec!["1.21.1".to_owned(), NATURAL_NEOFORGE.to_owned()];
    pins.extend(visible.iter().cloned());
    pins.push("坏的".to_owned());
    pins.push("光影叠加".to_owned());
    petalfall.set_sidebar_pins(pins.clone());

    let read = petalfall.read_sidebar_pins().await.unwrap();

    assert_eq!(read.shown, ["i1", "i2", "i3", "坏的", "光影叠加"]);
    assert_eq!(read.shown.len(), MAX_SIDEBAR_PINS);
    petalfall.validate_sidebar_pins(&read.shown).await.unwrap();
    assert_eq!(read.gone, Vec::<String>::new());
    assert!(!petalfall.prune_sidebar_pins(&read));
    assert_eq!(petalfall.config().sidebar_pins, pins);
}

/// 在落樱之外删掉的实例：读固定时确认它不在了，从配置里去掉（重复的、拼不进路径的一并去掉），其余保持原顺序；
/// 之后新建同名的实例，它不再一出现就是固定的。
#[tokio::test]
async fn pins_of_an_instance_deleted_outside_are_pruned_so_a_namesake_starts_unpinned() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "生存", &vanilla_json("1.21.1"));
    let doomed = write_version(&game, "旧档", &vanilla_json("1.21.1"));
    write_version(&game, "创造", &vanilla_json("1.21.1"));
    petalfall.set_sidebar_pins(vec![
        "生存".into(),
        "旧档".into(),
        "创造".into(),
        "旧档".into(),
        "../别处".into(),
    ]);
    std::fs::remove_dir_all(&doomed).unwrap();

    let read = petalfall.read_sidebar_pins().await.unwrap();
    assert_eq!(read.shown, ["生存", "创造"]);
    assert_eq!(read.gone, ["旧档", "../别处"]);
    assert!(petalfall.prune_sidebar_pins(&read));
    assert_eq!(petalfall.config().sidebar_pins, ["生存", "创造"]);

    write_version(&game, "旧档", &vanilla_json("1.21.1"));
    let again = petalfall.read_sidebar_pins().await.unwrap();
    assert_eq!(again.shown, ["生存", "创造"]);
    assert_eq!(again.gone, Vec::<String>::new());
    assert!(!petalfall.prune_sidebar_pins(&again));
    assert_eq!(petalfall.config().sidebar_pins, ["生存", "创造"]);
}

/// 游戏目录还在、`versions` 整个没了：固定的实例确实都不在了。
#[tokio::test]
async fn pins_are_gone_when_the_game_dir_has_no_versions_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    std::fs::create_dir_all(petalfall.game_dir()).unwrap();
    petalfall.set_sidebar_pins(vec!["生存".into(), "创造".into()]);

    let read = petalfall.read_sidebar_pins().await.unwrap();
    assert_eq!(read.shown, Vec::<String>::new());
    assert_eq!(read.gone, ["生存", "创造"]);
    assert!(petalfall.prune_sidebar_pins(&read));
    assert_eq!(petalfall.config().sidebar_pins, Vec::<String>::new());
}

/// 游戏目录这一刻读不到（网络盘断开、数据格式记号比这一版新、读 versions 出错）都照常报错，游戏目录本身不在时
/// 一个都不算不在：配置里的固定原样留着，包括盘上确实没有的那个。
#[tokio::test]
async fn pins_are_kept_when_the_game_dir_cannot_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "生存", &vanilla_json("1.21.1"));
    let pins = vec!["生存".to_owned(), "旧档".to_owned()];
    petalfall.set_sidebar_pins(pins.clone());

    let unreachable: LookFn = Arc::new(|_: &Path| {
        Box::pin(async { DirLook::Unreachable(std::io::Error::from(std::io::ErrorKind::NotFound)) })
    });
    let fixture = GuardFixture {
        own: 1,
        look: Some(unreachable),
    };
    match with_fixture(fixture, petalfall.read_sidebar_pins())
        .await
        .unwrap_err()
    {
        CoreError::InvalidGameDirectory { path, problem } => {
            assert_eq!(path, game);
            assert_eq!(problem, GameDirProblem::Unavailable);
        }
        other => panic!("应报暂时连不上，实际是 {other:?}"),
    }

    write_stamp(&game, NEWER_STAMP);
    let err = with_fixture(own_format(2), petalfall.read_sidebar_pins())
        .await
        .unwrap_err();
    assert!(
        matches!(err, CoreError::GameDirDataTooNew { found: 3, .. }),
        "{err:?}"
    );
    std::fs::remove_file(stamp_file(&game)).unwrap();

    std::fs::rename(game.join("versions"), tmp.path().join("versions-moved")).unwrap();
    std::fs::write(game.join("versions"), b"not a folder").unwrap();
    match petalfall.read_sidebar_pins().await.unwrap_err() {
        CoreError::Instance(InstanceError::Io { path, .. }) => {
            assert_eq!(path, game.join("versions"));
        }
        other => panic!("应在 versions 上报读写错误，实际是 {other:?}"),
    }

    std::fs::remove_dir_all(&game).unwrap();
    let read = petalfall.read_sidebar_pins().await.unwrap();
    assert_eq!(read.shown, Vec::<String>::new());
    assert_eq!(read.gone, Vec::<String>::new());
    assert!(!petalfall.prune_sidebar_pins(&read));
    assert_eq!(petalfall.config().sidebar_pins, pins);
}

/// 只有文件或路径不存在才算不在。Windows 上盘符无效、找不到网络路径、找不到网络名也被标准库归成 NotFound，
/// 指定的网络名不再可用是网络盘中途断开：都是这一刻够不着，照常报错。
#[test]
fn only_a_missing_instance_dir_counts_a_pin_as_gone() {
    let dir = PathBuf::from("versions").join("生存");
    let io_path = |err: CoreError| match err {
        CoreError::Base(petalfall_base::Error::Io { path, .. }) => path,
        other => panic!("应报读写错误，实际是 {other:?}"),
    };
    assert!(!missing_by_lookup(dir.clone(), Ok(())).unwrap());
    #[cfg(windows)]
    {
        for code in [2, 3] {
            let looked = Err(std::io::Error::from_raw_os_error(code));
            assert!(missing_by_lookup(dir.clone(), looked).unwrap(), "{code}");
        }
        for code in [15, 53, 64, 67] {
            let looked = Err(std::io::Error::from_raw_os_error(code));
            let err = missing_by_lookup(dir.clone(), looked).unwrap_err();
            assert_eq!(io_path(err), dir, "{code}");
        }
    }
    #[cfg(not(windows))]
    assert!(
        missing_by_lookup(
            dir.clone(),
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        )
        .unwrap()
    );
    let denied = Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    assert_eq!(
        io_path(missing_by_lookup(dir.clone(), denied).unwrap_err()),
        dir
    );
}

/// 读完之后固定列表被改过、或换了游戏目录：确认只对读的那一刻的列表成立，这次什么都不去掉。
#[tokio::test]
async fn pruning_skips_pins_changed_after_the_read() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    let first = petalfall.game_dir().to_path_buf();
    write_version(&first, "生存", &vanilla_json("1.21.1"));
    let pins = vec!["生存".to_owned(), "旧档".to_owned()];
    petalfall.set_sidebar_pins(pins.clone());
    let read = petalfall.read_sidebar_pins().await.unwrap();
    assert_eq!(read.gone, ["旧档"]);

    // 读完之后侧栏整组写入过一次：写入时每项都核对过是现有实例，读时的确认对它已不成立。
    let refreshed = vec!["旧档".to_owned(), "生存".to_owned()];
    petalfall.set_sidebar_pins(refreshed.clone());
    assert!(!petalfall.prune_sidebar_pins(&read));
    assert_eq!(petalfall.config().sidebar_pins, refreshed);

    petalfall.set_sidebar_pins(pins.clone());
    let second = tmp.path().join("second").join(".minecraft");
    std::fs::create_dir_all(&second).unwrap();
    let probe = petalfall.probe_current_game_dir().await;
    petalfall.switch_game_directory(&second, &probe);
    petalfall.set_sidebar_pins(pins.clone());
    assert!(!petalfall.prune_sidebar_pins(&read));
    assert_eq!(petalfall.config().sidebar_pins, pins);
    let parked: Vec<_> = petalfall
        .config()
        .parked_directories
        .iter()
        .map(|parked| (parked.path.clone(), parked.sidebar_pins.clone()))
        .collect();
    assert_eq!(parked, vec![(first, pins)]);
}

/// 新建、导入建出实例之后：配置里与它同名（不分大小写）的固定去掉，其余保持原顺序；当前选中与固定服务器记住的实例不动，
/// 收起的别的目录里同名的固定也不动。
#[test]
fn a_new_instance_drops_the_namesake_pins_but_keeps_the_selection() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    petalfall.set_sidebar_pins(vec![
        "生存".to_owned(),
        "Sky".to_owned(),
        "创造".to_owned(),
        "SKY".to_owned(),
    ]);
    petalfall.set_selected_version(Some("Sky".to_owned()));
    petalfall
        .set_pinned_servers(vec![pinned("a.example", Some("Sky"))])
        .unwrap();
    let elsewhere = parked("E:/PCL2/.minecraft", &["Sky"], Some("Sky"));
    petalfall.config_mut().parked_directories = vec![elsewhere.clone()];
    let current = PathBuf::from(
        petalfall
            .game_dir()
            .display()
            .to_string()
            .to_uppercase()
            .replace('\\', "/"),
    );

    assert!(petalfall.forget_namesake_pins("sky", &current));
    assert_eq!(petalfall.config().sidebar_pins, ["生存", "创造"]);
    assert_eq!(petalfall.config().selected_version.as_deref(), Some("Sky"));
    assert_eq!(
        pinned_instances(&petalfall),
        vec![("a.example".to_owned(), Some("Sky".to_owned()))]
    );
    assert_eq!(petalfall.config().parked_directories, vec![elsewhere]);
    assert!(!petalfall.forget_namesake_pins("sky", &current));
    assert!(!petalfall.forget_namesake_pins("空岛", &current));
    assert_eq!(petalfall.config().sidebar_pins, ["生存", "创造"]);
}

/// 新建、导入途中切走了当前目录：只改建出实例的那个收起目录那条，选中照旧；改完固定与选中都空了的整条删掉。
#[test]
fn a_new_instance_in_a_parked_directory_only_edits_that_record() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    petalfall.set_sidebar_pins(vec!["生存".to_owned()]);
    let hmcl = parked("E:/HMCL/.minecraft", &["生存"], None);
    petalfall.config_mut().parked_directories = vec![
        parked("E:/PCL2/.minecraft", &["创造", "生存"], Some("生存")),
        hmcl.clone(),
        parked("F:/mc", &["生存"], None),
    ];

    assert!(petalfall.forget_namesake_pins("生存", Path::new("e:\\pcl2\\.minecraft\\")));
    assert_eq!(
        petalfall.config().parked_directories,
        vec![
            parked("E:/PCL2/.minecraft", &["创造"], Some("生存")),
            hmcl.clone(),
            parked("F:/mc", &["生存"], None),
        ]
    );
    assert_eq!(petalfall.config().sidebar_pins, ["生存"]);

    assert!(petalfall.forget_namesake_pins("生存", Path::new("F:/mc")));
    assert_eq!(
        petalfall.config().parked_directories,
        vec![parked("E:/PCL2/.minecraft", &["创造"], Some("生存")), hmcl]
    );
    assert!(!petalfall.forget_namesake_pins("生存", Path::new("G:/没记过/.minecraft")));
}

/// 旧名还留在固定里时把另一个实例改名成它：去掉旧的那一项，改名的实例留在自己原来的位置，列表里只有一项新名字，
/// 整组写回照常通过；当前选中不动。只改大小写、配置里本来就重复的也只留一项。
#[tokio::test]
async fn renaming_onto_a_name_left_in_the_pins_keeps_a_single_pin() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "创造", &vanilla_json("1.21.1"));
    write_version(&game, "空岛", &vanilla_json("1.21.1"));
    petalfall.set_sidebar_pins(vec!["生存".into(), "创造".into(), "空岛".into()]);
    petalfall.set_selected_version(Some("生存".to_owned()));

    petalfall
        .rename_instance_files("空岛", "生存")
        .await
        .unwrap();
    assert!(petalfall.rename_instance_refs("空岛", "生存"));
    assert_eq!(petalfall.config().sidebar_pins, ["创造", "生存"]);
    assert_eq!(petalfall.config().selected_version.as_deref(), Some("生存"));
    let pins = petalfall.config().sidebar_pins.clone();
    petalfall.validate_sidebar_pins(&pins).await.unwrap();
    assert_eq!(petalfall.read_sidebar_pins().await.unwrap().shown, pins);

    petalfall.set_sidebar_pins(vec!["sky".into(), "a".into(), "x".into()]);
    assert!(petalfall.rename_instance_refs("x", "Sky"));
    assert_eq!(petalfall.config().sidebar_pins, ["a", "Sky"]);
    assert!(petalfall.rename_instance_refs("Sky", "sky"));
    assert_eq!(petalfall.config().sidebar_pins, ["a", "sky"]);
    petalfall.set_sidebar_pins(vec!["y".into(), "a".into(), "y".into()]);
    assert!(petalfall.rename_instance_refs("y", "z"));
    assert_eq!(petalfall.config().sidebar_pins, ["z", "a"]);
}

/// 改名途中切走了当前目录：收起的那条同样只留一项新名字；去掉之后固定与选中都空了的整条删掉。
#[test]
fn renaming_onto_a_pinned_name_in_a_parked_directory_keeps_a_single_pin() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    petalfall.config_mut().parked_directories = vec![
        parked("E:/PCL2/.minecraft", &["生存", "创造", "空岛"], None),
        parked("F:/mc", &["生存"], None),
    ];

    assert!(petalfall.rename_moved_instance_refs("空岛", "生存", Path::new("E:/PCL2/.minecraft")));
    assert!(petalfall.rename_moved_instance_refs("空岛", "生存", Path::new("F:/mc")));
    assert_eq!(
        petalfall.config().parked_directories,
        vec![parked("E:/PCL2/.minecraft", &["创造", "生存"], None)]
    );
}

/// 配置里已经有两项同名（旧版本改名留下的）：只显示第一项，前端照显示的整组写回时不被按重复拒掉。
#[tokio::test]
async fn duplicated_pins_are_shown_once() {
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "生存", &vanilla_json("1.21.1"));
    write_version(&game, "创造", &vanilla_json("1.21.1"));
    petalfall.set_sidebar_pins(vec!["生存".into(), "创造".into(), "生存".into()]);

    let read = petalfall.read_sidebar_pins().await.unwrap();
    assert_eq!(read.shown, ["生存", "创造"]);
    assert_eq!(read.gone, Vec::<String>::new());
    petalfall.validate_sidebar_pins(&read.shown).await.unwrap();
}

#[tokio::test]
async fn new_instance_names_are_checked_against_existing_ones_case_insensitively() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    petalfall.check_new_instance_name("全新").await.unwrap();
    write_version(petalfall.game_dir(), "Survival", &vanilla_json("1.21.1"));
    let err = petalfall
        .check_new_instance_name("survival")
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CoreError::Instance(InstanceError::InvalidName {
            violation: NameViolation::Duplicate,
            ..
        })
    ));
}

/// 新建的实例名字总落在交给 Java 的路径上，读不了的不收；改名与复制看现有实例的布局：自带客户端 jar 的、隔离的不收，
/// 继承原版又不隔离的照收，它启动时路径上没有自己的名字。
#[cfg(windows)]
#[tokio::test]
async fn names_java_cannot_read_are_refused_only_where_they_reach_the_launch_path() {
    let name = "Sky\u{20BB7}";
    // 系统代码页切成 UTF-8 的机器上什么名字都读得了。
    let Err(expected) = java_readable_name(name) else {
        return;
    };
    let refused = |result: Result<()>| match result {
        Err(CoreError::Instance(InstanceError::InvalidName { violation, .. })) => {
            assert_eq!(violation, expected)
        }
        other => panic!("应报名称里有 Java 读不了的字符，实际：{other:?}"),
    };
    let tmp = tempfile::tempdir().unwrap();
    let mut petalfall = petalfall_at(tmp.path());
    petalfall.set_isolation_policy(IsolationPolicy::Disabled);
    let game = petalfall.game_dir().to_path_buf();
    write_version(&game, "1.21.1", &vanilla_json("1.21.1"));
    write_version(&game, "shared", &fabric_json("shared", "1.21.1"));
    let isolated = write_version(&game, "isolated", &fabric_json("isolated", "1.21.1"));
    std::fs::create_dir_all(isolated.join("saves").join("world")).unwrap();
    write_version(&game, "own", &vanilla_json("own"));

    let listed: BTreeMap<String, bool> = petalfall
        .list_instances()
        .await
        .unwrap()
        .into_iter()
        .map(|one| (one.id, one.version.name_is_on_java_path()))
        .collect();
    assert!(listed["own"] && listed["isolated"] && !listed["shared"]);

    refused(petalfall.check_new_instance_name(name).await);
    for id in ["own", "isolated"] {
        refused(petalfall.check_clone_name(id, name).await);
        refused(petalfall.rename_instance_files(id, name).await);
        assert!(game.join("versions").join(id).is_dir(), "{id} 应原样留着");
    }
    petalfall.check_clone_name("shared", name).await.unwrap();
    petalfall
        .rename_instance_files("shared", name)
        .await
        .unwrap();
    assert!(game.join("versions").join(name).is_dir());
}

// ---- 游戏目录的数据格式记号 ----

/// 被更新的预览版抬到 3 的记号。测试经 [`with_fixture`] 把这一版的号当作 2，它就比这一版新。
pub(crate) const NEWER_STAMP: &str = r#"{"data_format":3,"written_by":"1.1.0-dev.57"}"#;
/// [`NEWER_STAMP`] 里 `written_by` 的原文。
pub(crate) const NEWER_WRITER: &str = "1.1.0-dev.57";

pub(crate) fn own_format(own: u32) -> GuardFixture {
    GuardFixture { own, look: None }
}

pub(crate) fn stamp_file(game_dir: &Path) -> PathBuf {
    game_dir.join(PETALFALL_META_DIR).join(STAMP_FILE)
}

pub(crate) fn write_stamp(game_dir: &Path, contents: &str) {
    let path = stamp_file(game_dir);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// 目录下每个条目的相对路径、修改时间与文件字节（文件夹不记字节）。前后各拍一次，比对出有没有文件
/// 被改过、多出或少了。
pub(crate) fn disk_state(root: &Path) -> BTreeMap<PathBuf, (SystemTime, Option<Vec<u8>>)> {
    walk(root)
        .into_iter()
        .map(|path| {
            let meta = std::fs::metadata(&path).unwrap();
            let bytes = meta.is_file().then(|| std::fs::read(&path).unwrap());
            let relative = path.strip_prefix(root).unwrap().to_owned();
            (relative, (meta.modified().unwrap(), bytes))
        })
        .collect()
}

fn unreadable_reason(contents: &str) -> StampProblem {
    match parse_stamp(StampFile::Contents(contents.as_bytes())) {
        StampRead::Unreadable { reason } => reason,
        other => panic!("夹具应当读不懂，实际是 {other:?}"),
    }
}

/// 有两个实例的游戏目录：原版，以及装了 Mod、有存档与设置、继承原版的模组实例。
async fn game_dir_with_instances(game_dir: &Path) {
    write_version(game_dir, "1.21.1", &vanilla_json("1.21.1"));
    let modded = write_version(game_dir, "生存", &fabric_json("生存", "1.21.1"));
    std::fs::create_dir_all(modded.join("mods")).unwrap();
    std::fs::write(modded.join("mods").join("sodium.jar"), b"jar").unwrap();
    std::fs::create_dir_all(modded.join("saves").join("世界")).unwrap();
    VersionSettingsStore::for_version_dir(&modded)
        .save(&VersionSettings {
            description: Some("周末一起玩".into()),
            ..VersionSettings::default()
        })
        .await
        .unwrap();
}

/// `versions` 是个文件的游戏目录：扫描读它必然出错，交回的错误能看出有没有走到扫描。
fn game_dir_that_fails_the_scan(game_dir: &Path) {
    std::fs::create_dir_all(game_dir).unwrap();
    std::fs::write(game_dir.join("versions"), b"not a folder").unwrap();
}

fn ids(list: &[InstanceSummary]) -> Vec<&str> {
    list.iter().map(|summary| summary.id.as_str()).collect()
}

#[tokio::test]
async fn list_instances_refuses_a_newer_game_dir_and_touches_no_file() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    game_dir_with_instances(&game).await;
    write_stamp(&game, NEWER_STAMP);
    let before = disk_state(tmp.path());

    match with_fixture(own_format(2), petalfall.list_instances())
        .await
        .unwrap_err()
    {
        CoreError::GameDirDataTooNew {
            path,
            found,
            supported,
            written_by,
        } => {
            assert_eq!(path, game);
            assert_eq!((found, supported), (3, 2));
            assert_eq!(written_by.as_deref(), Some(NEWER_WRITER));
        }
        other => panic!("应报游戏目录太新，实际是 {other:?}"),
    }
    assert_eq!(disk_state(tmp.path()), before);
}

/// 不换本版号：读不懂与号是多少无关，生产的这条路同样在扫描之前拦下。
#[tokio::test]
async fn list_instances_refuses_an_unreadable_stamp_and_touches_no_file() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    game_dir_with_instances(&game).await;
    let contents = r#"{"data_format":"3"}"#;
    write_stamp(&game, contents);
    let before = disk_state(tmp.path());

    match petalfall.list_instances().await.unwrap_err() {
        CoreError::DataFormatUnreadable { path, reason } => {
            assert_eq!(path, game);
            assert_eq!(reason, unreadable_reason(contents));
        }
        other => panic!("应报记号读不懂，实际是 {other:?}"),
    }
    assert_eq!(disk_state(tmp.path()), before);
}

#[tokio::test]
async fn a_refused_game_dir_is_not_scanned() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    game_dir_that_fails_the_scan(&game);

    // 对照：记号等于这一版时放行，扫描照常进行，在 versions 上出错。
    write_stamp(&game, r#"{"data_format":2}"#);
    match with_fixture(own_format(2), petalfall.list_instances())
        .await
        .unwrap_err()
    {
        CoreError::Instance(InstanceError::Io { path, .. }) => {
            assert_eq!(path, game.join("versions"));
        }
        other => panic!("放行后应扫描并在 versions 上出错，实际是 {other:?}"),
    }

    write_stamp(&game, NEWER_STAMP);
    let err = with_fixture(own_format(2), petalfall.list_instances())
        .await
        .unwrap_err();
    assert!(
        matches!(err, CoreError::GameDirDataTooNew { found: 3, .. }),
        "{err:?}"
    );

    write_stamp(&game, "not json");
    let err = with_fixture(own_format(2), petalfall.list_instances())
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CoreError::DataFormatUnreadable { reason, .. } if *reason == unreadable_reason("not json")),
        "{err:?}"
    );
}

/// 看目录、读记号超过探测时限：报暂时连不上，不扫描、不抬号；用户重试时及时读到「太新」就照常拦下。
#[tokio::test(start_paused = true)]
async fn a_stamp_read_past_the_probe_limit_is_unavailable_and_nothing_is_scanned() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    game_dir_that_fails_the_scan(&game);
    let before = disk_state(tmp.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let look: LookFn = {
        let calls = calls.clone();
        Arc::new(move |_: &Path| {
            let call = calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if call == 0 {
                    // 挂起的网络盘：迟迟读不完，读完了也只是号更低、该抬号的记号。
                    tokio::time::sleep(DIR_PROBE_TIMEOUT * 3).await;
                    DirLook::Stamp(parse_stamp(StampFile::Missing))
                } else {
                    DirLook::Stamp(parse_stamp(StampFile::Contents(NEWER_STAMP.as_bytes())))
                }
            })
        })
    };
    let fixture = GuardFixture {
        own: 2,
        look: Some(look),
    };

    let started = Instant::now();
    let err = with_fixture(fixture.clone(), petalfall.list_instances())
        .await
        .unwrap_err();
    let elapsed = started.elapsed();
    match err {
        CoreError::InvalidGameDirectory { path, problem } => {
            assert_eq!(path, game);
            assert_eq!(problem, GameDirProblem::Unavailable);
        }
        other => panic!("应报暂时连不上，实际是 {other:?}"),
    }
    assert!(elapsed >= DIR_PROBE_TIMEOUT, "提前放弃了：{elapsed:?}");
    assert!(elapsed < DIR_PROBE_TIMEOUT * 5 / 4, "等太久：{elapsed:?}");
    assert_eq!(disk_state(tmp.path()), before, "超时后不该抬号");

    match with_fixture(fixture, petalfall.list_instances())
        .await
        .unwrap_err()
    {
        CoreError::GameDirDataTooNew {
            path,
            found,
            supported,
            written_by,
        } => {
            assert_eq!(path, game);
            assert_eq!((found, supported), (3, 2));
            assert_eq!(written_by.as_deref(), Some(NEWER_WRITER));
        }
        other => panic!("应报游戏目录太新，实际是 {other:?}"),
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(disk_state(tmp.path()), before);
}

#[tokio::test]
async fn a_missing_game_dir_lists_nothing_and_creates_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());

    // 本版号取 2：关卡要是在这里写记号，一定会留下文件。
    let list = with_fixture(own_format(2), petalfall.list_instances())
        .await
        .unwrap();
    assert_eq!(list, Vec::<InstanceSummary>::new());
    assert!(!petalfall.game_dir().exists());
    assert_eq!(disk_state(tmp.path()), BTreeMap::new());
}

/// 关卡不记「核对过」：两次列实例之间另一台电脑把号抬高了，第二次就拒绝。
#[tokio::test]
async fn a_stamp_raised_between_two_listings_is_refused_by_the_second() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    game_dir_with_instances(&game).await;

    // 记号缺失算 1：「使用」方式把它抬到这一版的 2，照常列出。
    let list = with_fixture(own_format(2), petalfall.list_instances())
        .await
        .unwrap();
    assert_eq!(ids(&list), vec!["1.21.1", "生存"]);
    assert_eq!(
        std::fs::read_to_string(stamp_file(&game)).unwrap(),
        r#"{"data_format":2}"#
    );
    // 记号等于这一版：不写，照常列出。
    let before = disk_state(tmp.path());
    let list = with_fixture(own_format(2), petalfall.list_instances())
        .await
        .unwrap();
    assert_eq!(ids(&list), vec!["1.21.1", "生存"]);
    assert_eq!(disk_state(tmp.path()), before);

    write_stamp(&game, NEWER_STAMP);
    match with_fixture(own_format(2), petalfall.list_instances())
        .await
        .unwrap_err()
    {
        CoreError::GameDirDataTooNew {
            found, supported, ..
        } => assert_eq!((found, supported), (3, 2)),
        other => panic!("应报游戏目录太新，实际是 {other:?}"),
    }
}

/// 号比这一版大一的记号，`written_by` 同 [`NEWER_STAMP`]。不换本版号，走生产的那条路。
fn next_format_stamp() -> String {
    format!(
        r#"{{"data_format":{},"written_by":"{NEWER_WRITER}"}}"#,
        DATA_FORMAT + 1
    )
}

/// 号等于这一版的记号：关卡放行，什么都不写。
pub(crate) fn current_format_stamp() -> String {
    format!(r#"{{"data_format":{DATA_FORMAT}}}"#)
}

/// 号写成了字符串，哪一版都读不懂。
const UNREADABLE_STAMP: &str = r#"{"data_format":"3"}"#;

/// `err` 应是 `game` 被 [`next_format_stamp`] 拦下时的报错：带出记号里的号、这一版的号与写它的版本。
fn assert_too_new(err: CoreError, game: &Path) {
    match err {
        CoreError::GameDirDataTooNew {
            path,
            found,
            supported,
            written_by,
        } => {
            assert_eq!(path, game);
            assert_eq!((found, supported), (DATA_FORMAT + 1, DATA_FORMAT));
            assert_eq!(written_by.as_deref(), Some(NEWER_WRITER));
        }
        other => panic!("应报游戏目录太新，实际是 {other:?}"),
    }
}

/// `err` 应是 `game` 被 [`UNREADABLE_STAMP`] 拦下时的报错。
fn assert_unreadable(err: CoreError, game: &Path) {
    match err {
        CoreError::DataFormatUnreadable { path, reason } => {
            assert_eq!(path, game);
            assert_eq!(reason, unreadable_reason(UNREADABLE_STAMP));
        }
        other => panic!("应报记号读不懂，实际是 {other:?}"),
    }
}

/// 断言某个游戏目录被关卡拦下时报的错，见 [`assert_too_new`]、[`assert_unreadable`]。
pub(crate) type AssertRefused = fn(CoreError, &Path);

/// 关卡该拦下的两种记号，与各自该报的错。
pub(crate) fn refusing_stamps() -> [(String, AssertRefused); 2] {
    [
        (next_format_stamp(), assert_too_new),
        (UNREADABLE_STAMP.to_owned(), assert_unreadable),
    ]
}

/// 会往游戏目录写的实例入口，都对 [`game_dir_with_instances`] 里的「生存」下手。
#[derive(Debug, Clone, Copy)]
enum InstanceWrite {
    Settings,
    Delete,
    Rename,
}

impl InstanceWrite {
    const ALL: [Self; 3] = [Self::Settings, Self::Delete, Self::Rename];

    fn wanted_settings() -> VersionSettings {
        VersionSettings {
            memory_mb: Some(6144),
            ..VersionSettings::default()
        }
    }

    async fn run(self, petalfall: &Petalfall) -> Result<()> {
        match self {
            Self::Settings => {
                petalfall
                    .set_instance_settings("生存", &Self::wanted_settings())
                    .await
            }
            Self::Delete => petalfall
                .delete_instance_files("生存", RecordingDisposer::default())
                .await
                .map(|_existed| ()),
            Self::Rename => petalfall.rename_instance_files("生存", "创造").await,
        }
    }

    /// 放行时这次写入在盘上留下的结果。
    async fn assert_landed(self, game: &Path) {
        let versions = game.join("versions");
        match self {
            Self::Settings => assert_eq!(
                VersionSettingsStore::for_version_dir(&versions.join("生存"))
                    .load()
                    .await
                    .unwrap(),
                Self::wanted_settings()
            ),
            Self::Delete => assert!(!versions.join("生存").exists()),
            Self::Rename => {
                assert!(!versions.join("生存").exists());
                assert!(versions.join("创造").join("创造.json").is_file());
            }
        }
    }
}

/// 任务重试与列实例被拒后留下的旧列表都不经过列实例：每个写入口自己在动盘之前拦下。
#[tokio::test]
async fn instance_writes_refuse_a_newer_or_unreadable_game_dir_and_touch_no_file() {
    for write in InstanceWrite::ALL {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let game = petalfall.game_dir().to_path_buf();
        game_dir_with_instances(&game).await;
        for (stamp, assert_refused) in refusing_stamps() {
            write_stamp(&game, &stamp);
            let before = disk_state(tmp.path());
            let Err(err) = write.run(&petalfall).await else {
                panic!("{write:?} 应被记号 {stamp} 拦下");
            };
            assert_refused(err, &game);
            assert_eq!(disk_state(tmp.path()), before, "{write:?} 被拦下后动了盘");
        }

        // 对照：号等于这一版时放行，这次写入真的落盘，上面盘面没变不是因为它本来就不写。
        write_stamp(&game, &current_format_stamp());
        write.run(&petalfall).await.unwrap();
        write.assert_landed(&game).await;
    }
}

#[tokio::test]
async fn list_instances_marks_signed_pack_by_binding_file_presence() {
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall_at(tmp.path());
    let game = petalfall.game_dir().to_path_buf();
    game_dir_with_instances(&game).await;

    let meta_dir = game.join("versions").join("生存").join(PETALFALL_META_DIR);
    std::fs::create_dir_all(&meta_dir).unwrap();
    std::fs::write(meta_dir.join(crate::pack_signed::BINDING_FILE), b"{}").unwrap();

    let list = petalfall.list_instances().await.unwrap();
    let vanilla = list.iter().find(|item| item.id == "1.21.1").unwrap();
    let signed = list.iter().find(|item| item.id == "生存").unwrap();
    assert!(!vanilla.signed_pack);
    assert!(signed.signed_pack);
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in std::fs::read_dir(&current).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path.clone());
            }
            out.push(path);
        }
    }
    out
}
