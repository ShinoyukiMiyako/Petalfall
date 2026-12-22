use super::*;

#[test]
fn default_config_has_expected_values() {
    let c = PetalfallConfig::default();
    assert_eq!(c.download_source, DownloadSourcePolicy::Auto);
    assert_eq!(c.version_list_source, DownloadSourcePolicy::Auto);
    assert_eq!(c.download_concurrency, 64);
    assert_eq!(c.memory.max_mb, 4096);
    assert!(c.memory.min_mb.is_none());
    assert!(c.memory.auto, "自动分配内存默认开");
    assert!(c.auto_download_java);
    assert_eq!(c.isolation_policy, IsolationPolicy::ModLoadersAndNonRelease);
    assert_eq!(c.after_launch, AfterLaunch::Minimize);
    assert!(c.check_updates);
    assert!(c.default_java.is_none(), "默认 Java 默认为自动选择");
    assert_eq!(c.default_resolution, None);
    assert!(!c.default_fullscreen);
    assert!(c.global_jvm_args.is_empty());
    assert!(c.global_env_vars.is_empty());
    assert!(!c.shared_screenshots);
    assert!(c.pinned_servers.is_empty());
    assert!(c.extra_game_directories.is_empty());
    assert!(!c.first_run_completed, "新配置必须进首次启动向导");
    assert!(c.skipped_update_version.is_none());
    assert!(c.notified_update_version.is_none());
    assert_eq!(c.language, None, "界面语言默认没选过，跟随系统");
    assert!(c.extra_java_paths.is_empty());
    assert!(!c.prefer_dedicated_gpu, "独显偏好默认关");
    assert!(c.skip_accessibility_onboarding, "默认跳过无障碍引导");
    assert!(
        !c.download_restricted_curseforge_files,
        "受限的 CurseForge 文件默认不自动下载"
    );
    assert!(
        !c.watch_downloads_for_curseforge_files,
        "自动识别下载文件夹中的 CurseForge 文件默认关"
    );
    assert!(c.follow_system_game_language, "游戏语言默认跟随系统语言");
    assert!(!c.limit_download_speed, "默认不限速");
    assert_eq!(c.download_speed_limit, 4 * 1024 * 1024);
    assert_eq!(c.download_speed_cap(), None);
    assert_eq!(
        (c.ui_shape.recent_cards, c.ui_shape.repair_banner),
        (0, false),
        "没记过形状时首帧不画最近游玩与修复横幅的占位"
    );
}

/// 没有限速两项的旧配置按不限速读入；开着限速时上限按存下的值，上限为 0 的手改配置按不限速。
#[tokio::test]
async fn speed_limit_reads_from_old_and_new_configs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(&path, br#"{"download_concurrency": 24}"#)
        .await
        .unwrap();
    let old = ConfigStore::at(&path).load().await.unwrap();
    assert!(!old.limit_download_speed);
    assert_eq!(old.download_speed_cap(), None);

    tokio::fs::write(
        &path,
        br#"{"limit_download_speed": true, "download_speed_limit": 524288}"#,
    )
    .await
    .unwrap();
    let limited = ConfigStore::at(&path).load().await.unwrap();
    assert_eq!(
        limited.download_speed_cap(),
        std::num::NonZeroU64::new(512 * 1024)
    );

    let zero = PetalfallConfig {
        limit_download_speed: true,
        download_speed_limit: 0,
        ..PetalfallConfig::default()
    };
    assert_eq!(zero.download_speed_cap(), None);
    let off = PetalfallConfig {
        download_speed_limit: 524_288,
        ..PetalfallConfig::default()
    };
    assert_eq!(off.download_speed_cap(), None, "关着时存下的上限不生效");
}

/// 没有手动 Java 与独显偏好两项的旧配置照常读入：两项取默认，其余字段原样保留；写过之后原样读回。
#[tokio::test]
async fn old_config_without_java_paths_and_gpu_preference_loads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"download_concurrency": 24, "default_java": "C:\\jdk-17\\bin\\java.exe", "check_updates": false, "language": "en-US"}"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let mut loaded = store.load().await.unwrap();
    assert!(loaded.extra_java_paths.is_empty());
    assert!(!loaded.prefer_dedicated_gpu);
    assert_eq!(loaded.download_concurrency, 24);
    assert_eq!(
        loaded.default_java.as_deref(),
        Some(Path::new(r"C:\jdk-17\bin\java.exe"))
    );
    assert!(!loaded.check_updates);
    assert_eq!(loaded.language, Some(UiLanguage::EnUs));

    loaded.extra_java_paths = vec![
        PathBuf::from(r"D:\Java\jdk-21\bin\java.exe"),
        PathBuf::from(r"E:\zulu8\bin\java.exe"),
    ];
    loaded.prefer_dedicated_gpu = true;
    store.save(&loaded).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(
        raw["extra_java_paths"],
        serde_json::json!([r"D:\Java\jdk-21\bin\java.exe", r"E:\zulu8\bin\java.exe"])
    );
    assert_eq!(raw["prefer_dedicated_gpu"], true);
    assert_eq!(store.load().await.unwrap(), loaded);
}

/// 没选过语言时生效的语言随系统显示语言变，配置里不留这一项；选过之后不再跟随，落盘写出所选的语言。
#[tokio::test]
async fn ui_language_follows_the_system_until_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let petalfall = Petalfall::for_test(
        PetalfallConfig::default(),
        dir.path().to_path_buf(),
        dir.path().to_path_buf(),
    );
    assert_eq!(petalfall.ui_language(), UiLanguage::ZhCn, "系统语言读不到");
    let petalfall = petalfall.with_system_language(|| Some("zh-Hant-TW".to_owned()));
    assert_eq!(petalfall.ui_language(), UiLanguage::ZhTw);
    let mut petalfall = petalfall.with_system_language(|| Some("ja-JP".to_owned()));
    assert_eq!(petalfall.ui_language(), UiLanguage::EnUs);
    petalfall.save_config().await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert!(!raw.as_object().unwrap().contains_key("language"));

    petalfall.set_language(UiLanguage::ZhCn);
    assert_eq!(petalfall.ui_language(), UiLanguage::ZhCn);
    petalfall.save_config().await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["language"], "zh-CN");
    let reloaded = ConfigStore::at(&path).load().await.unwrap();
    assert_eq!(reloaded.language, Some(UiLanguage::ZhCn));
}

/// 旧配置没有 language 时按没选过载入，写成 null 的同样算没选过；写过之后原样落盘、原样读回。
#[tokio::test]
async fn language_defaults_for_old_config_and_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"download_concurrency": 16, "after_launch": "keep"}"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let mut loaded = store.load().await.unwrap();
    assert_eq!(loaded.language, None);
    assert_eq!(loaded.download_concurrency, 16);

    tokio::fs::write(&path, br#"{"language": null, "check_updates": false}"#)
        .await
        .unwrap();
    let (null, recovery) = store.load_or_preserve().await.unwrap();
    assert_eq!((null.language, null.check_updates), (None, false));
    assert_eq!(recovery, None);

    loaded.language = Some(UiLanguage::EnUs);
    store.save(&loaded).await.unwrap();
    let raw: serde_json::Value =
        serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["language"], "en-US");
    assert_eq!(store.load().await.unwrap().language, Some(UiLanguage::EnUs));
}

/// 旧配置没有 new_instance_template 时按开着载入；写成 false 的读出 false，整份落盘再读回不变。
#[tokio::test]
async fn new_instance_template_defaults_on_and_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let store = ConfigStore::at(&path);

    tokio::fs::write(&path, br#"{"download_concurrency": 12}"#)
        .await
        .unwrap();
    let old = store.load().await.unwrap();
    assert!(old.new_instance_template);
    assert_eq!(old.download_concurrency, 12);

    tokio::fs::write(
        &path,
        br#"{"new_instance_template": false, "check_updates": false}"#,
    )
    .await
    .unwrap();
    let off = store.load().await.unwrap();
    assert!(!off.new_instance_template);
    assert!(!off.check_updates);

    let config = PetalfallConfig {
        new_instance_template: false,
        download_concurrency: 7,
        language: Some(UiLanguage::EnUs),
        ..PetalfallConfig::default()
    };
    store.save(&config).await.unwrap();
    let raw: serde_json::Value =
        serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["new_instance_template"], false);
    assert_eq!(store.load().await.unwrap(), config);
}

/// 旧配置没有 skip_accessibility_onboarding 时按开着载入；关掉后整份落盘再读回还是关着。
#[tokio::test]
async fn skip_accessibility_onboarding_defaults_on_and_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let store = ConfigStore::at(&path);

    tokio::fs::write(&path, br#"{"download_concurrency": 12}"#)
        .await
        .unwrap();
    let mut loaded = store.load().await.unwrap();
    assert!(loaded.skip_accessibility_onboarding);
    assert_eq!(loaded.download_concurrency, 12);

    loaded.skip_accessibility_onboarding = false;
    store.save(&loaded).await.unwrap();
    let raw: serde_json::Value =
        serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["skip_accessibility_onboarding"], false);
    assert_eq!(store.load().await.unwrap(), loaded);
}

/// 旧配置没有 download_restricted_curseforge_files 时按关着载入；打开后整份落盘，文件顶层写着这个键，
/// 再读回还是开着，且由字段认领、不落进不认识的设置里。
#[tokio::test]
async fn download_restricted_curseforge_files_defaults_off_and_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let store = ConfigStore::at(&path);

    tokio::fs::write(
        &path,
        br#"{"download_concurrency": 12, "auto_download_java": false}"#,
    )
    .await
    .unwrap();
    let mut loaded = store.load().await.unwrap();
    assert!(!loaded.download_restricted_curseforge_files);
    assert_eq!(loaded.download_concurrency, 12);
    assert!(!loaded.auto_download_java);

    loaded.download_restricted_curseforge_files = true;
    store.save(&loaded).await.unwrap();
    let raw: serde_json::Value =
        serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["download_restricted_curseforge_files"], true);
    assert_eq!(raw["download_concurrency"], 12);

    let reloaded = store.load().await.unwrap();
    assert!(reloaded.download_restricted_curseforge_files);
    assert!(
        reloaded.unrecognized.is_empty(),
        "这个键由字段认领，不该当作不认识的设置：{:?}",
        reloaded.unrecognized
    );
    assert_eq!(reloaded, loaded);

    tokio::fs::write(&path, br#"{"download_restricted_curseforge_files": false}"#)
        .await
        .unwrap();
    assert!(
        !store
            .load()
            .await
            .unwrap()
            .download_restricted_curseforge_files
    );
}

/// 旧配置没有 follow_system_game_language 时按开着载入；关掉后整份落盘，文件顶层写着这个键，再读回还是关着，
/// 且由字段认领、不落进不认识的设置里。
#[tokio::test]
async fn follow_system_game_language_defaults_on_and_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let store = ConfigStore::at(&path);

    tokio::fs::write(&path, br#"{"download_concurrency": 12}"#)
        .await
        .unwrap();
    let mut loaded = store.load().await.unwrap();
    assert!(loaded.follow_system_game_language);
    assert_eq!(loaded.download_concurrency, 12);

    loaded.follow_system_game_language = false;
    store.save(&loaded).await.unwrap();
    let raw: serde_json::Value =
        serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["follow_system_game_language"], false);
    assert_eq!(raw["download_concurrency"], 12);

    let reloaded = store.load().await.unwrap();
    assert!(!reloaded.follow_system_game_language);
    assert!(
        reloaded.unrecognized.is_empty(),
        "这个键由字段认领，不该当作不认识的设置：{:?}",
        reloaded.unrecognized
    );
    assert_eq!(reloaded, loaded);

    tokio::fs::write(&path, br#"{"follow_system_game_language": true}"#)
        .await
        .unwrap();
    assert!(store.load().await.unwrap().follow_system_game_language);
}

/// 旧配置没有 world_backup 时按默认值载入：自动备份开、每个存档 5 份、总量 20 GB。
#[tokio::test]
async fn world_backup_defaults_for_old_config() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"download_concurrency": 16, "language": "en-US"}"#,
    )
    .await
    .unwrap();
    let loaded = ConfigStore::at(&path).load().await.unwrap();
    assert_eq!(
        loaded.world_backup,
        WorldBackupSettings {
            auto: true,
            keep_per_world: 5,
            max_total_gb: 20,
        }
    );
    assert_eq!(loaded.download_concurrency, 16);
    assert_eq!(loaded.language, Some(UiLanguage::EnUs));
}

/// world_backup 只写了一部分时，缺的那几项取默认值；写过之后原样落盘、原样读回。
#[tokio::test]
async fn partial_world_backup_fills_defaults_and_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(&path, br#"{"world_backup": {"keep_per_world": 1}}"#)
        .await
        .unwrap();
    let store = ConfigStore::at(&path);
    let mut loaded = store.load().await.unwrap();
    assert_eq!(
        loaded.world_backup,
        WorldBackupSettings {
            auto: true,
            keep_per_world: 1,
            max_total_gb: 20,
        }
    );

    tokio::fs::write(&path, br#"{"world_backup": {"auto": false}}"#)
        .await
        .unwrap();
    let off = store.load().await.unwrap().world_backup;
    assert_eq!(
        (off.auto, off.keep_per_world, off.max_total_gb),
        (false, 5, 20)
    );

    loaded.world_backup = WorldBackupSettings {
        auto: false,
        keep_per_world: 50,
        max_total_gb: 1000,
    };
    store.save(&loaded).await.unwrap();
    let raw: serde_json::Value =
        serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(
        raw["world_backup"],
        serde_json::json!({ "auto": false, "keep_per_world": 50, "max_total_gb": 1000 })
    );
    assert_eq!(store.load().await.unwrap(), loaded);
}

/// 不认识的语言（新版本才有的译文）不让整份配置失败：语言退回没选过、跟随系统，其余照常。
/// 命令行与桌面应用走同一条解析，`load` 也一样宽容。
#[tokio::test]
async fn unknown_language_falls_back_without_failing_load() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"language": "fr-FR", "download_concurrency": 24, "check_updates": false}"#,
    )
    .await
    .unwrap();
    let loaded = ConfigStore::at(&path).load().await.unwrap();
    assert_eq!(loaded.language, None);
    assert_eq!(loaded.download_concurrency, 24);
    assert!(!loaded.check_updates);
}

/// 出参枚举的序列化名就是 IPC 与 config.json 里的写法，改名即破坏已有配置。
#[test]
fn after_launch_serializes_snake_case() {
    for (value, name) in [
        (AfterLaunch::Keep, "keep"),
        (AfterLaunch::Minimize, "minimize"),
        (AfterLaunch::Close, "close"),
    ] {
        assert_eq!(serde_json::to_value(value).unwrap(), name);
        let parsed: AfterLaunch = serde_json::from_value(serde_json::json!(name)).unwrap();
        assert_eq!(parsed, value);
    }
    assert!(serde_json::from_value::<AfterLaunch>(serde_json::json!("hide")).is_err());
}

#[tokio::test]
async fn system_settings_roundtrip_through_store() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let config = PetalfallConfig {
        memory: MemorySettings {
            max_mb: 6144,
            min_mb: None,
            auto: false,
        },
        after_launch: AfterLaunch::Close,
        check_updates: false,
        default_java: Some(PathBuf::from("C:/Java/jdk-21/bin/java.exe")),
        pinned_servers: vec![
            PinnedServer {
                name: "Hypixel".to_owned(),
                address: "mc.hypixel.net".to_owned(),
                instance: None,
            },
            PinnedServer {
                name: "家".to_owned(),
                address: "10.0.0.2:25570".to_owned(),
                instance: Some("生存 1.21.1".to_owned()),
            },
        ],
        extra_game_directories: vec![NamedDirectory {
            name: "PCL2".to_owned(),
            path: PathBuf::from("D:/PCL2/.minecraft"),
        }],
        parked_directories: vec![ParkedDirectory {
            path: PathBuf::from("D:/别处/.minecraft"),
            sidebar_pins: vec!["生存".to_owned()],
            selected_version: Some("生存".to_owned()),
        }],
        first_run_completed: true,
        skipped_update_version: Some("0.2.0".to_owned()),
        notified_update_version: Some("0.2.1".to_owned()),
        ..PetalfallConfig::default()
    };
    ConfigStore::at(&path).save(&config).await.unwrap();
    let reloaded = ConfigStore::at(&path).load().await.unwrap();
    assert_eq!(reloaded, config);
}

/// 旧配置里固定的服务器只有 name 与 address：照常读出、没有记住实例；原样写回时也不多出 instance 键，
/// 降级回旧版本读到的仍是它认识的形状。
#[tokio::test]
async fn pinned_servers_without_instance_load_and_resave_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        r#"{"pinned_servers": [{"name": "Hypixel", "address": "mc.hypixel.net"}, {"name": "家", "address": "10.0.0.2:25570"}]}"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let loaded = store.load().await.unwrap();
    assert_eq!(
        loaded.pinned_servers,
        vec![
            PinnedServer {
                name: "Hypixel".to_owned(),
                address: "mc.hypixel.net".to_owned(),
                instance: None,
            },
            PinnedServer {
                name: "家".to_owned(),
                address: "10.0.0.2:25570".to_owned(),
                instance: None,
            },
        ]
    );

    store.save(&loaded).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(
        raw["pinned_servers"],
        serde_json::json!([
            {"name": "Hypixel", "address": "mc.hypixel.net"},
            {"name": "家", "address": "10.0.0.2:25570"}
        ])
    );

    // 记住了实例的那条写出 instance，读回来一致。
    let mut bound = loaded;
    bound.pinned_servers[1].instance = Some("生存".to_owned());
    store.save(&bound).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["pinned_servers"][1]["instance"], "生存");
    assert!(raw["pinned_servers"][0].get("instance").is_none());
    assert_eq!(store.load().await.unwrap(), bound);
}

/// 固定服务器这一层只认自己的字段、不拒绝别的键：版本之间互相降级时，整份配置不能因为条目多了一个键就读不出来。
/// 这一层的未知键不进顶层的保留区，写回时丢掉，代价只是「加入」再问一次用哪个实例。
#[tokio::test]
async fn pinned_server_with_a_key_from_another_version_still_loads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        r#"{"pinned_servers": [{"name": "家", "address": "10.0.0.2:25570", "instance": "生存", "favorite": true}], "download_concurrency": 8}"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let loaded = store.load().await.unwrap();
    assert_eq!(
        loaded.pinned_servers,
        vec![PinnedServer {
            name: "家".to_owned(),
            address: "10.0.0.2:25570".to_owned(),
            instance: Some("生存".to_owned()),
        }]
    );
    assert_eq!(loaded.download_concurrency, 8);

    store.save(&loaded).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(
        raw["pinned_servers"],
        serde_json::json!([{"name": "家", "address": "10.0.0.2:25570", "instance": "生存"}])
    );
}

/// 三档的兜底顺序：只有尽量官方把官方放前面，自动测不出来时与尽量镜像同为镜像在前。
#[test]
fn fallback_order_of_each_policy() {
    assert_eq!(
        DownloadSourcePolicy::OfficialFirst.mirror_order(),
        vec![MirrorSource::Official, MirrorSource::BmclApi]
    );
    assert_eq!(
        DownloadSourcePolicy::MirrorFirst.mirror_order(),
        vec![MirrorSource::BmclApi, MirrorSource::Official]
    );
    assert_eq!(
        DownloadSourcePolicy::Auto.mirror_order(),
        vec![MirrorSource::BmclApi, MirrorSource::Official]
    );
}

#[tokio::test]
async fn store_roundtrips_config_and_missing_yields_default() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let store = ConfigStore::at(&path);

    // 文件不存在 -> 全默认。
    let loaded = store.load().await.unwrap();
    assert_eq!(loaded, PetalfallConfig::default());

    // 改几个字段后落盘再读回，应完全一致。
    let config = PetalfallConfig {
        download_source: DownloadSourcePolicy::MirrorFirst,
        download_concurrency: 32,
        memory: MemorySettings {
            max_mb: 8192,
            min_mb: Some(1024),
            auto: false,
        },
        msa_client_id: Some("client-abc".to_owned()),
        ..PetalfallConfig::default()
    };
    store.save(&config).await.unwrap();

    let reloaded = ConfigStore::at(&path).load().await.unwrap();
    assert_eq!(reloaded, config);
}

#[tokio::test]
async fn partial_config_fills_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    // 只写一个字段，其余应取默认（serde(default)）。
    tokio::fs::write(&path, br#"{"download_concurrency": 8}"#)
        .await
        .unwrap();
    let loaded = ConfigStore::at(&path).load().await.unwrap();
    assert_eq!(loaded.download_concurrency, 8);
    assert_eq!(loaded.download_source, DownloadSourcePolicy::Auto);
    assert_eq!(loaded.memory.max_mb, 4096);
}

#[tokio::test]
async fn appearance_roundtrips_through_store_and_defaults_when_absent() {
    use crate::appearance::{AccentColor, AppearanceMode};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    // 旧配置没有 appearance 段：载入后应为日樱、樱粉、花瓣开、全景关、不减少动画。
    tokio::fs::write(&path, br#"{"download_concurrency": 16}"#)
        .await
        .unwrap();
    let loaded = ConfigStore::at(&path).load().await.unwrap();
    assert_eq!(loaded.appearance, Appearance::default());

    let config = PetalfallConfig {
        appearance: Appearance {
            mode: AppearanceMode::Night,
            accent: AccentColor::Amethyst,
            petals: false,
            panorama: true,
            reduce_motion: true,
            cover_background: crate::appearance::CoverStyle::Art,
            performance_mode: true,
            ui_scale: crate::appearance::UiScale::P125,
            log_wrap: true,
        },
        ..PetalfallConfig::default()
    };
    ConfigStore::at(&path).save(&config).await.unwrap();
    let reloaded = ConfigStore::at(&path).load().await.unwrap();
    assert_eq!(reloaded.appearance, config.appearance);
}

/// 嵌套的外观段里只有强调色不认识：只退回强调色，同段的明暗与花瓣照常读入。
#[tokio::test]
async fn unknown_appearance_value_resets_only_that_field() {
    use crate::appearance::{AccentColor, AppearanceMode};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"appearance": {"accent": "pink", "mode": "night", "petals": false}}"#,
    )
    .await
    .unwrap();
    let loaded = ConfigStore::at(&path).load().await.unwrap();
    assert_eq!(loaded.appearance.accent, AccentColor::Sakura);
    assert_eq!(loaded.appearance.mode, AppearanceMode::Night);
    assert!(!loaded.appearance.petals);
}

/// 整份重置的处置，取出留存路径与错误；不是整份重置即失败。
fn whole_reset(recovery: Option<ConfigRecovery>) -> (PathBuf, String) {
    match recovery {
        Some(ConfigRecovery::Reset { preserved, error }) => (preserved, error),
        other => panic!("应整份重置并留存坏文件，实际：{other:?}"),
    }
}

/// 字段级退回的处置，取出退回的 (字段, 原值)；不是字段级退回即失败。
fn field_resets(recovery: Option<ConfigRecovery>) -> Vec<(&'static str, String)> {
    match recovery {
        Some(ConfigRecovery::FieldsReset(resets)) => resets
            .into_iter()
            .map(|reset| (reset.field, reset.value))
            .collect(),
        other => panic!("应只退回个别字段，实际：{other:?}"),
    }
}

/// 目录里除 config.json 外是否多出了文件（留存的坏文件、原子写入的临时文件）。
async fn other_files(dir: &Path) -> Vec<String> {
    let mut entries = tokio::fs::read_dir(dir).await.unwrap();
    let mut names = Vec::new();
    while let Some(entry) = entries.next_entry().await.unwrap() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != "config.json" {
            names.push(name);
        }
    }
    names
}

/// 损坏的配置（这里是类型对不上）改名留存、按默认继续；连坏两次各留一份，互不覆盖。
#[tokio::test]
async fn broken_config_is_preserved_and_defaults_are_used() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let store = ConfigStore::at(&path);

    let broken = br#"{"after_launch": "keep", "download_concurrency": "eight"}"#;
    tokio::fs::write(&path, broken).await.unwrap();
    let (config, recovery) = store.load_or_preserve().await.unwrap();
    assert_eq!(config, PetalfallConfig::default());
    let (preserved, error) = whole_reset(recovery);
    assert!(!path.exists(), "坏文件已挪走，下次保存不会覆盖它");
    assert_eq!(tokio::fs::read(&preserved).await.unwrap(), broken);
    let name = preserved
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let stamp = name.strip_prefix("config.json.broken-").expect(&name);
    assert_eq!(stamp.len(), "20261031-143025".len(), "{name}");
    assert!(error.contains("eight"), "{error}");
    assert!(error.contains("line 1"), "{error}");

    tokio::fs::write(&path, b"{ broken again").await.unwrap();
    let (_, second) = store.load_or_preserve().await.unwrap();
    let (second, _) = whole_reset(second);
    assert_ne!(second, preserved);
    assert_eq!(tokio::fs::read(&second).await.unwrap(), b"{ broken again");
    assert_eq!(tokio::fs::read(&preserved).await.unwrap(), broken);
}

#[tokio::test]
async fn readable_or_missing_config_needs_no_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let store = ConfigStore::at(&path);
    assert_eq!(
        store.load_or_preserve().await.unwrap(),
        (PetalfallConfig::default(), None)
    );
    tokio::fs::write(&path, br#"{"download_concurrency": 8}"#)
        .await
        .unwrap();
    let (config, recovery) = store.load_or_preserve().await.unwrap();
    assert_eq!(config.download_concurrency, 8);
    assert_eq!(recovery, None);
    assert!(path.exists());
}

/// 降级后遇到新版本写入的语言：只把语言退回默认并报出原值，其余设置照常读入，文件一个字节都不动，
/// 也不留存坏文件。
#[tokio::test]
async fn unknown_enum_value_resets_only_that_field_and_keeps_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let original = r#"{
            "language": "fr-FR",
            "download_concurrency": 16,
            "after_launch": "keep",
            "sidebar_pins": ["1.21.1-Fabric", "生存"],
            "first_run_completed": true
        }"#
    .as_bytes();
    tokio::fs::write(&path, original).await.unwrap();
    let (config, recovery) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
    assert_eq!(
        field_resets(recovery),
        vec![("language", "fr-FR".to_owned())]
    );
    assert_eq!(config.language, None);
    assert_eq!(config.download_concurrency, 16);
    assert_eq!(config.after_launch, AfterLaunch::Keep);
    assert_eq!(config.sidebar_pins, vec!["1.21.1-Fabric", "生存"]);
    assert!(config.first_run_completed, "首次启动向导不该重新出现");
    assert_eq!(tokio::fs::read(&path).await.unwrap(), original);
    assert_eq!(other_files(dir.path()).await, Vec::<String>::new());
}

/// 几个字段同时不认识（含嵌套的外观段、空串、只差大小写）：按登记顺序逐项报出原值，
/// 认识的取值（含与默认不同的）一项不丢。
#[tokio::test]
async fn several_unknown_enum_values_are_each_reset_and_reported() {
    use crate::appearance::{AccentColor, AppearanceMode};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{
                "after_launch": "",
                "download_source": "mirror_first",
                "version_list_source": "nearest",
                "isolation_policy": "ALL",
                "appearance": {"mode": "dusk", "accent": "amethyst", "reduce_motion": true},
                "language": "en-US",
                "memory": {"max_mb": 6144, "min_mb": 1024, "auto": false}
            }"#,
    )
    .await
    .unwrap();
    let (config, recovery) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
    assert_eq!(
        field_resets(recovery),
        vec![
            ("version_list_source", "nearest".to_owned()),
            ("isolation_policy", "ALL".to_owned()),
            ("appearance.mode", "dusk".to_owned()),
            ("after_launch", String::new()),
        ]
    );
    let defaults = PetalfallConfig::default();
    assert_eq!(config.version_list_source, defaults.version_list_source);
    assert_eq!(config.isolation_policy, defaults.isolation_policy);
    assert_eq!(config.appearance.mode, AppearanceMode::Day);
    assert_eq!(config.after_launch, defaults.after_launch);
    assert_eq!(config.download_source, DownloadSourcePolicy::MirrorFirst);
    assert_eq!(config.appearance.accent, AccentColor::Amethyst);
    assert!(config.appearance.reduce_motion);
    assert_eq!(config.language, Some(UiLanguage::EnUs));
    assert_eq!(
        config.memory,
        MemorySettings {
            max_mb: 6144,
            min_mb: Some(1024),
            auto: false,
        }
    );
}

/// 每个登记的枚举字段都退得回去：全部写成不认识的值，逐项报出、全部回到默认，别的设置照常。
#[tokio::test]
async fn every_registered_enum_field_tolerates_unknown_value() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let mut tree =
        serde_json::json!({"download_concurrency": 128, "appearance": {"petals": false}});
    for field in ENUM_FIELDS {
        let pointer = format!("/{}", field.path.replace('.', "/"));
        let (parent, leaf) = pointer.rsplit_once('/').unwrap();
        tree.pointer_mut(parent)
            .and_then(Value::as_object_mut)
            .unwrap()
            .insert(leaf.to_owned(), Value::String(format!("future-{leaf}")));
    }
    tokio::fs::write(&path, serde_json::to_vec(&tree).unwrap())
        .await
        .unwrap();
    let (config, recovery) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
    let expected: Vec<_> = ENUM_FIELDS
        .iter()
        .map(|field| {
            let leaf = field.path.rsplit('.').next().unwrap();
            (field.path, format!("future-{leaf}"))
        })
        .collect();
    assert_eq!(field_resets(recovery), expected);
    let mut want = PetalfallConfig {
        download_concurrency: 128,
        ..PetalfallConfig::default()
    };
    want.appearance.petals = false;
    let settings = PetalfallConfig {
        carried_over: CarriedOver::default(),
        ..config.clone()
    };
    assert_eq!(settings, want);

    // 什么都没改就落盘：每一项都写回原值。
    ConfigStore::at(&path).save(&config).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    for field in ENUM_FIELDS {
        let leaf = field.path.rsplit('.').next().unwrap();
        let pointer = format!("/{}", field.path.replace('.', "/"));
        assert_eq!(
            raw.pointer(&pointer),
            Some(&Value::String(format!("future-{leaf}"))),
            "{}",
            field.path
        );
    }
    assert_eq!(raw["download_concurrency"], 128);
}

/// 枚举字段登记表要覆盖默认配置里每一个字符串取值（默认配置的字符串叶子只有枚举），反过来表里也没有
/// 不存在的字段。新增枚举字段忘了登记，这里先失败。界面语言没选过时不写出，这里填上一个才看得见它。
#[test]
fn enum_field_table_matches_string_leaves_of_default_config() {
    fn string_leaves(node: &Value, prefix: &str, out: &mut Vec<String>) {
        match node {
            Value::Object(map) => {
                for (key, child) in map {
                    let path = if prefix.is_empty() {
                        key.clone()
                    } else {
                        format!("{prefix}.{key}")
                    };
                    string_leaves(child, &path, out);
                }
            }
            Value::String(_) => out.push(prefix.to_owned()),
            _ => {}
        }
    }
    let mut leaves = Vec::new();
    let config = PetalfallConfig {
        language: Some(UiLanguage::default()),
        ..PetalfallConfig::default()
    };
    string_leaves(&serde_json::to_value(config).unwrap(), "", &mut leaves);
    leaves.sort();
    let mut registered: Vec<String> = ENUM_FIELDS.iter().map(|f| f.path.to_owned()).collect();
    registered.sort();
    assert_eq!(registered, leaves);
}

/// 合法取值（每个字段的每一个变体）都判为认识，不会被误退回；判定区分大小写。
#[test]
fn every_variant_of_registered_enums_is_known() {
    const SOURCES: &[&str] = &["auto", "official_first", "mirror_first"];
    let variants: &[(&str, &[&str])] = &[
        ("download_source", SOURCES),
        ("version_list_source", SOURCES),
        (
            "isolation_policy",
            &[
                "disabled",
                "mod_loaders_only",
                "non_release_only",
                "mod_loaders_and_non_release",
                "all",
            ],
        ),
        ("appearance.mode", &["day", "night", "system"]),
        ("appearance.accent", &["sakura", "amethyst", "moss"]),
        ("appearance.cover_background", &["art", "texture"]),
        ("appearance.ui_scale", &["100", "110", "125", "150"]),
        ("after_launch", &["keep", "minimize", "close"]),
        ("language", &["zh-CN", "en-US", "zh-TW"]),
        ("proxy_mode", &["system", "none", "http", "socks5"]),
    ];
    assert_eq!(variants.len(), ENUM_FIELDS.len());
    for (field, (path, names)) in ENUM_FIELDS.iter().zip(variants) {
        assert_eq!(field.path, *path);
        for name in *names {
            assert!((field.known)(name), "{path} 应认识 {name}");
            // 纯数字的取值没有大小写之分，大写后仍是它自己。
            if name.chars().any(char::is_alphabetic) {
                assert!(
                    !(field.known)(&name.to_uppercase()),
                    "{path} 不该认 {name} 的大写"
                );
            }
        }
        assert!(!(field.known)(""), "{path}");
    }
}

/// 改了别的设置整份落盘时，退回默认、没人动过的那项写回文件里的原值，而不是内存里暂用的默认值；
/// 下次载入仍按默认值启动、仍报出原值。改的那项照常写入。
#[tokio::test]
async fn unchanged_fallback_writes_back_the_original_value() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(&path, br#"{"language": "fr-FR", "check_updates": false}"#)
        .await
        .unwrap();
    let store = ConfigStore::at(&path);
    let (mut config, _) = store.load_or_preserve().await.unwrap();
    assert_eq!(config.language, None);
    config.download_concurrency = 32;
    store.save(&config).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["language"], "fr-FR");
    assert_eq!(raw["check_updates"], false);
    assert_eq!(raw["download_concurrency"], 32);
    let (reloaded, recovery) = store.load_or_preserve().await.unwrap();
    assert_eq!(
        field_resets(recovery),
        vec![("language", "fr-FR".to_owned())]
    );
    assert_eq!(reloaded, config);
}

/// 门面上的后台写入（自动检查更新记下已提示的版本）同样不把暂用的默认值写进文件：连写两次，
/// 文件里的语言与外观段里的强调色仍是原值，同段认识的明暗照常保留。
#[tokio::test]
async fn background_saves_keep_unknown_enum_values_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"language": "fr-FR", "appearance": {"accent": "petalfall", "mode": "night"}}"#,
    )
    .await
    .unwrap();
    let (config, _) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
    let mut petalfall =
        Petalfall::for_test(config, dir.path().to_path_buf(), dir.path().to_path_buf());
    for version in ["0.3.0", "0.3.1"] {
        petalfall.set_notified_update_version(Some(version.to_owned()));
        petalfall.save_config().await.unwrap();
        let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
        assert_eq!(raw["notified_update_version"], version);
        assert_eq!(raw["language"], "fr-FR");
        assert_eq!(raw["appearance"]["accent"], "petalfall");
        assert_eq!(raw["appearance"]["mode"], "night");
    }
    assert_eq!(petalfall.config().language, None);
    let (reloaded, recovery) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
    assert_eq!(
        field_resets(recovery),
        vec![
            ("appearance.accent", "petalfall".to_owned()),
            ("language", "fr-FR".to_owned()),
        ]
    );
    assert_eq!(reloaded.notified_update_version.as_deref(), Some("0.3.1"));
}

/// 用户改了退回的那项就按新值写，之后再改回默认也按默认写，原值不再回来；同段别的退回项不受影响。
#[tokio::test]
async fn user_change_replaces_unknown_enum_value() {
    use crate::appearance::{AccentColor, AppearanceMode, AppearancePatch};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"language": "fr-FR", "appearance": {"mode": "dusk", "accent": "petalfall"}}"#,
    )
    .await
    .unwrap();
    let (config, _) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
    let mut petalfall =
        Petalfall::for_test(config, dir.path().to_path_buf(), dir.path().to_path_buf());
    let raw = || async {
        serde_json::from_slice::<Value>(&tokio::fs::read(&path).await.unwrap()).unwrap()
    };

    petalfall.set_language(UiLanguage::EnUs);
    petalfall.save_config().await.unwrap();
    assert_eq!(raw().await["language"], "en-US");
    petalfall.set_language(UiLanguage::ZhCn);
    petalfall.save_config().await.unwrap();
    assert_eq!(raw().await["language"], "zh-CN");

    petalfall.set_appearance(AppearancePatch {
        accent: Some(AccentColor::Moss),
        ..AppearancePatch::default()
    });
    petalfall.save_config().await.unwrap();
    let written = raw().await;
    assert_eq!(written["appearance"]["accent"], "moss");
    assert_eq!(written["appearance"]["mode"], "dusk");

    petalfall.set_appearance(AppearancePatch {
        mode: Some(AppearanceMode::Night),
        ..AppearancePatch::default()
    });
    petalfall.save_config().await.unwrap();
    assert_eq!(raw().await["appearance"]["mode"], "night");
    petalfall.set_appearance(AppearancePatch {
        mode: Some(AppearanceMode::Day),
        ..AppearancePatch::default()
    });
    petalfall.save_config().await.unwrap();
    let written = raw().await;
    assert_eq!(written["appearance"]["mode"], "day");
    assert_eq!(written["language"], "zh-CN");
    assert_eq!(
        ConfigStore::at(&path).load_or_preserve().await.unwrap().1,
        None
    );
}

/// 合法取值照旧：后台写入按内存里的值写，改成默认值也写默认值，载入不报任何处置。
#[tokio::test]
async fn known_enum_values_are_written_as_in_memory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"language": "en-US", "after_launch": "keep", "appearance": {"mode": "night"}}"#,
    )
    .await
    .unwrap();
    let (config, recovery) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
    assert_eq!(recovery, None);
    let mut petalfall =
        Petalfall::for_test(config, dir.path().to_path_buf(), dir.path().to_path_buf());
    petalfall.set_notified_update_version(Some("0.3.0".to_owned()));
    petalfall.save_config().await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["language"], "en-US");
    assert_eq!(raw["after_launch"], "keep");
    assert_eq!(raw["appearance"]["mode"], "night");

    petalfall.set_language(UiLanguage::ZhCn);
    petalfall.set_after_launch(AfterLaunch::Minimize);
    petalfall.save_config().await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["language"], "zh-CN");
    assert_eq!(raw["after_launch"], "minimize");
    assert_eq!(
        ConfigStore::at(&path).load_or_preserve().await.unwrap(),
        (petalfall.config().clone(), None)
    );
}

/// 降级之后读到新版本才有的设置：照常读入、不算任何处置；改一项设置整份落盘时，那几项原样写回，
/// 升回去还在。不认识的设置不会顶替认识的同名字段。
#[tokio::test]
async fn unrecognized_settings_survive_a_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{
                "download_concurrency": 16,
                "proxy": {"mode": "socks5", "host": "127.0.0.1", "port": 1080},
                "telemetry_opt_in": false,
                "recent_searches": ["sodium", ""],
                "appearance": {"accent": "moss"}
            }"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let (mut config, recovery) = store.load_or_preserve().await.unwrap();
    assert_eq!(recovery, None);
    assert_eq!(config.download_concurrency, 16);
    assert_eq!(
        config.appearance.accent,
        crate::appearance::AccentColor::Moss
    );
    assert_eq!(
        config.unrecognized.keys().collect::<Vec<_>>(),
        vec!["proxy", "recent_searches", "telemetry_opt_in"]
    );

    config.download_concurrency = 32;
    store.save(&config).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["download_concurrency"], 32);
    assert_eq!(
        raw["proxy"],
        serde_json::json!({"mode": "socks5", "host": "127.0.0.1", "port": 1080})
    );
    assert_eq!(raw["telemetry_opt_in"], false);
    assert_eq!(raw["recent_searches"], serde_json::json!(["sodium", ""]));
    assert_eq!(raw["appearance"]["accent"], "moss");
    assert_eq!(store.load().await.unwrap(), config);
}

/// 降级之后读到外观、内存段里新版本才有的键：照常读入、不算任何处置。改一项别的设置整份落盘时，
/// 这些键与值原样写回；之后改同段里认识的键，认识的键按新值写，不认识的照旧留着。
#[tokio::test]
async fn unrecognized_nested_keys_survive_saves() {
    use crate::appearance::{AccentColor, AppearanceMode};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{
                "download_concurrency": 16,
                "appearance": {
                    "accent": "moss",
                    "glow": {"strength": 0.5, "tint": null},
                    "petal_density": 0,
                    "": ""
                },
                "memory": {"max_mb": 6144, "auto": false, "gc": "zgc", "reserve_mb": [512, 1024]}
            }"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let (mut config, recovery) = store.load_or_preserve().await.unwrap();
    assert_eq!(recovery, None);
    assert_eq!(config.appearance.accent, AccentColor::Moss);
    assert_eq!(
        config.memory,
        MemorySettings {
            max_mb: 6144,
            min_mb: None,
            auto: false,
        }
    );
    let glow = serde_json::json!({"strength": 0.5, "tint": null});

    config.download_concurrency = 32;
    store.save(&config).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["download_concurrency"], 32);
    assert_eq!(
        raw["appearance"],
        serde_json::json!({
            "mode": "day",
            "accent": "moss",
            "petals": true,
            "panorama": false,
            "cover_background": "texture",
            "reduce_motion": false,
            "performance_mode": false,
            "ui_scale": "100",
            "log_wrap": false,
            "glow": glow,
            "petal_density": 0,
            "": ""
        })
    );
    assert_eq!(
        raw["memory"],
        serde_json::json!({
            "max_mb": 6144,
            "min_mb": null,
            "auto": false,
            "gc": "zgc",
            "reserve_mb": [512, 1024]
        })
    );

    let mut config = store.load().await.unwrap();
    config.appearance.mode = AppearanceMode::Night;
    config.appearance.accent = AccentColor::Sakura;
    config.memory = MemorySettings {
        max_mb: 1024,
        min_mb: Some(512),
        auto: true,
    };
    store.save(&config).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["appearance"]["mode"], "night");
    assert_eq!(raw["appearance"]["accent"], "sakura");
    assert_eq!(raw["appearance"]["glow"], glow);
    assert_eq!(raw["appearance"]["petal_density"], 0);
    assert_eq!(raw["appearance"][""], "");
    assert_eq!(
        raw["memory"],
        serde_json::json!({
            "max_mb": 1024,
            "min_mb": 512,
            "auto": true,
            "gc": "zgc",
            "reserve_mb": [512, 1024]
        })
    );
    assert_eq!(store.load().await.unwrap(), config);
}

/// 存档备份段同样保留不认识的键：读入不算处置，出参里没有它们；设置页提交时整份替换这一段，
/// 认识的键按新值写，不认识的照旧写回。
#[tokio::test]
async fn unrecognized_world_backup_keys_survive_saves() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"world_backup": {"keep_per_world": 3, "schedule": {"every_hours": 6}, "target": ""}}"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let (mut config, recovery) = store.load_or_preserve().await.unwrap();
    assert_eq!(recovery, None);
    assert_eq!(
        config.world_backup,
        WorldBackupSettings {
            auto: true,
            keep_per_world: 3,
            max_total_gb: 20,
        }
    );
    assert_eq!(
        serde_json::to_value(config.world_backup).unwrap(),
        serde_json::json!({"auto": true, "keep_per_world": 3, "max_total_gb": 20})
    );

    config.check_updates = false;
    store.save(&config).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["check_updates"], false);
    assert_eq!(
        raw["world_backup"],
        serde_json::json!({
            "auto": true,
            "keep_per_world": 3,
            "max_total_gb": 20,
            "schedule": {"every_hours": 6},
            "target": ""
        })
    );

    let mut config = store.load().await.unwrap();
    config.world_backup = WorldBackupSettings {
        auto: false,
        keep_per_world: 0,
        max_total_gb: 1,
    };
    store.save(&config).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(
        raw["world_backup"],
        serde_json::json!({
            "auto": false,
            "keep_per_world": 0,
            "max_total_gb": 1,
            "schedule": {"every_hours": 6},
            "target": ""
        })
    );
    assert_eq!(store.load().await.unwrap(), config);
}

/// 嵌套段里不认识的键只在落盘时带上：外观的读取值与补丁合并结果、内存设置的值里都没有它们（这些值原样
/// 进 IPC 出参）。设置页提交内存时整份替换内存设置，也不会把它们冲掉。
#[tokio::test]
async fn unrecognized_nested_keys_stay_out_of_section_values() {
    use crate::appearance::AppearancePatch;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{
                "appearance": {"mode": "night", "glow": true},
                "memory": {"max_mb": 6144, "gc": "zgc"}
            }"#,
    )
    .await
    .unwrap();
    let config = ConfigStore::at(&path).load().await.unwrap();
    let mut petalfall =
        Petalfall::for_test(config, dir.path().to_path_buf(), dir.path().to_path_buf());
    let appearance_keys = [
        "accent",
        "cover_background",
        "log_wrap",
        "mode",
        "panorama",
        "performance_mode",
        "petals",
        "reduce_motion",
        "ui_scale",
    ];
    let keys =
        |value: Value| -> Vec<String> { value.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(
        keys(serde_json::to_value(petalfall.appearance()).unwrap()),
        appearance_keys
    );
    let merged = petalfall.set_appearance(AppearancePatch {
        petals: Some(false),
        ..AppearancePatch::default()
    });
    assert_eq!(keys(serde_json::to_value(merged).unwrap()), appearance_keys);
    assert_eq!(
        keys(serde_json::to_value(petalfall.config().memory).unwrap()),
        ["auto", "max_mb", "min_mb"]
    );

    petalfall.set_memory(MemorySettings {
        max_mb: 2048,
        min_mb: Some(512),
        auto: true,
    });
    assert_eq!(
        keys(serde_json::to_value(petalfall.config().memory).unwrap()),
        ["auto", "max_mb", "min_mb"]
    );
    petalfall.save_config().await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["appearance"]["mode"], "night");
    assert_eq!(raw["appearance"]["petals"], false);
    assert_eq!(raw["appearance"]["glow"], true);
    assert_eq!(
        raw["memory"],
        serde_json::json!({"max_mb": 2048, "min_mb": 512, "auto": true, "gc": "zgc"})
    );
}

/// 段是空对象或整段缺省时没有要带的键：写回的就是全默认的段，不多出任何东西。
#[tokio::test]
async fn empty_or_missing_sections_carry_nothing() {
    for bytes in [
        br#"{"appearance": {}, "memory": {}, "world_backup": {}}"#.as_slice(),
        br#"{"download_concurrency": 8}"#.as_slice(),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        tokio::fs::write(&path, bytes).await.unwrap();
        let store = ConfigStore::at(&path);
        let config = store.load().await.unwrap();
        store.save(&config).await.unwrap();
        let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
        assert_eq!(
            raw["appearance"],
            serde_json::to_value(Appearance::default()).unwrap()
        );
        assert_eq!(
            raw["memory"],
            serde_json::to_value(MemorySettings::default()).unwrap()
        );
        assert_eq!(
            raw["world_backup"],
            serde_json::to_value(WorldBackupSettings::default()).unwrap()
        );
    }
}

/// 段写成 serde 也接受的数组形式时没有键名可收：照常读入，不因收键而变成读不出来。
#[tokio::test]
async fn array_form_section_still_loads() {
    use crate::appearance::{AccentColor, AppearanceMode};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"appearance": ["night", "moss", false, true, true]}"#,
    )
    .await
    .unwrap();
    let (config, recovery) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
    assert_eq!(recovery, None);
    assert_eq!(config.appearance.mode, AppearanceMode::Night);
    assert_eq!(config.appearance.accent, AccentColor::Moss);
    assert_eq!(config.carried_over, CarriedOver::default());
}

/// 同一段里既有不认识的取值又有不认识的键：取值按默认启动并报出，不认识的键照样收下、落盘时写回。
#[tokio::test]
async fn unrecognized_nested_keys_are_kept_alongside_enum_fallbacks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"appearance": {"mode": "dusk", "glow": true}, "memory": {"gc": "zgc"}}"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let (mut config, recovery) = store.load_or_preserve().await.unwrap();
    assert_eq!(
        field_resets(recovery),
        vec![("appearance.mode", "dusk".to_owned())]
    );
    config.check_updates = false;
    store.save(&config).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["check_updates"], false);
    assert_eq!(raw["appearance"]["glow"], true);
    assert_eq!(raw["memory"]["gc"], "zgc");
    assert_eq!(raw["memory"]["max_mb"], 4096);
    assert_eq!(raw["appearance"]["mode"], "dusk");
}

/// 更新的版本加了缩放档位：不认识的档位按 100% 启动并报出原值，同段认识的取值照常读入；
/// 整份落盘时写回原档位。
#[tokio::test]
async fn unknown_ui_scale_falls_back_to_default_and_is_written_back() {
    use crate::appearance::UiScale;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"appearance": {"ui_scale": "175", "performance_mode": true}}"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let (mut config, recovery) = store.load_or_preserve().await.unwrap();
    assert_eq!(
        field_resets(recovery),
        vec![("appearance.ui_scale", "175".to_owned())]
    );
    assert_eq!(config.appearance.ui_scale, UiScale::P100);
    assert!(config.appearance.performance_mode);
    config.check_updates = false;
    store.save(&config).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["check_updates"], false);
    assert_eq!(raw["appearance"]["ui_scale"], "175");
    assert_eq!(raw["appearance"]["performance_mode"], true);
}

/// 字段级退回与不认识的设置同时出现：枚举退回默认，不认识的设置照样留着，两者互不影响。
#[tokio::test]
async fn unrecognized_settings_are_kept_alongside_enum_fallbacks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"language": "fr-FR", "sync": {"enabled": true}, "check_updates": false}"#,
    )
    .await
    .unwrap();
    let (config, recovery) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
    assert_eq!(
        field_resets(recovery),
        vec![("language", "fr-FR".to_owned())]
    );
    assert!(!config.check_updates);
    assert_eq!(
        config.unrecognized.get("sync"),
        Some(&serde_json::json!({"enabled": true}))
    );
    assert!(!config.unrecognized.contains_key("language"));
}

/// 更新的版本写下的文件落到这个版本手里：这几个字段、段里不认识的键、不认识的枚举取值同时存在时，
/// 整段替换设置、改掉一个退回项、后台写入、再次载入都互不影响，再写一遍文件也分毫不差。
#[tokio::test]
async fn new_fields_unknown_keys_and_enum_originals_coexist() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        r#"{
                "download_concurrency": 24,
                "language": "fr-FR",
                "after_launch": "hide_to_tray",
                "appearance": {"mode": "dusk", "accent": "moss", "glow": true},
                "memory": {"max_mb": 8192, "gc": "zgc"},
                "world_backup": {"keep_per_world": 9, "compress": "zstd"},
                "pinned_servers": [{"name": "山谷", "address": "mc.example.com", "region": "cn"}],
                "sync": {"enabled": true}
            }"#,
    )
    .await
    .unwrap();

    let (config, recovery) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
    assert_eq!(
        field_resets(recovery),
        vec![
            ("appearance.mode", "dusk".to_owned()),
            ("after_launch", "hide_to_tray".to_owned()),
            ("language", "fr-FR".to_owned()),
        ]
    );
    assert!(config.extra_java_paths.is_empty());
    assert!(!config.prefer_dedicated_gpu);
    assert!(config.skip_accessibility_onboarding);
    assert!(config.new_instance_template);
    assert_eq!(
        config.world_backup,
        WorldBackupSettings {
            auto: true,
            keep_per_world: 9,
            max_total_gb: 20,
        }
    );
    let wire = serde_json::to_value(config.world_backup).unwrap();
    assert!(wire.get("compress").is_none(), "不认识的键不进 IPC 出参");

    let mut petalfall =
        Petalfall::for_test(config, dir.path().to_path_buf(), dir.path().to_path_buf());
    petalfall.set_world_backup(WorldBackupSettings {
        auto: false,
        keep_per_world: 3,
        max_total_gb: 5,
    });
    petalfall.set_memory(MemorySettings {
        max_mb: 2048,
        min_mb: Some(1024),
        auto: false,
    });
    petalfall.set_prefer_dedicated_gpu(true);
    petalfall.set_skip_accessibility_onboarding(false);
    petalfall.add_extra_java_path(PathBuf::from(r"D:\Java 21\中文\bin\java.exe"));
    petalfall.config_mut().new_instance_template = false;
    petalfall.set_language(UiLanguage::EnUs);
    petalfall.save_config().await.unwrap();
    petalfall.set_notified_update_version(Some("0.3.0".to_owned()));
    petalfall.save_config().await.unwrap();

    let written = tokio::fs::read(&path).await.unwrap();
    let raw: Value = serde_json::from_slice(&written).unwrap();
    assert_eq!(raw["download_concurrency"], 24);
    assert_eq!(raw["language"], "en-US", "改过的那项按新值写");
    assert_eq!(raw["after_launch"], "hide_to_tray");
    assert_eq!(
        raw["appearance"],
        serde_json::json!({
            "mode": "dusk",
            "accent": "moss",
            "petals": true,
            "panorama": false,
            "cover_background": "texture",
            "reduce_motion": false,
            "performance_mode": false,
            "ui_scale": "100",
            "log_wrap": false,
            "glow": true
        })
    );
    assert_eq!(
        raw["memory"],
        serde_json::json!({"max_mb": 2048, "min_mb": 1024, "auto": false, "gc": "zgc"})
    );
    assert_eq!(
        raw["world_backup"],
        serde_json::json!({
            "auto": false,
            "keep_per_world": 3,
            "max_total_gb": 5,
            "compress": "zstd"
        })
    );
    assert_eq!(
        raw["pinned_servers"],
        serde_json::json!([{"name": "山谷", "address": "mc.example.com"}]),
        "服务器条目里不认识的键按既定口径不保留"
    );
    assert_eq!(raw["sync"], serde_json::json!({"enabled": true}));
    assert_eq!(
        raw["extra_java_paths"],
        serde_json::json!([r"D:\Java 21\中文\bin\java.exe"])
    );
    assert_eq!(raw["prefer_dedicated_gpu"], true);
    assert_eq!(raw["skip_accessibility_onboarding"], false);
    assert_eq!(raw["new_instance_template"], false);
    assert_eq!(raw["notified_update_version"], "0.3.0");

    let (reloaded, recovery) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
    assert_eq!(
        field_resets(recovery),
        vec![
            ("appearance.mode", "dusk".to_owned()),
            ("after_launch", "hide_to_tray".to_owned()),
        ]
    );
    assert_eq!(&reloaded, petalfall.config());

    let mut again =
        Petalfall::for_test(reloaded, dir.path().to_path_buf(), dir.path().to_path_buf());
    again.save_config().await.unwrap();
    assert_eq!(tokio::fs::read(&path).await.unwrap(), written);
}

/// 这几个字段出现之前写的文件没有要带回去的东西：第一次落盘时新字段按默认值写出，读回来不差。
#[tokio::test]
async fn config_from_before_the_new_fields_gains_them_on_first_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        r#"{
                "download_concurrency": 24,
                "default_java": "C:\\jdk-17\\bin\\java.exe",
                "appearance": {"mode": "night"},
                "memory": {"max_mb": 8192}
            }"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let (loaded, recovery) = store.load_or_preserve().await.unwrap();
    assert_eq!(recovery, None);
    assert_eq!(loaded.carried_over, CarriedOver::default());
    assert!(loaded.unrecognized.is_empty());

    store.save(&loaded).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["extra_java_paths"], serde_json::json!([]));
    assert_eq!(raw["prefer_dedicated_gpu"], false);
    assert_eq!(raw["skip_accessibility_onboarding"], true);
    assert_eq!(raw["new_instance_template"], true);
    assert_eq!(raw["download_restricted_curseforge_files"], false);
    assert_eq!(raw["watch_downloads_for_curseforge_files"], false);
    assert_eq!(raw["follow_system_game_language"], true);
    assert_eq!(
        raw["world_backup"],
        serde_json::json!({"auto": true, "keep_per_world": 5, "max_total_gb": 20})
    );
    assert_eq!(raw["appearance"]["mode"], "night");
    assert_eq!(raw["memory"]["max_mb"], 8192);
    assert_eq!(raw["default_java"], r"C:\jdk-17\bin\java.exe");
    assert_eq!(store.load().await.unwrap(), loaded);
}

/// 探测报出的路径分隔符是规整过的，界面按文本比对固定的 Java：配置里留着旧写法的话，
/// 明明还在的 Java 会被说成已失效。落盘时跟着写成新写法。
#[cfg(windows)]
#[tokio::test]
async fn java_paths_load_with_normalized_separators() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        r#"{
                "default_java": "D:/Java/jdk 17\\bin\\java.exe",
                "extra_java_paths": ["E:/中文 目录/zulu8/bin/java.exe", "F:\\jdk\\bin\\java.exe"]
            }"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let loaded = store.load().await.unwrap();
    assert_eq!(
        loaded.default_java.as_deref().and_then(Path::to_str),
        Some(r"D:\Java\jdk 17\bin\java.exe")
    );
    let extras: Vec<_> = loaded
        .extra_java_paths
        .iter()
        .filter_map(|path| path.to_str())
        .collect();
    assert_eq!(
        extras,
        vec![r"E:\中文 目录\zulu8\bin\java.exe", r"F:\jdk\bin\java.exe"]
    );

    store.save(&loaded).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(raw["default_java"], r"D:\Java\jdk 17\bin\java.exe");
    assert_eq!(
        raw["extra_java_paths"][0],
        r"E:\中文 目录\zulu8\bin\java.exe"
    );
}

/// 结构损坏不因为同时有不认识的取值而被放过：退回之后类型仍对不上，整份留存、按默认启动，
/// 错误指向真正对不上的那一项，而不是被退回的取值。
#[tokio::test]
async fn type_mismatch_still_preserves_whole_file_even_with_unknown_values() {
    let cases: &[(&[u8], &str)] = &[
        (
            br#"{"language": "fr-FR", "download_concurrency": "eight"}"#,
            "eight",
        ),
        (
            br#"{"language": "fr-FR", "after_launch": 3}"#,
            "integer `3`",
        ),
        (br#"{"appearance": "night", "language": "fr-FR"}"#, "night"),
        (
            br#"{"after_launch": 3, "check_updates": false}"#,
            "expected value at line 1",
        ),
        (br#"{"after_launch": null}"#, "expected value at line 1"),
        (
            br#"{"isolation_policy": ["all"]}"#,
            "expected value at line 1",
        ),
        (br#""zh-CN""#, "expected struct PetalfallConfig"),
    ];
    for (bytes, cause) in cases {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        tokio::fs::write(&path, bytes).await.unwrap();
        let (config, recovery) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
        let text = String::from_utf8_lossy(bytes);
        assert_eq!(config, PetalfallConfig::default(), "{text}");
        let (preserved, error) = whole_reset(recovery);
        assert!(error.contains(cause), "{text}：{error}");
        assert!(!error.contains("fr-FR"), "{text}：{error}");
        assert_eq!(tokio::fs::read(&preserved).await.unwrap(), *bytes);
        assert!(!path.exists(), "{text}");
    }
}

#[tokio::test]
async fn corrupt_config_bubbles_parse_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(&path, b"{ not json").await.unwrap();
    let err = ConfigStore::at(&path).load().await.unwrap_err();
    assert!(matches!(err, CoreError::ConfigParse { .. }));
}

/// 更新通道偏好与各通道见过的版本按原样的值收下：类型不对、取值认不出、某一项坏了、带不认识的通道键，
/// 都只关这两项自己的事。`load` 与 `load_or_preserve` 照常读出其余设置（含游戏目录登记与首次启动状态），
/// 文件不改名、不改写、不留存坏文件，两项也不进退回默认的上报；改别的设置整份落盘时两项原样写回。
/// 隔一个用例再带一个不认识的界面语言，走字段级退回之后的那条解析路径。
#[tokio::test]
async fn update_channel_keys_of_any_shape_leave_the_rest_of_the_config_alone() {
    // (update_channel, seen_update_versions)。紧凑写法、对象键按字典序：写回的值按紧凑写法序列化后
    // 应与这里逐字节相同。
    let cases: &[(&str, &str)] = &[
        ("3", r#""1.0.0-beta.4""#),
        (
            r#""nightly""#,
            r#"{"beta":{"signature":"c2lnbmF0dXJl","version":"1.0.0-beta.4"},"dev":7}"#,
        ),
        (
            r#""Beta""#,
            r#"{"canary":{"signature":"Y2FuYXJ5","version":"2.0.0-canary.1"},"stable":{"signature":"c3RhYmxl","version":"1.0.0"}}"#,
        ),
        (
            r#"{"name":"beta"}"#,
            r#"{"beta":null,"dev":"0.1.0-dev.41"}"#,
        ),
        (r#"["dev"]"#, "[]"),
        ("18446744073709551615", "true"),
        (r#""""#, "-2"),
        (r#""测试版""#, "1.5"),
        (
            r#""beta""#,
            r#"{"beta":{"signature":"c2lnbmF0dXJl","version":"1.0.0-beta.4"}}"#,
        ),
    ];
    for (index, (channel, seen)) in cases.iter().enumerate() {
        let context = format!("update_channel={channel} seen_update_versions={seen}");
        let unknown_language = index % 2 == 1;
        let language = if unknown_language { "fr-FR" } else { "en-US" };
        let original = format!(
            r#"{{
                    "download_concurrency": 16,
                    "language": "{language}",
                    "update_channel": {channel},
                    "first_run_completed": true,
                    "game_directory": "D:/Games/.minecraft",
                    "extra_game_directories": [{{"name": "PCL", "path": "E:/PCL/.minecraft"}}],
                    "seen_update_versions": {seen},
                    "sync": {{"enabled": true}}
                }}"#
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        tokio::fs::write(&path, &original).await.unwrap();
        let store = ConfigStore::at(&path);

        let loaded = store.load().await.unwrap();
        let (mut config, recovery) = store.load_or_preserve().await.unwrap();
        assert_eq!(loaded, config, "{context}");
        if unknown_language {
            assert_eq!(
                field_resets(recovery),
                vec![("language", "fr-FR".to_owned())],
                "{context}"
            );
            assert_eq!(config.language, None, "{context}");
        } else {
            assert_eq!(recovery, None, "{context}");
            assert_eq!(config.language, Some(UiLanguage::EnUs), "{context}");
        }
        assert_eq!(config.download_concurrency, 16, "{context}");
        assert!(config.first_run_completed, "{context}");
        assert_eq!(
            config.game_directory,
            Some(PathBuf::from("D:/Games/.minecraft")),
            "{context}"
        );
        assert_eq!(
            config.extra_game_directories,
            vec![NamedDirectory {
                name: "PCL".to_owned(),
                path: PathBuf::from("E:/PCL/.minecraft"),
            }],
            "{context}"
        );
        assert_eq!(
            config.update_channel,
            Some(serde_json::from_str::<Value>(channel).unwrap()),
            "{context}"
        );
        assert_eq!(
            config.seen_update_versions,
            Some(serde_json::from_str::<Value>(seen).unwrap()),
            "{context}"
        );
        assert_eq!(
            config.unrecognized.keys().collect::<Vec<_>>(),
            vec!["sync"],
            "{context}"
        );
        assert_eq!(
            tokio::fs::read(&path).await.unwrap(),
            original.as_bytes(),
            "{context}"
        );
        assert_eq!(
            other_files(dir.path()).await,
            Vec::<String>::new(),
            "{context}"
        );

        config.check_updates = false;
        store.save(&config).await.unwrap();
        let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
        assert_eq!(
            serde_json::to_string(&raw["update_channel"]).unwrap(),
            *channel,
            "{context}"
        );
        assert_eq!(
            serde_json::to_string(&raw["seen_update_versions"]).unwrap(),
            *seen,
            "{context}"
        );
        assert_eq!(raw["check_updates"], false, "{context}");
        assert_eq!(raw["language"], language, "{context}");
        assert_eq!(raw["first_run_completed"], true, "{context}");
        assert_eq!(
            raw["sync"],
            serde_json::json!({"enabled": true}),
            "{context}"
        );
        assert_eq!(
            other_files(dir.path()).await,
            Vec::<String>::new(),
            "{context}"
        );
        assert_eq!(store.load().await.unwrap(), config, "{context}");
    }
}

/// 两项缺省时落盘不写出键：键不存在就是按安装包自带的通道、哪个通道都还没见过。写成 `null` 与缺省同义，
/// 读进来是 `None`，落盘时同样不写出。
#[tokio::test]
async fn update_channel_keys_are_not_written_when_absent_or_null() {
    const KEYS: [&str; 2] = ["update_channel", "seen_update_versions"];
    let default = serde_json::to_value(PetalfallConfig::default()).unwrap();
    for key in KEYS {
        assert!(!default.as_object().unwrap().contains_key(key), "{key}");
    }
    for original in [
        r#"{"download_concurrency": 8}"#,
        r#"{"download_concurrency": 8, "update_channel": null, "seen_update_versions": null}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        tokio::fs::write(&path, original).await.unwrap();
        let store = ConfigStore::at(&path);
        let (config, recovery) = store.load_or_preserve().await.unwrap();
        assert_eq!(recovery, None, "{original}");
        assert_eq!(config.update_channel, None, "{original}");
        assert_eq!(config.seen_update_versions, None, "{original}");
        assert!(config.unrecognized.is_empty(), "{original}");

        store.save(&config).await.unwrap();
        let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
        assert_eq!(raw["download_concurrency"], 8, "{original}");
        for key in KEYS {
            assert!(
                !raw.as_object().unwrap().contains_key(key),
                "{original}：{key}"
            );
        }
    }
}

/// 两项不登记进枚举字段表：它们按原样的值收下、由读它的代码解析，认不出的取值不该被当成退回默认的
/// 配置项报给界面。按登记表的源码文本核对。
#[test]
fn update_channel_keys_are_not_registered_as_enum_fields() {
    let source = include_str!("../config.rs");
    // 拆开写，免得这条测试自己的文本也被当成登记表的开头。
    let head = concat!("const ENUM_FIELDS", ": &[EnumField] = &[");
    assert_eq!(source.matches(head).count(), 1);
    let start = source.find(head).unwrap();
    let end = start + source[start..].find("\n];").unwrap();
    let table = &source[start..end];
    assert!(table.contains(r#"("download_source")"#), "{table}");
    for key in ["update_channel", "seen_update_versions"] {
        assert!(!table.contains(key), "{key}：{table}");
        assert!(ENUM_FIELDS.iter().all(|field| field.path != key), "{key}");
    }
}

/// 界面形状是认识的顶层键：读进自己的字段而不是保留区，只写了一部分时缺的那项取默认，落盘写出完整的两项。
#[tokio::test]
async fn ui_shape_is_a_known_top_level_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"download_concurrency": 8, "ui_shape": {"recent_cards": 3}}"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let (config, recovery) = store.load_or_preserve().await.unwrap();
    assert_eq!(recovery, None);
    assert!(
        config.unrecognized.is_empty(),
        "ui_shape 不该落进保留区：{:?}",
        config.unrecognized
    );
    assert_eq!(
        config.ui_shape,
        UiShape {
            recent_cards: 3,
            repair_banner: false,
        }
    );
    assert_eq!(config.download_concurrency, 8);

    store.save(&config).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(
        raw["ui_shape"],
        serde_json::json!({ "recent_cards": 3, "repair_banner": false })
    );
}

/// 旧配置没有 ui_shape 时取默认、不算任何处置；改过之后落盘再读回逐项相等。
#[tokio::test]
async fn ui_shape_defaults_for_old_config_and_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"download_concurrency": 12, "language": "en-US"}"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let (mut config, recovery) = store.load_or_preserve().await.unwrap();
    assert_eq!(recovery, None);
    assert_eq!(config.ui_shape, UiShape::default());
    assert_eq!(config.download_concurrency, 12);

    config.ui_shape = UiShape {
        recent_cards: 6,
        repair_banner: true,
    };
    store.save(&config).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(
        raw["ui_shape"],
        serde_json::json!({ "recent_cards": 6, "repair_banner": true })
    );
    let reloaded = store.load().await.unwrap();
    assert_eq!(reloaded.ui_shape, config.ui_shape);
    assert_eq!(reloaded, config);
}

/// ui_shape 读不懂（越界、类型不对、更新的版本换了写法）时只有这一段按默认读：不改名、不重置、不报处置，
/// 文件原样不动，别的设置照常读入。之后落盘写出的是默认形状。
#[tokio::test]
async fn unreadable_ui_shape_falls_back_alone() {
    for shape in [
        r#"{"recent_cards": 7, "repair_banner": true}"#,
        r#"{"recent_cards": 256}"#,
        r#"{"recent_cards": -1}"#,
        r#"{"recent_cards": 2.5}"#,
        r#"{"recent_cards": "4"}"#,
        r#"{"repair_banner": "yes"}"#,
        r#"{"recent_cards": null}"#,
        r#""wide""#,
        r#"6"#,
        r#"null"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let original =
            format!(r#"{{"download_concurrency": 8, "language": "en-US", "ui_shape": {shape}}}"#);
        tokio::fs::write(&path, &original).await.unwrap();
        let store = ConfigStore::at(&path);
        let (config, recovery) = store.load_or_preserve().await.unwrap();
        assert_eq!(recovery, None, "{shape}");
        assert_eq!(config.ui_shape, UiShape::default(), "{shape}");
        assert_eq!(config.download_concurrency, 8, "{shape}");
        assert_eq!(config.language, Some(UiLanguage::EnUs), "{shape}");
        assert!(config.unrecognized.is_empty(), "{shape}");
        assert_eq!(
            tokio::fs::read_to_string(&path).await.unwrap(),
            original,
            "{shape}：读的时候不改写文件"
        );
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "{shape}：不该改名留存"
        );

        store.save(&config).await.unwrap();
        let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
        assert_eq!(
            raw["ui_shape"],
            serde_json::json!({ "recent_cards": 0, "repair_banner": false }),
            "{shape}"
        );
    }
}

/// 枚举退回默认走的是摘掉取值后再解析一遍的路径，读不懂的 ui_shape 在这条路径上同样只退回自己。
#[tokio::test]
async fn unreadable_ui_shape_alongside_an_unknown_enum_value() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"language": "fr-FR", "download_concurrency": 8, "ui_shape": {"recent_cards": 9}}"#,
    )
    .await
    .unwrap();
    let (config, recovery) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
    assert_eq!(
        recovery,
        Some(ConfigRecovery::FieldsReset(vec![ConfigFieldReset {
            field: "language",
            value: "fr-FR".into(),
        }])),
        "界面形状是缓存，不作为退回默认的配置项报给界面"
    );
    assert_eq!(config.ui_shape, UiShape::default());
    assert_eq!(config.download_concurrency, 8);
}

/// ui_shape 段里不认识的键（更新的版本加的）不影响认识的两项；它是缓存，不认识的键不保留，落盘时丢掉。
#[tokio::test]
async fn unknown_keys_inside_ui_shape_are_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(
        &path,
        br#"{"ui_shape": {"recent_cards": 2, "repair_banner": true, "pack_rows": [{"instance": "a", "resource_packs": 3}]}}"#,
    )
    .await
    .unwrap();
    let store = ConfigStore::at(&path);
    let (config, recovery) = store.load_or_preserve().await.unwrap();
    assert_eq!(recovery, None);
    assert_eq!(
        config.ui_shape,
        UiShape {
            recent_cards: 2,
            repair_banner: true,
        }
    );
    assert!(config.unrecognized.is_empty());
    assert_eq!(config.carried_over, CarriedOver::default());

    store.save(&config).await.unwrap();
    let raw: Value = serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
    assert_eq!(
        raw["ui_shape"],
        serde_json::json!({ "recent_cards": 2, "repair_banner": true })
    );
}

/// 加代理设置之前的配置没有这三项：按跟随系统读入，主机与端口都是没填。
#[tokio::test]
async fn configs_without_proxy_keys_follow_the_system() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    tokio::fs::write(&path, br#"{"download_concurrency": 16}"#)
        .await
        .unwrap();
    let config = ConfigStore::at(&path).load().await.unwrap();
    assert_eq!(config.proxy_mode, ProxyMode::System);
    assert_eq!(config.proxy_host, None);
    assert_eq!(config.proxy_port, None);
    assert_eq!(
        config.proxy_setting(),
        petalfall_base::proxy::ProxySetting::System
    );
}

#[test]
fn proxy_mode_maps_to_the_client_setting() {
    use petalfall_base::proxy::{ManualProxy, ProxyProtocol, ProxySetting};

    let with = |mode, host: Option<&str>, port| PetalfallConfig {
        proxy_mode: mode,
        proxy_host: host.map(str::to_owned),
        proxy_port: port,
        ..PetalfallConfig::default()
    };
    // 不用代理时留着的主机端口不起作用。
    assert_eq!(
        with(ProxyMode::None, Some("127.0.0.1"), Some(7890)).proxy_setting(),
        ProxySetting::Direct
    );
    assert_eq!(
        with(ProxyMode::System, Some("127.0.0.1"), Some(7890)).proxy_setting(),
        ProxySetting::System
    );
    assert_eq!(
        with(ProxyMode::Http, Some("127.0.0.1"), Some(7890)).proxy_setting(),
        ProxySetting::Manual(ManualProxy::new(ProxyProtocol::Http, "127.0.0.1", 7890).unwrap())
    );
    assert_eq!(
        with(ProxyMode::Socks5, Some("::1"), Some(1080)).proxy_setting(),
        ProxySetting::Manual(ManualProxy::new(ProxyProtocol::Socks5, "::1", 1080).unwrap())
    );
    // 手改出来的半截设置、拼不成地址的主机按跟随系统，不一律直连、也不报错断网。
    for (host, port) in [
        (None, Some(7890)),
        (Some(""), Some(7890)),
        (Some("h"), None),
        (Some("bad host"), Some(7890)),
    ] {
        assert_eq!(
            with(ProxyMode::Http, host, port).proxy_setting(),
            ProxySetting::System,
            "{host:?} {port:?}"
        );
    }
}

#[tokio::test]
async fn old_config_inherits_launch_defaults_and_invalid_launch_settings_fail_to_load() {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    let (old, _) = store.parse(br#"{"check_updates":false}"#).unwrap();
    assert_eq!(old.default_resolution, None);
    assert!(!old.default_fullscreen);
    assert!(old.global_jvm_args.is_empty());
    assert!(old.global_env_vars.is_empty());
    assert!(!old.shared_screenshots);

    for invalid in [
        r#"{"default_resolution":{"width":319,"height":720}}"#,
        r#"{"default_resolution":{"width":7680,"height":4321}}"#,
        r#"{"global_jvm_args":["-Dtest=one\n-Dtest=two"]}"#,
        r#"{"global_env_vars":[{"name":"pAtH","value":"foo"}]}"#,
        r#"{"global_env_vars":[{"name":"Test","value":"a"},{"name":"TEST","value":"b"}]}"#,
        r#"{"global_env_vars":[{"name":"Test","value":"a\u0000b"}]}"#,
    ] {
        assert!(
            matches!(
                store.parse(invalid.as_bytes()),
                Err(CoreError::ConfigParse { .. })
            ),
            "{invalid}"
        );
    }
    let invalid = PetalfallConfig {
        global_jvm_args: vec!["-Dfoo=\tbar".into()],
        ..old
    };
    assert!(matches!(
        store.save(&invalid).await,
        Err(CoreError::ConfigSerialize(_))
    ));
    assert!(!dir.path().join("config.json").exists());
}
