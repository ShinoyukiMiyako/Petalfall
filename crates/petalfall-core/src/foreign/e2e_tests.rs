//! 端到端：在临时目录里造出来源启动器的文件，走扫描、预览、准备与落盘的整条导入路径；造出带 PCL、HMCL 版本设置的
//! 游戏目录，走预览与写入。各家解析器、复制计划与设置映射在这里接在一起跑，单测各自手造的中间结果不再出现。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use petalfall_instance::{IsolationOverride, Resolution, VersionSettings, VersionSettingsStore};
use petalfall_modpack::{PackLoader, PackLoaderKind};
use serde_json::json;
use wiremock::MockServer;

use super::*;
use crate::event::{CoreEvent, EventSink};
use crate::modpack::tests::{mount_fabric, mount_vanilla, petalfall};

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn random_bytes(len: usize) -> Vec<u8> {
    (0..len).map(|_| fastrand::u8(..)).collect()
}

/// 目录树的快照：相对路径（正斜杠）到文件内容，目录记为 None。
fn tree(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                out.insert(rel, None);
                walk(root, &path, out);
            } else {
                out.insert(rel, Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn ignored(key: &str, reason: IgnoredReason) -> IgnoredSetting {
    IgnoredSetting {
        key: key.to_owned(),
        reason,
    }
}

async fn import_as(
    petalfall: &Petalfall,
    source: &ForeignInstanceRef,
    name: &str,
    events: Option<&EventSink>,
) -> ForeignImportOutcome {
    let prepared = petalfall
        .prepare_foreign_import(source, name, false, events)
        .await
        .unwrap();
    petalfall
        .import_foreign_instance(prepared, "task-e2e", events)
        .await
        .unwrap()
}

async fn settings_of(dir: &Path) -> VersionSettings {
    VersionSettingsStore::for_version_dir(dir)
        .load()
        .await
        .unwrap()
}

/// Prism 数据目录里一个 Fabric 实例与一个从未启动过的原版实例：选数据目录扫出两个，预览的量与导入复制的量一致，
/// 单独设置的内存、JVM 参数与介绍写进新实例，日志不复制；从未启动的实例没有游戏文件夹，按空的导入。来源一个字节都不动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prism_instances_go_from_the_picked_data_folder_to_new_instances() {
    let server = MockServer::start().await;
    mount_vanilla(&server).await;
    mount_fabric(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("PrismLauncher");
    write(
        &data.join("prismlauncher.cfg"),
        b"[General]\nConfigVersion=1.2\nInstanceDir=instances\n",
    );
    let fabric_dir = data.join("instances").join("1.21.1 Fabric");
    write(
        &fabric_dir.join("instance.cfg"),
        "[General]\n\
         ConfigVersion=1.2\n\
         InstanceType=OneSix\n\
         name=樱花 生存\n\
         notes=周末一起玩\n\
         OverrideMemory=true\n\
         MaxMemAlloc=4000\n\
         MinMemAlloc=512\n\
         OverrideJavaArgs=true\n\
         JvmArgs=-Xss4M\n\
         OverrideWindow=true\n\
         MinecraftWinWidth=1280\n\
         MinecraftWinHeight=720\n"
            .as_bytes(),
    );
    write(
        &fabric_dir.join("mmc-pack.json"),
        serde_json::to_string_pretty(&json!({
            "formatVersion": 1,
            "components": [
                { "cachedName": "Minecraft", "uid": "net.minecraft", "version": "test" },
                { "uid": "net.fabricmc.intermediary", "version": "test", "dependencyOnly": true },
                { "cachedName": "Fabric Loader", "uid": "net.fabricmc.fabric-loader", "version": "0.15.0" }
            ]
        }))
        .unwrap()
        .as_bytes(),
    );
    let game = fabric_dir.join("minecraft");
    write(&game.join("mods").join("sodium.jar"), &random_bytes(4096));
    write(&game.join("options.txt"), b"guiScale:3\nlang:en_us\n");
    write(
        &game.join("saves").join("新世界").join("level.dat"),
        &random_bytes(512),
    );
    write(&game.join("logs").join("latest.log"), b"[main/INFO]");
    let fresh_dir = data.join("instances").join("fresh");
    write(
        &fresh_dir.join("instance.cfg"),
        "name=从未启动\n".as_bytes(),
    );
    write(
        &fresh_dir.join("mmc-pack.json"),
        serde_json::to_string(&json!({
            "formatVersion": 1,
            "components": [{ "uid": "net.minecraft", "version": "test" }]
        }))
        .unwrap()
        .as_bytes(),
    );
    let before = tree(&data);
    let petalfall = petalfall(tmp.path(), &server);

    let source = petalfall.scan_foreign_folder(&data).await.unwrap();
    assert_eq!(source.launcher, ForeignLauncher::Prism);
    assert_eq!(source.root, data);
    assert!(source.broken.is_empty(), "{:?}", source.broken);
    let names: Vec<&str> = source.instances.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["从未启动", "樱花 生存"]);
    let fresh = &source.instances[0];
    let fabric = &source.instances[1];
    assert_eq!(
        fabric.loader,
        Some(PackLoader {
            kind: PackLoaderKind::Fabric,
            version: "0.15.0".into(),
        })
    );

    let preview = petalfall
        .preview_foreign_import(&fabric.source, false)
        .await
        .unwrap();
    assert_eq!(preview.instance, *fabric);
    assert_eq!(preview.files, 3);
    assert_eq!(preview.bytes, 4096 + 22 + 512);
    assert!(preview.links.is_empty());
    assert_eq!(
        preview.mapped,
        MappedSettings {
            memory_mb: Some(4096),
            jvm_args: Some("-Xss4M".into()),
            resolution: Some(Resolution {
                width: 1280,
                height: 720,
            }),
            description: Some("周末一起玩".into()),
            ignored: vec![ignored("MinMemAlloc", IgnoredReason::MaxMemoryOnly)],
            ..Default::default()
        }
    );

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = import_as(&petalfall, &fabric.source, "樱花生存", Some(&tx)).await;
    drop(tx);
    let mut stages = Vec::new();
    while let Some(event) = rx.recv().await {
        if let CoreEvent::Stage(message) = event {
            stages.push(message);
        }
    }
    assert!(
        stages.contains(&"读取 Prism Launcher 中的实例 樱花 生存".to_owned()),
        "{stages:?}"
    );
    assert_eq!(outcome.launcher, ForeignLauncher::Prism);
    assert_eq!(
        (outcome.copied_files, outcome.copied_bytes),
        (preview.files, preview.bytes)
    );
    assert_eq!(outcome.ignored, preview.mapped.ignored);
    let dir = outcome.version_dir;
    assert_eq!(dir, petalfall.game_dir().join("versions").join("樱花生存"));
    assert_eq!(
        fs::read(dir.join("mods").join("sodium.jar")).unwrap(),
        fs::read(game.join("mods").join("sodium.jar")).unwrap()
    );
    assert_eq!(
        fs::read(dir.join("saves").join("新世界").join("level.dat")).unwrap(),
        fs::read(game.join("saves").join("新世界").join("level.dat")).unwrap()
    );
    assert!(!dir.join("logs").exists());
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("樱花生存.json")).unwrap()).unwrap();
    assert_eq!(json["inheritsFrom"], "test");
    assert_eq!(
        json["mainClass"],
        "net.fabricmc.loader.impl.launch.knot.KnotClient"
    );
    assert_eq!(
        settings_of(&dir).await,
        VersionSettings {
            memory_mb: Some(4096),
            jvm_args: "-Xss4M".into(),
            resolution: Resolution {
                width: 1280,
                height: 720,
            },
            window_follows_global: Some(false),
            isolation: IsolationOverride::Enabled,
            description: Some("周末一起玩".into()),
            ..VersionSettings::default()
        }
    );

    let preview = petalfall
        .preview_foreign_import(&fresh.source, false)
        .await
        .unwrap();
    assert_eq!((preview.files, preview.bytes), (0, 0));
    assert!(fresh.game_dir.ends_with("minecraft") && !fresh.game_dir.exists());
    let outcome = import_as(&petalfall, &fresh.source, "从未启动", None).await;
    assert_eq!((outcome.copied_files, outcome.copied_bytes), (0, 0));
    assert!(outcome.version_dir.join("从未启动.json").is_file());
    assert_eq!(
        settings_of(&outcome.version_dir).await,
        VersionSettings {
            isolation: IsolationOverride::Enabled,
            ..VersionSettings::default()
        },
        "来源没有单独设置窗口的仍跟随全局"
    );

    assert_eq!(tree(&data), before, "来源一个字节都不动");
}

/// CurseForge 的 Instances 文件夹里一个原版实例：扫出来、预览、导入，实例清单 `minecraftinstance.json` 与日志不复制，
/// 单独设置的内存与 JVM 参数写进新实例。来源一个字节都不动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curseforge_instance_goes_from_the_instances_folder_to_a_new_instance() {
    let server = MockServer::start().await;
    mount_vanilla(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    let instances = tmp
        .path()
        .join("curseforge")
        .join("minecraft")
        .join("Instances");
    let dir = instances.join("Create Together");
    write(
        &dir.join("minecraftinstance.json"),
        serde_json::to_string_pretty(&json!({
            "name": "机械动力",
            "gameVersion": "test",
            "baseModLoader": null,
            "isMemoryOverride": true,
            "allocatedMemory": 6144,
            "javaArgsOverride": "-Xss2M",
            "javaDirOverride": null,
            "installedAddons": []
        }))
        .unwrap()
        .as_bytes(),
    );
    write(&dir.join("mods").join("create.jar"), &random_bytes(2048));
    write(
        &dir.join("config").join("create-common.toml"),
        b"[worldgen]\n",
    );
    write(&dir.join("options.txt"), b"lang:zh_cn\n");
    write(&dir.join("logs").join("latest.log"), b"[main/INFO]");
    let before = tree(&instances);
    let petalfall = petalfall(tmp.path(), &server);

    let source = petalfall.scan_foreign_folder(&instances).await.unwrap();
    assert_eq!(source.launcher, ForeignLauncher::CurseForge);
    assert!(source.broken.is_empty(), "{:?}", source.broken);
    assert_eq!(source.instances.len(), 1);
    let instance = &source.instances[0];
    assert_eq!(instance.name, "机械动力");
    assert_eq!(
        instance.source,
        ForeignInstanceRef::Folder {
            launcher: ForeignLauncher::CurseForge,
            dir: dir.clone(),
        }
    );

    let preview = petalfall
        .preview_foreign_import(&instance.source, false)
        .await
        .unwrap();
    assert_eq!(preview.files, 3);
    assert_eq!(preview.bytes, 2048 + 11 + 11);
    assert_eq!(preview.mapped.memory_mb, Some(6144));
    assert_eq!(preview.mapped.jvm_args.as_deref(), Some("-Xss2M"));

    let outcome = import_as(&petalfall, &instance.source, "机械动力", None).await;
    assert_eq!(outcome.launcher, ForeignLauncher::CurseForge);
    assert_eq!(
        (outcome.copied_files, outcome.copied_bytes),
        (preview.files, preview.bytes)
    );
    let imported = outcome.version_dir;
    assert!(!imported.join("minecraftinstance.json").exists());
    assert!(!imported.join("logs").exists());
    assert_eq!(
        fs::read(imported.join("mods").join("create.jar")).unwrap(),
        fs::read(dir.join("mods").join("create.jar")).unwrap()
    );
    assert_eq!(
        fs::read(imported.join("options.txt")).unwrap(),
        b"lang:zh_cn\n"
    );
    assert_eq!(
        settings_of(&imported).await,
        VersionSettings {
            memory_mb: Some(6144),
            jvm_args: "-Xss2M".into(),
            isolation: IsolationOverride::Enabled,
            ..VersionSettings::default()
        }
    );

    assert_eq!(tree(&instances), before, "来源一个字节都不动");
}

/// 一个版本目录：建出 `versions/<id>`，按需写 PCL 与 HMCL 的设置文件。
fn version_dir(game_dir: &Path, id: &str) -> PathBuf {
    let dir = game_dir.join("versions").join(id);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_pcl(dir: &Path, lines: &[&str]) -> PathBuf {
    let path = dir.join("PCL").join("Setup.ini");
    write(&path, lines.join("\r\n").as_bytes());
    path
}

fn write_hmcl(dir: &Path, values: serde_json::Value) -> PathBuf {
    let path = dir.join("hmclversion.cfg");
    write(&path, serde_json::to_string(&values).unwrap().as_bytes());
    path
}

fn set_modified(path: &Path, time: SystemTime) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

/// 游戏目录里几个带 PCL、HMCL 版本设置的实例：预览列出各自将写入与保留的项、读不出的文件；逐个写入后设置按预览
/// 落盘，落樱里改过的内存保留；再预览已无可写的，再写入不改动。来源的设置文件一个字节都不动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launcher_settings_in_the_game_directory_are_previewed_and_written() {
    let server = MockServer::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let petalfall = petalfall(tmp.path(), &server);
    let game_dir = petalfall.game_dir().to_path_buf();
    let pcl_lines = [
        "VersionArgumentIndieV2:True",
        "VersionRamType:1",
        "VersionRamCustom:15",
        "VersionAdvanceJvm:-Xss4M",
        "VersionAdvanceGame:--demo",
    ];

    let pcl = write_pcl(&version_dir(&game_dir, "PCL 版本"), &pcl_lines);
    let hmcl = write_hmcl(
        &version_dir(&game_dir, "HMCL 版本"),
        json!({
            "usesGlobal": false,
            "javaArgs": "-XX:+UseG1GC",
            "maxMemory": 5000,
            "autoMemory": false,
            "width": 854,
            "height": 480,
            "fullscreen": false,
            "gameDirType": 0,
            "java": "Default"
        }),
    );
    let customised = version_dir(&game_dir, "已改过内存");
    let customised_pcl = write_pcl(&customised, &pcl_lines);
    VersionSettingsStore::for_version_dir(&customised)
        .save(&VersionSettings {
            memory_mb: Some(2048),
            ..VersionSettings::default()
        })
        .await
        .unwrap();
    let both = version_dir(&game_dir, "两家都有");
    let both_pcl = write_pcl(&both, &pcl_lines);
    let both_hmcl = write_hmcl(
        &both,
        json!({ "usesGlobal": false, "maxMemory": 8192, "autoMemory": false }),
    );
    let now = SystemTime::now();
    set_modified(&both_pcl, now - Duration::from_secs(3600));
    set_modified(&both_hmcl, now);
    let unreadable = write_pcl(&version_dir(&game_dir, "读不出"), &["VersionRamType:abc"]);
    version_dir(&game_dir, "没有设置");
    let sources = [
        &pcl,
        &hmcl,
        &customised_pcl,
        &both_pcl,
        &both_hmcl,
        &unreadable,
    ];
    let before: Vec<Vec<u8>> = sources.iter().map(|path| fs::read(path).unwrap()).collect();

    let preview = petalfall.preview_launcher_settings().await.unwrap();
    assert_eq!(preview.game_dir, game_dir);
    let pcl_changes = MappedSettings {
        memory_mb: Some(3072),
        jvm_args: Some("-Xss4M".into()),
        isolation: Some(IsolationOverride::Enabled),
        ignored: vec![ignored("VersionAdvanceGame", IgnoredReason::NoCounterpart)],
        ..Default::default()
    };
    assert_eq!(
        preview.entries,
        vec![
            LauncherSettingsEntry {
                id: "HMCL 版本".into(),
                source: SettingsSource::Hmcl,
                changes: MappedSettings {
                    memory_mb: Some(5120),
                    jvm_args: Some("-XX:+UseG1GC".into()),
                    resolution: Some(Resolution {
                        width: 854,
                        height: 480,
                    }),
                    fullscreen: Some(false),
                    isolation: Some(IsolationOverride::Disabled),
                    ..Default::default()
                },
                kept: Vec::new(),
            },
            LauncherSettingsEntry {
                id: "PCL 版本".into(),
                source: SettingsSource::Pcl,
                changes: pcl_changes.clone(),
                kept: Vec::new(),
            },
            LauncherSettingsEntry {
                id: "两家都有".into(),
                source: SettingsSource::Hmcl,
                changes: MappedSettings {
                    memory_mb: Some(8192),
                    ..Default::default()
                },
                kept: Vec::new(),
            },
            LauncherSettingsEntry {
                id: "已改过内存".into(),
                source: SettingsSource::Pcl,
                changes: pcl_changes.without(&[SettingField::MemoryMb]),
                kept: vec![SettingField::MemoryMb],
            },
        ]
    );
    assert_eq!(preview.broken.len(), 1);
    let broken = &preview.broken[0];
    assert_eq!(broken.id, "读不出");
    assert_eq!(broken.path, unreadable);
    assert!(
        broken
            .reason
            .to_string()
            .contains("VersionRamType 的值不是整数"),
        "{}",
        broken.reason
    );

    for entry in &preview.entries {
        assert!(
            petalfall.apply_launcher_settings(&entry.id).await.unwrap(),
            "{}",
            entry.id
        );
    }
    assert!(!petalfall.apply_launcher_settings("没有设置").await.unwrap());

    let settings = |id: &str| {
        let dir = game_dir.join("versions").join(id);
        async move { settings_of(&dir).await }
    };
    assert_eq!(
        settings("PCL 版本").await,
        VersionSettings {
            memory_mb: Some(3072),
            jvm_args: "-Xss4M".into(),
            isolation: IsolationOverride::Enabled,
            ..VersionSettings::default()
        }
    );
    assert_eq!(
        settings("HMCL 版本").await,
        VersionSettings {
            memory_mb: Some(5120),
            jvm_args: "-XX:+UseG1GC".into(),
            resolution: Resolution {
                width: 854,
                height: 480,
            },
            window_follows_global: Some(false),
            isolation: IsolationOverride::Disabled,
            ..VersionSettings::default()
        }
    );
    assert_eq!(settings("两家都有").await.memory_mb, Some(8192));
    assert_eq!(
        settings("已改过内存").await,
        VersionSettings {
            memory_mb: Some(2048),
            jvm_args: "-Xss4M".into(),
            isolation: IsolationOverride::Enabled,
            ..VersionSettings::default()
        }
    );

    // 写过一遍之后再看：各项都已不是默认值，无可写的；再写入不改动。
    let again = petalfall.preview_launcher_settings().await.unwrap();
    assert_eq!(again.entries.len(), 4);
    assert!(
        again.entries.iter().all(|entry| entry.changes.is_empty()),
        "{:?}",
        again.entries
    );
    for entry in &again.entries {
        assert!(!petalfall.apply_launcher_settings(&entry.id).await.unwrap());
    }

    let after: Vec<Vec<u8>> = sources.iter().map(|path| fs::read(path).unwrap()).collect();
    assert_eq!(after, before, "来源的设置文件一个字节都不动");
}

/// 官方启动器的 `.minecraft`：一个选「最新版本」、共用 `.minecraft` 的默认配置，一个游戏文件夹另设的 Fabric 配置。选
/// 文件夹扫出两个，「最新版本」按版本清单定下；导入时启动器自己的目录与账户文件不复制，`skip_saves` 时存档也不复制，
/// 游戏文件夹里的 Mod 与设置照常复制。来源一个字节都不动。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn official_profiles_go_from_the_picked_minecraft_folder_to_new_instances() {
    let server = MockServer::start().await;
    mount_vanilla(&server).await;
    mount_fabric(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("official").join(".minecraft");
    let fabric_game = tmp.path().join("official").join("fabric");
    write(
        &data.join("launcher_profiles.json"),
        serde_json::to_string_pretty(&json!({
            "profiles": {
                "6e1c2a0b5d7f4e3a9c8b7a6f5e4d3c2b": {
                    "created": "1970-01-02T00:00:00.000Z",
                    "icon": "Grass",
                    "lastUsed": "2026-12-10T12:00:00.000Z",
                    "lastVersionId": "latest-release",
                    "name": "",
                    "type": "latest-release"
                },
                "fabric": {
                    "gameDir": fabric_game.to_str().unwrap(),
                    "javaArgs": "-Xmx6G -XX:+UseG1GC",
                    "lastUsed": "2026-12-01T12:00:00.000Z",
                    "lastVersionId": "fabric-loader-0.15.0-test",
                    "name": "Fabric 生存",
                    "type": "custom"
                }
            },
            "settings": { "profileSorting": "ByLastPlayed" },
            "version": 3
        }))
        .unwrap()
        .as_bytes(),
    );
    write(
        &data
            .join("versions")
            .join("fabric-loader-0.15.0-test")
            .join("fabric-loader-0.15.0-test.json"),
        serde_json::to_string(&json!({
            "id": "fabric-loader-0.15.0-test",
            "inheritsFrom": "test",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{ "name": "net.fabricmc:fabric-loader:0.15.0" }]
        }))
        .unwrap()
        .as_bytes(),
    );
    write(&data.join("versions/test/test.jar"), &random_bytes(256));
    write(&data.join("libraries/a/b.jar"), &random_bytes(128));
    write(&data.join("assets/indexes/test.json"), b"{}");
    write(&data.join("launcher_accounts_microsoft_store.json"), b"{}");
    write(&data.join("launcher_log.txt"), b"log");
    write(&data.join("options.txt"), b"lang:zh_cn\n");
    write(
        &data.join("saves").join("新世界").join("level.dat"),
        &random_bytes(512),
    );
    write(&data.join("logs").join("latest.log"), b"[main/INFO]");
    write(
        &fabric_game.join("mods").join("sodium.jar"),
        &random_bytes(1024),
    );
    write(
        &fabric_game.join("saves").join("空岛").join("level.dat"),
        &random_bytes(300),
    );
    let before = (tree(&data), tree(&fabric_game));
    let petalfall = petalfall(tmp.path(), &server);

    let source = petalfall.scan_foreign_folder(&data).await.unwrap();
    assert_eq!(source.launcher, ForeignLauncher::Official);
    assert_eq!(source.root, data);
    assert!(source.broken.is_empty(), "{:?}", source.broken);
    let release = &source.instances[0];
    let fabric = &source.instances[1];
    assert_eq!(
        (release.name.as_str(), release.minecraft.as_str()),
        ("", "test")
    );
    assert_eq!(release.game_dir, data);
    assert_eq!(
        release.profile.as_ref().unwrap().kind,
        ProfileKind::LatestRelease
    );
    assert_eq!(fabric.name, "Fabric 生存");
    assert_eq!(
        fabric.loader,
        Some(PackLoader {
            kind: PackLoaderKind::Fabric,
            version: "0.15.0".into(),
        })
    );

    // 共用 `.minecraft`：只数 options.txt 与存档，启动器的目录、账户文件与日志都不算。
    let preview = petalfall
        .preview_foreign_import(&release.source, false)
        .await
        .unwrap();
    assert_eq!((preview.files, preview.bytes), (2, 11 + 512));
    let without_saves = petalfall
        .preview_foreign_import(&release.source, true)
        .await
        .unwrap();
    assert_eq!((without_saves.files, without_saves.bytes), (1, 11));

    let outcome = import_as(&petalfall, &release.source, "最新版本", None).await;
    assert_eq!(outcome.launcher, ForeignLauncher::Official);
    assert_eq!(
        (outcome.copied_files, outcome.copied_bytes),
        (preview.files, preview.bytes)
    );
    let dir = outcome.version_dir;
    let mut top: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    top.sort();
    assert_eq!(top, [".petalfall", "options.txt", "saves", "最新版本.json"]);
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("最新版本.json")).unwrap()).unwrap();
    assert_eq!(json["id"], "最新版本");

    let prepared = petalfall
        .prepare_foreign_import(&fabric.source, "Fabric 生存", true, None)
        .await
        .unwrap();
    let outcome = petalfall
        .import_foreign_instance(prepared, "task-e2e", None)
        .await
        .unwrap();
    let dir = outcome.version_dir;
    assert_eq!((outcome.copied_files, outcome.copied_bytes), (1, 1024));
    assert!(dir.join("mods").join("sodium.jar").is_file());
    assert!(!dir.join("saves").exists());
    assert_eq!(
        settings_of(&dir).await,
        VersionSettings {
            jvm_args: "-Xmx6G -XX:+UseG1GC".into(),
            isolation: IsolationOverride::Enabled,
            ..VersionSettings::default()
        }
    );

    assert_eq!(
        (tree(&data), tree(&fabric_game)),
        before,
        "来源一个字节都不动"
    );
}

/// 版本清单取不到时：选「最新」的配置列进读不出的一栏、带着配置名与类型，指定了版本的照常列出。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn latest_profiles_are_listed_as_unreadable_without_the_manifest() {
    let server = MockServer::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join(".minecraft");
    write(
        &data.join("launcher_profiles.json"),
        serde_json::to_string(&json!({
            "profiles": {
                "snap": { "name": "", "type": "latest-snapshot", "lastVersionId": "latest-snapshot" },
                "pinned": { "name": "固定版本", "type": "custom", "lastVersionId": "1.20.1" }
            }
        }))
        .unwrap()
        .as_bytes(),
    );
    let petalfall = petalfall(tmp.path(), &server);

    let source = petalfall.scan_foreign_folder(&data).await.unwrap();
    let names: Vec<&str> = source.instances.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["固定版本"]);
    assert_eq!(source.broken.len(), 1);
    let broken = &source.broken[0];
    assert_eq!(broken.dir, data);
    assert_eq!(
        broken.profile,
        Some(ProfileLabel {
            id: "snap".into(),
            name: String::new(),
            kind: ProfileKind::LatestSnapshot,
        })
    );

    let source = ForeignInstanceRef::Official {
        data_dir: data.clone(),
        file: ProfilesFile::Standard,
        profile: "snap".into(),
    };
    assert!(
        petalfall
            .preview_foreign_import(&source, false)
            .await
            .is_err()
    );
}
