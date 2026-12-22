use super::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

use petalfall_core::pack_sync::model::PlanSummary;
use petalfall_core::pack_sync::model::{Binding, Plan};
use petalfall_core::pack_sync::policy::GateRule;
use petalfall_core::pack_sync::store::{HashSource, SyncState};
use petalfall_core::{CoreEvent, ModLoader, PackLoaderKind, PetalfallConfig, ReleaseChannel};
use serde_json::Value;

use crate::commands::error::code;
use crate::commands::tasks::{assert_game_dir_changed, current_game_dir, disk_state};
use crate::tasks::CANCEL_DEADLINE;

fn facade_in(dir: &Path, base: &str) -> Facade {
    let config = PetalfallConfig {
        game_directory: Some(dir.join(".minecraft")),
        ..PetalfallConfig::default()
    };
    let petalfall = Petalfall::open(config, dir.to_path_buf(), dir.join("config.json"))
        .unwrap()
        .with_platform_bases(base, base);
    Facade::new(petalfall)
}

fn version(id: &str, number: &str, published_at: &str) -> VersionRef {
    VersionRef {
        version_id: id.to_owned(),
        version_number: Some(number.to_owned()),
        name: Some(format!("樱花整合包 {number}")),
        published_at: Some(published_at.to_owned()),
    }
}

fn version_json(id: &str, number: &str, published_at: &str) -> Value {
    json!({
        "version_id": id,
        "version_number": number,
        "name": format!("樱花整合包 {number}"),
        "published_at": published_at,
    })
}

fn fabric(version: &str) -> PackLoader {
    PackLoader {
        kind: PackLoaderKind::Fabric,
        version: version.to_owned(),
    }
}

fn pack_record(loader: &str) -> PackRecord {
    PackRecord {
        platform: Some(Platform::Modrinth),
        project_id: Some("Sakura01".into()),
        version: Some(version("Ver67890", "1.3.0", "2026-01-02T10:00:00Z")),
        sha512: Some("ab".repeat(64)),
        size: Some(52_428_800),
        hash_source: Lenient::Known(HashSource::Computed),
        minecraft: "1.21.1".into(),
        loader: Some(fabric(loader)),
        extra: Default::default(),
    }
}

fn mod_entry(path: &str, provenance: Provenance) -> PlanMod {
    PlanMod {
        path: path.to_owned(),
        file_name: path.rsplit('/').next().unwrap().to_owned(),
        project_id: Some("AANobbMI".into()),
        title: Some("Sodium".into()),
        provenance,
    }
}

/// 状态的每个字段都按契约的键名与写法转出：账本来源、平台、级别、暂停原因、下架信号与未完成的种类都是字符串，
/// 回滚目标只给整合包那份备份的 id，玩家那份不往外报。
#[test]
fn status_dto_uses_the_contract_keys_and_spellings() {
    let status = SyncStatus {
        established: Some(Lenient::Known(Established::Backfill)),
        binding: Some(Binding {
            platform: Platform::Modrinth,
            project_id: "Sakura01".into(),
        }),
        current: Some(version("Ver67890", "1.3.0", "2026-01-02T10:00:00Z")),
        loader: Some(fabric("0.16.14")),
        minecraft: Some("1.21.1".into()),
        pack_sha512_known: true,
        level: FollowLevel::Prompt,
        delay_24h: true,
        paused: Some(Lenient::Known(PauseReason::TeamChanged)),
        delisted: Some(DelistSignal {
            kind: Lenient::Known(DelistKind::Project),
            version_id: "Ver12345".into(),
            seen_at: 1_767_229_200_000,
            extra: Default::default(),
        }),
        modified_versions: vec!["Ver12345".into()],
        pending: Some(PendingApply {
            kind: Lenient::Known(JournalKind::Rollback),
            from: Some(version("Ver67890", "1.3.0", "2026-01-02T10:00:00Z")),
            to: version("Ver12345", "1.2.0", "2026-01-01T10:00:00Z"),
            created_at: 1_767_229_300_000,
        }),
        backups: BackupUsage {
            pack: vec![PackBackupInfo {
                backup_id: "1767229200000-pack".into(),
                version: version("Ver12345", "1.2.0", "2026-01-01T10:00:00Z"),
                bytes: 4096,
                created_at: 1_767_229_200_000,
            }],
            player_bytes: 512,
            total_bytes: 4608,
        },
        rollback_target: Some(RollbackTarget {
            pack_backup: "1767229200000-pack".into(),
            player_backup: Some("1767229200000-player".into()),
            adopted_backups: Vec::new(),
            version: version("Ver12345", "1.2.0", "2026-01-01T10:00:00Z"),
        }),
        managed_mods: vec![ManagedMod {
            path: "mods/sodium.jar".into(),
            file_name: "sodium.jar".into(),
            disabled: true,
            modified: false,
            project_id: Some("AANobbMI".into()),
        }],
    };
    let older = version_json("Ver12345", "1.2.0", "2026-01-01T10:00:00Z");
    let newer = version_json("Ver67890", "1.3.0", "2026-01-02T10:00:00Z");
    assert_eq!(
        serde_json::to_value(ModpackSyncStatusDto::from(status)).unwrap(),
        json!({
            "ledger": "backfill",
            "platform": "modrinth",
            "project_id": "Sakura01",
            "current": newer,
            "minecraft": "1.21.1",
            "loader": { "kind": "fabric", "version": "0.16.14" },
            "pack_sha512_known": true,
            "level": "prompt",
            "delay_24h": true,
            "paused": "team_changed",
            "delisted": { "kind": "project", "version_id": "Ver12345", "seen_at": 1_767_229_200_000u64 },
            "modified_versions": ["Ver12345"],
            "pending": { "kind": "rollback", "from": newer, "to": older, "created_at": 1_767_229_300_000u64 },
            "backups": {
                "pack": [{ "backup_id": "1767229200000-pack", "version": older, "bytes": 4096, "created_at": 1_767_229_200_000u64 }],
                "player_bytes": 512,
                "total_bytes": 4608,
            },
            "rollback_target": { "backup_id": "1767229200000-pack", "version": older },
            "managed_mods": [{
                "path": "mods/sodium.jar", "file_name": "sodium.jar", "disabled": true, "modified": false,
                "project_id": "AANobbMI",
            }],
        })
    );
}

/// 更新的版本写下的取值这一版认不出，对外一律报 unknown；本地文件导入、还没建账的实例各项为 null、级别为 none。
#[test]
fn unknown_stored_values_and_missing_parts_have_fixed_spellings() {
    let status = SyncStatus {
        established: Some(Lenient::Unknown("signed".into())),
        binding: None,
        current: None,
        loader: None,
        minecraft: None,
        pack_sha512_known: false,
        level: FollowLevel::None,
        delay_24h: false,
        paused: Some(Lenient::Unknown("maintainer_revoked".into())),
        delisted: Some(DelistSignal {
            kind: Lenient::Unknown("organization".into()),
            version_id: "Ver12345".into(),
            seen_at: 1,
            extra: Default::default(),
        }),
        modified_versions: Vec::new(),
        pending: Some(PendingApply {
            kind: Lenient::Unknown("migrate".into()),
            from: None,
            to: version("Ver12345", "1.2.0", "2026-01-01T10:00:00Z"),
            created_at: 2,
        }),
        backups: BackupUsage::default(),
        rollback_target: None,
        managed_mods: Vec::new(),
    };
    let dto = serde_json::to_value(ModpackSyncStatusDto::from(status)).unwrap();
    assert_eq!(dto["ledger"], "unknown");
    assert_eq!(dto["delay_24h"], false);
    assert_eq!(dto["paused"], "unknown");
    assert_eq!(dto["delisted"]["kind"], "unknown");
    assert_eq!(dto["pending"]["kind"], "unknown");
    assert_eq!(dto["pending"]["from"], Value::Null);
    assert_eq!(dto["level"], "none");
    for key in [
        "platform",
        "project_id",
        "current",
        "minecraft",
        "loader",
        "rollback_target",
    ] {
        assert_eq!(dto[key], Value::Null, "{key}");
    }
    assert_eq!(
        dto["backups"],
        json!({ "pack": [], "player_bytes": 0, "total_bytes": 0 })
    );

    let entry = HistoryEntry {
        id: "h-1".into(),
        at: 3,
        kind: Lenient::Unknown("auto_update".into()),
        from: None,
        to: version("Ver12345", "1.2.0", "2026-01-01T10:00:00Z"),
        minecraft_from: None,
        minecraft_to: None,
        loader_from: None,
        loader_to: None,
        added: vec![HistoryMod {
            path: "mods/a.jar".into(),
            project_id: None,
            title: None,
            provenance: Lenient::Unknown("signed".into()),
            extra: Default::default(),
        }],
        updated: Vec::new(),
        removed: Vec::new(),
        bundled_changed: Vec::new(),
        scripts_changed: 0,
        player_backed_up: Vec::new(),
        soft_kept: Vec::new(),
        not_placed: Vec::new(),
        unlinked: Vec::new(),
        disabled_maybe_reenabled: Vec::new(),
        backup_ids: Vec::new(),
        update_notes: None,
        extra: Default::default(),
    };
    let dto = serde_json::to_value(ModpackHistoryEntryDto::from(entry)).unwrap();
    assert_eq!(dto["kind"], "unknown");
    assert_eq!(dto["added"][0]["provenance"], "unknown");
}

#[test]
fn version_dto_wraps_the_brief_with_its_relations() {
    let choice = VersionChoice {
        brief: ModpackVersionBrief {
            version_id: "Ver67890".into(),
            version_number: "1.3.0".into(),
            name: "樱花整合包 1.3.0".into(),
            release_channel: ReleaseChannel::Beta,
            date_published: "2026-01-02T10:00:00Z".into(),
            game_versions: vec!["1.21.1".into()],
            loaders: vec![ModLoader::Fabric],
        },
        same_line: true,
        current: false,
        newer: true,
        modified_after_publish: true,
    };
    assert_eq!(
        serde_json::to_value(ModpackVersionDto::from(choice)).unwrap(),
        json!({
            "version": {
                "version_id": "Ver67890",
                "version_number": "1.3.0",
                "name": "樱花整合包 1.3.0",
                "release_channel": "beta",
                "date_published": "2026-01-02T10:00:00Z",
                "game_versions": ["1.21.1"],
                "loaders": ["fabric"],
            },
            "same_line": true,
            "current": false,
            "newer": true,
            "modified_after_publish": true,
        })
    );
}

/// 计划转出的形状：包的校验值取自目标版本标识，理由平铺成 `{ key, kind, ... }`，key 与 core 给的确认键相同。
#[test]
fn plan_dto_flattens_reasons_and_takes_the_pack_hash_from_the_target() {
    let target = version("Ver67890", "1.3.0", "2026-01-02T10:00:00Z");
    let planned = PlannedUpdate {
        plan: Plan {
            from: Some(version("Ver12345", "1.2.0", "2026-01-01T10:00:00Z")),
            target: target.clone(),
            target_key: VersionKey::Platform {
                version_id: "Ver67890".into(),
                pack_sha512: "ab".repeat(64),
            },
            line_change: LineChange::LoaderVersion {
                from: "0.16.10".into(),
                to: "0.16.14".into(),
            },
            items: Vec::new(),
            unchanged: 40,
            tracked_before: 42,
            download_bytes: 1_048_576,
            ledger_after: SyncState {
                format: 1,
                established: Lenient::Known(Established::Import),
                established_at: 1_767_225_600_000,
                pack: pack_record("0.16.14"),
                files: Vec::new(),
                extra: Default::default(),
            },
            backfill: Some(BackfillReport {
                version: version("Ver12345", "1.2.0", "2026-01-01T10:00:00Z"),
                unmodified: 39,
                modified: vec!["config/a.toml".into()],
                missing: vec!["mods/b.jar".into()],
            }),
        },
        summary: PlanSummary {
            counts: PlanCounts {
                add: 1,
                update: 2,
                remove: 1,
                unlink: 0,
                adopt: 0,
                keep: 1,
                unchanged: 40,
            },
            added: vec![mod_entry("mods/iris.jar", Provenance::Platform)],
            updated: vec![mod_entry("mods/sodium.jar", Provenance::Bundled)],
            removed: vec![mod_entry("mods/old.jar", Provenance::Unknown)],
            older: Vec::new(),
            bundled_changed: vec!["config/pack.toml".into()],
            scripts_changed: 3,
            player_replaced: vec!["mods/sodium.jar".into()],
            soft_kept: vec!["config/a.toml".into()],
            not_placed: vec!["tools/run.exe".into()],
            disabled_kept: 2,
            disabled_maybe_reenabled: vec!["mods/new.jar".into()],
            extra_mods: 1,
            recently_delisted: true,
        },
        reasons: vec![
            ConfirmReason::Content {
                path: "Mods/Iris.jar".into(),
                rule: GateRule::ModsDir,
            },
            ConfirmReason::MassDelete {
                removed: 30,
                tracked: 42,
            },
        ],
        digest: "d".repeat(64),
        pack_bytes: 2_097_152,
    };
    let dto = serde_json::to_value(ModpackPlanDto::from(planned)).unwrap();
    let mod_json = |path: &str, file: &str, provenance: &str| json!({ "path": path, "file_name": file, "project_id": "AANobbMI", "title": "Sodium", "provenance": provenance });
    assert_eq!(
        dto,
        json!({
            "from": version_json("Ver12345", "1.2.0", "2026-01-01T10:00:00Z"),
            "target": version_json("Ver67890", "1.3.0", "2026-01-02T10:00:00Z"),
            "pack_sha512": "ab".repeat(64),
            "pack_bytes": 2_097_152,
            "digest": "d".repeat(64),
            "line": {
                "from": { "minecraft": "1.21.1", "loader": "fabric" },
                "to": { "minecraft": "1.21.1", "loader": "fabric" },
                "change": "loader_version",
                "loader_from": "0.16.10",
                "loader_to": "0.16.14",
            },
            "download_bytes": 1_048_576,
            "backfill": {
                "version": version_json("Ver12345", "1.2.0", "2026-01-01T10:00:00Z"),
                "unmodified": 39,
                "modified": ["config/a.toml"],
                "missing": ["mods/b.jar"],
            },
            "counts": { "add": 1, "update": 2, "remove": 1, "unlink": 0, "adopt": 0, "keep": 1, "unchanged": 40 },
            "added": [mod_json("mods/iris.jar", "iris.jar", "platform")],
            "updated": [mod_json("mods/sodium.jar", "sodium.jar", "bundled")],
            "removed": [mod_json("mods/old.jar", "old.jar", "unknown")],
            "older": [],
            "bundled_changed": ["config/pack.toml"],
            "scripts_changed": 3,
            "player_replaced": ["mods/sodium.jar"],
            "soft_kept": ["config/a.toml"],
            "not_placed": ["tools/run.exe"],
            "disabled_kept": 2,
            "disabled_maybe_reenabled": ["mods/new.jar"],
            "extra_mods": 1,
            "recently_delisted": true,
            "reasons": [
                { "key": "content:mods/iris.jar", "kind": "content", "path": "Mods/Iris.jar", "rule": "mods_dir" },
                { "key": "mass_delete", "kind": "mass_delete", "removed": 30, "tracked": 42 },
            ],
        })
    );
}

/// 三种版本线变化都填两端的加载器版本：没变时两端相同，换线时取计划给的两端。
#[test]
fn plan_line_fills_loader_versions_for_every_change() {
    let after = pack_record("0.16.14");
    let same = serde_json::to_value(plan_line(LineChange::Same, &after)).unwrap();
    assert_eq!(
        same,
        json!({
            "from": { "minecraft": "1.21.1", "loader": "fabric" },
            "to": { "minecraft": "1.21.1", "loader": "fabric" },
            "change": "same",
            "loader_from": "0.16.14",
            "loader_to": "0.16.14",
        })
    );
    let vanilla = PackRecord {
        loader: None,
        ..pack_record("0.16.14")
    };
    let same_vanilla = serde_json::to_value(plan_line(LineChange::Same, &vanilla)).unwrap();
    assert_eq!(
        same_vanilla["from"],
        json!({ "minecraft": "1.21.1", "loader": null })
    );
    assert_eq!(same_vanilla["loader_from"], Value::Null);
    assert_eq!(same_vanilla["loader_to"], Value::Null);
    // 包记录里带 MC 前缀的 Forge 版本，与另两种变化同样报去掉前缀的写法。
    let prefixed = PackRecord {
        loader: Some(PackLoader {
            kind: PackLoaderKind::Forge,
            version: "1.21.1-52.0.16".into(),
        }),
        ..pack_record("0.16.14")
    };
    let same_prefixed = serde_json::to_value(plan_line(LineChange::Same, &prefixed)).unwrap();
    assert_eq!(same_prefixed["loader_from"], json!("52.0.16"));
    assert_eq!(same_prefixed["loader_to"], json!("52.0.16"));

    let switched = plan_line(
        LineChange::Line {
            from: PackLine {
                minecraft: "1.20.1".into(),
                loader: Some(PackLoaderKind::Forge),
            },
            to: PackLine {
                minecraft: "1.21.1".into(),
                loader: Some(PackLoaderKind::NeoForge),
            },
            loader_from: Some("47.3.0".into()),
            loader_to: Some("21.1.77".into()),
        },
        &after,
    );
    assert_eq!(
        serde_json::to_value(switched).unwrap(),
        json!({
            "from": { "minecraft": "1.20.1", "loader": "forge" },
            "to": { "minecraft": "1.21.1", "loader": "neoforge" },
            "change": "line",
            "loader_from": "47.3.0",
            "loader_to": "21.1.77",
        })
    );
}

#[test]
fn outcome_dto_names_the_instance_it_was_asked_for() {
    let outcome = SyncOutcome {
        version: version("Ver67890", "1.3.0", "2026-01-02T10:00:00Z"),
        history_id: "1767229200000".into(),
        loader_changed: true,
        backup_ids: vec!["1767229200000-pack".into(), "1767229200000-player".into()],
        unlinked: vec!["config/a.toml".into()],
        missing_assets: 0,
    };
    // 一个资源文件都没缺时整个不带 missing_assets 这个键。
    assert_eq!(
        serde_json::to_value(outcome_dto("樱花", outcome.clone())).unwrap(),
        json!({
            "instance_id": "樱花",
            "version": version_json("Ver67890", "1.3.0", "2026-01-02T10:00:00Z"),
            "history_id": "1767229200000",
            "loader_changed": true,
            "backup_ids": ["1767229200000-pack", "1767229200000-player"],
            "unlinked": ["config/a.toml"],
        })
    );
    let short = SyncOutcome {
        missing_assets: 12,
        ..outcome
    };
    assert_eq!(
        serde_json::to_value(outcome_dto("樱花", short)).unwrap()["missing_assets"],
        12
    );
}

#[test]
fn history_dto_keeps_every_list_and_both_loader_ends() {
    let item = |path: &str, provenance: Provenance| HistoryMod {
        path: path.to_owned(),
        project_id: Some("AANobbMI".into()),
        title: Some("Sodium".into()),
        provenance: Lenient::Known(provenance),
        extra: Default::default(),
    };
    let entry = HistoryEntry {
        id: "1767229200000".into(),
        at: 1_767_229_200_000,
        kind: Lenient::Known(HistoryKind::Revert),
        from: Some(version("Ver67890", "1.3.0", "2026-01-02T10:00:00Z")),
        to: version("Ver12345", "1.2.0", "2026-01-01T10:00:00Z"),
        minecraft_from: Some("1.21.1".into()),
        minecraft_to: Some("1.21.1".into()),
        loader_from: Some(fabric("0.16.14")),
        loader_to: Some(fabric("0.16.10")),
        added: vec![item("mods/a.jar", Provenance::Platform)],
        updated: vec![item("mods/b.jar", Provenance::Bundled)],
        removed: vec![item("mods/c.jar", Provenance::Unknown)],
        bundled_changed: vec!["config/pack.toml".into()],
        scripts_changed: 2,
        player_backed_up: vec!["mods/b.jar".into()],
        soft_kept: vec!["config/a.toml".into()],
        not_placed: vec!["tools/run.exe".into()],
        unlinked: vec!["config/b.toml".into()],
        disabled_maybe_reenabled: vec!["mods/d.jar".into()],
        backup_ids: vec!["1767229200000-pack".into()],
        update_notes: Some("修复了刷怪笼掉落".into()),
        extra: Default::default(),
    };
    let mod_json = |path: &str, provenance: &str| json!({ "path": path, "project_id": "AANobbMI", "title": "Sodium", "provenance": provenance });
    assert_eq!(
        serde_json::to_value(ModpackHistoryEntryDto::from(entry)).unwrap(),
        json!({
            "id": "1767229200000",
            "at": 1_767_229_200_000u64,
            "kind": "revert",
            "from": version_json("Ver67890", "1.3.0", "2026-01-02T10:00:00Z"),
            "to": version_json("Ver12345", "1.2.0", "2026-01-01T10:00:00Z"),
            "minecraft_from": "1.21.1",
            "minecraft_to": "1.21.1",
            "loader_from": { "kind": "fabric", "version": "0.16.14" },
            "loader_to": { "kind": "fabric", "version": "0.16.10" },
            "added": [mod_json("mods/a.jar", "platform")],
            "updated": [mod_json("mods/b.jar", "bundled")],
            "removed": [mod_json("mods/c.jar", "unknown")],
            "bundled_changed": ["config/pack.toml"],
            "scripts_changed": 2,
            "player_backed_up": ["mods/b.jar"],
            "soft_kept": ["config/a.toml"],
            "not_placed": ["tools/run.exe"],
            "unlinked": ["config/b.toml"],
            "disabled_maybe_reenabled": ["mods/d.jar"],
            "backup_ids": ["1767229200000-pack"],
            "update_notes": "修复了刷怪笼掉落",
        })
    );
}

/// mode、which、level 收字符串：认得的转成 core 的取值，认不出报 invalid_argument，detail 带入参名与原值。
#[test]
fn string_choices_parse_or_name_the_field_and_value() {
    assert_eq!(parse_finish_mode("complete").unwrap(), FinishMode::Complete);
    assert_eq!(parse_finish_mode("revert").unwrap(), FinishMode::Revert);
    assert_eq!(parse_backup_clear("pack").unwrap(), BackupClear::Pack);
    assert_eq!(parse_backup_clear("player").unwrap(), BackupClear::Player);
    assert_eq!(parse_backup_clear("all").unwrap(), BackupClear::All);
    assert_eq!(parse_follow_level("none").unwrap(), FollowLevel::None);
    assert_eq!(parse_follow_level("prompt").unwrap(), FollowLevel::Prompt);
    assert_eq!(parse_follow_level("auto").unwrap(), FollowLevel::Auto);

    let rejected = [
        ("mode", "resume", parse_finish_mode("resume").unwrap_err()),
        ("which", "All", parse_backup_clear("All").unwrap_err()),
        ("level", "notify", parse_follow_level("notify").unwrap_err()),
    ];
    for (field, raw, err) in rejected {
        assert_eq!(err.code, code::INVALID_ARGUMENT, "{field}");
        assert_eq!(
            err.detail,
            Some(json!({ "field": field, "value": raw })),
            "{field}"
        );
    }
}

/// 入参非法、实例名不能拼进路径时在登记任务之前报 invalid_argument：不占任务 id，也不占实例。
#[tokio::test]
async fn bad_arguments_are_rejected_before_registering() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_in(dir.path(), "http://127.0.0.1:9");
    let registry = TaskRegistry::default();
    let locks = InstanceLocks::default();
    let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
    let game_dir = current_game_dir(&facade).await;

    let update = |id: &'static str, version_id: &'static str, digest: &'static str| UpdateArgs {
        id,
        version_id,
        plan_digest: digest,
        confirmed: Vec::new(),
        choices: None,
    };
    for args in [
        update("樱花", " ", "d"),
        update("樱花", "Ver67890", ""),
        update("../樱花", "Ver67890", "d"),
    ] {
        let err = update_modpack_with(&facade, &registry, &locks, "u", &game_dir, args, &sink)
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT, "{err:?}");
    }
    for (id, backup_id) in [("樱花", "  "), ("..", "b")] {
        let err = rollback_modpack_with(
            &facade,
            &registry,
            &locks,
            "r",
            &game_dir,
            RollbackArgs {
                id,
                backup_id,
                allow_unlisted: None,
            },
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT, "{err:?}");
    }
    for (id, mode) in [("樱花", "resume"), ("..", "complete")] {
        let err =
            finish_modpack_update_with(&facade, &registry, &locks, "f", &game_dir, id, mode, &sink)
                .await
                .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT, "{err:?}");
    }
    for (id, version_id) in [("樱花", ""), ("..", "Ver67890")] {
        let err =
            plan_modpack_update_with(&facade, &registry, &locks, "p", id, version_id, None, &sink)
                .await
                .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT, "{err:?}");
    }
    let err = clear_modpack_backups_with(&facade, &locks, "樱花", "everything")
        .await
        .unwrap_err();
    assert_eq!(err.code, code::INVALID_ARGUMENT);
    let err = set_modpack_follow_level_with(&facade, &locks, "樱花", "off")
        .await
        .unwrap_err();
    assert_eq!(err.code, code::INVALID_ARGUMENT);

    for task_id in ["u", "r", "f", "p"] {
        assert!(!registry.is_running(task_id), "{task_id}");
    }
    assert_eq!(locks.activity("樱花"), None);
}

/// 切换游戏目录之后重试：三个长任务都报 game_dir_changed，不登记任务、不占实例，当前目录里的同名实例一个字节不动。
#[tokio::test]
async fn a_changed_game_dir_is_refused_before_anything_runs() {
    let dir = tempfile::tempdir().unwrap();
    let facade = facade_in(dir.path(), "http://127.0.0.1:9");
    let current = dir.path().join(".minecraft");
    let instance = current.join("versions").join("樱花");
    std::fs::create_dir_all(instance.join("mods")).unwrap();
    write_pending_journal(&instance);
    let before = disk_state(&current);
    let elsewhere = tempfile::tempdir().unwrap();
    let expected = elsewhere.path().join(".minecraft").display().to_string();
    let registry = TaskRegistry::default();
    let locks = InstanceLocks::default();
    let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();

    let err = update_modpack_with(
        &facade,
        &registry,
        &locks,
        "u",
        &expected,
        UpdateArgs {
            id: "樱花",
            version_id: "Ver67890",
            plan_digest: "d",
            confirmed: Vec::new(),
            choices: None,
        },
        &sink,
    )
    .await
    .unwrap_err();
    assert_game_dir_changed(&err, &expected, &current);
    let err = rollback_modpack_with(
        &facade,
        &registry,
        &locks,
        "r",
        &expected,
        RollbackArgs {
            id: "樱花",
            backup_id: "1767229200000-pack",
            allow_unlisted: Some(true),
        },
        &sink,
    )
    .await
    .unwrap_err();
    assert_game_dir_changed(&err, &expected, &current);
    let err = finish_modpack_update_with(
        &facade, &registry, &locks, "f", &expected, "樱花", "revert", &sink,
    )
    .await
    .unwrap_err();
    assert_game_dir_changed(&err, &expected, &current);

    for task_id in ["u", "r", "f"] {
        assert!(!registry.is_running(task_id), "{task_id}");
    }
    assert_eq!(locks.activity("樱花"), None);
    assert_eq!(disk_state(&current), before);
}

/// 日志写下之前取消：主体不理会取消、一直不结束，等满宽限期后在期限内以 cancelled 返回。
/// 用暂停的时钟计时：量的是宽限期本身，机器负载高时墙钟会把余量吃掉。
#[tokio::test(start_paused = true)]
async fn cancelling_before_the_journal_returns_within_the_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join(store::SYNC_JOURNAL_FILE);
    let registry = TaskRegistry::default();
    let task = registry.register("u").unwrap();
    let cancel = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(registry.cancel("u"));
        tokio::time::Instant::now()
    };
    let committed = AtomicBool::new(false);
    let (outcome, cancelled_at) = tokio::join!(
        run_until_applied(
            &task,
            &journal,
            &committed,
            std::future::pending::<Result<(), CommandError>>()
        ),
        cancel
    );
    let waited = cancelled_at.elapsed();
    assert!(
        waited >= CANCEL_GRACE && waited < CANCEL_DEADLINE,
        "{waited:?}"
    );
    assert!(outcome.unwrap_err().is_cancelled());
}

/// 日志写下之前，取消之后才出现的失败是取消造成的，报 cancelled。
#[tokio::test]
async fn a_failure_after_cancelling_before_the_journal_reports_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join(store::SYNC_JOURNAL_FILE);
    let registry = TaskRegistry::default();
    let task = registry.register("u").unwrap();
    let token = task.token().clone();
    let work = async move {
        token.cancelled().await;
        Err::<(), _>(CommandError::new(code::IO, "下载被打断"))
    };
    let cancel = async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        registry.cancel("u");
    };
    let committed = AtomicBool::new(false);
    let (outcome, ()) = tokio::join!(run_until_applied(&task, &journal, &committed, work), cancel);
    assert!(outcome.unwrap_err().is_cancelled());
}

/// 日志写下之后取消：主体比宽限期跑得久也等它做完，成功照常返回。
#[tokio::test]
async fn cancelling_after_the_journal_waits_for_the_work_to_finish() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join(store::SYNC_JOURNAL_FILE);
    let written = tokio::sync::Notify::new();
    let registry = TaskRegistry::default();
    let task = registry.register("u").unwrap();
    let committed = AtomicBool::new(false);
    let work = async {
        tokio::fs::write(&journal, b"{}").await.unwrap();
        committed.store(true, Ordering::Release);
        written.notify_one();
        tokio::time::sleep(CANCEL_DEADLINE + Duration::from_millis(300)).await;
        tokio::fs::remove_file(&journal).await.unwrap();
        Ok::<_, CommandError>("Ver67890")
    };
    let cancel = async {
        written.notified().await;
        assert!(registry.cancel("u"));
    };
    let started = Instant::now();
    let (outcome, ()) = tokio::join!(run_until_applied(&task, &journal, &committed, work), cancel);
    assert_eq!(outcome.unwrap(), "Ver67890");
    assert!(started.elapsed() >= CANCEL_DEADLINE);
}

/// 日志写下之后失败：报失败本身，不改报 cancelled，日志留着等处理中断的命令收尾。
#[tokio::test]
async fn a_failure_after_the_journal_keeps_its_own_code() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join(store::SYNC_JOURNAL_FILE);
    let written = tokio::sync::Notify::new();
    let registry = TaskRegistry::default();
    let task = registry.register("u").unwrap();
    let committed = AtomicBool::new(false);
    let work = async {
        tokio::fs::write(&journal, b"{}").await.unwrap();
        committed.store(true, Ordering::Release);
        written.notify_one();
        tokio::time::sleep(Duration::from_millis(100)).await;
        Err::<(), _>(CommandError::new(code::IO, "改名失败"))
    };
    let cancel = async {
        written.notified().await;
        registry.cancel("u");
    };
    let (outcome, ()) = tokio::join!(run_until_applied(&task, &journal, &committed, work), cancel);
    assert_eq!(outcome.unwrap_err().code, code::IO);
    assert!(journal.is_file());
}

/// 日志已写下并在收尾里删掉，但后续轮换备份或写订阅仍在跑：此时取消仍等收尾做完并返回真实结果。
#[tokio::test]
async fn cancelling_during_post_journal_cleanup_still_waits_for_work_to_finish() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join(store::SYNC_JOURNAL_FILE);
    let entered_cleanup = tokio::sync::Notify::new();
    let registry = TaskRegistry::default();
    let task = registry.register("u").unwrap();
    let committed = AtomicBool::new(false);
    let work = async {
        tokio::fs::write(&journal, b"{}").await.unwrap();
        committed.store(true, Ordering::Release);
        // settle_journal 删掉应用日志，随后进入轮换备份等收尾阶段。
        tokio::fs::remove_file(&journal).await.unwrap();
        entered_cleanup.notify_one();
        tokio::time::sleep(CANCEL_DEADLINE + Duration::from_millis(300)).await;
        Ok::<_, CommandError>("Ver67890")
    };
    let cancel = async {
        entered_cleanup.notified().await;
        assert!(registry.cancel("u"));
    };
    let started = Instant::now();
    let (outcome, ()) = tokio::join!(run_until_applied(&task, &journal, &committed, work), cancel);
    assert_eq!(outcome.unwrap(), "Ver67890");
    assert!(started.elapsed() >= CANCEL_DEADLINE);
}

/// 日志删掉后的收尾阶段遇到 IO 错误且同时已收到取消：仍报真实错误码，不能改报 cancelled。
#[tokio::test]
async fn a_failure_during_post_journal_cleanup_keeps_its_own_code() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join(store::SYNC_JOURNAL_FILE);
    let entered_cleanup = tokio::sync::Notify::new();
    let registry = TaskRegistry::default();
    let task = registry.register("u").unwrap();
    let committed = AtomicBool::new(false);
    let work = async {
        tokio::fs::write(&journal, b"{}").await.unwrap();
        committed.store(true, Ordering::Release);
        tokio::fs::remove_file(&journal).await.unwrap();
        entered_cleanup.notify_one();
        tokio::time::sleep(Duration::from_millis(50)).await;
        Err::<(), _>(CommandError::new(code::IO, "轮换备份失败"))
    };
    let cancel = async {
        entered_cleanup.notified().await;
        registry.cancel("u");
    };
    let (outcome, ()) = tokio::join!(run_until_applied(&task, &journal, &committed, work), cancel);
    assert_eq!(outcome.unwrap_err().code, code::IO);
}

/// 走 core 就地更新引擎的用例：实例要是从 Modrinth 导入的样子。
mod with_engine {
    use super::*;
    use crate::commands::instances::rename_instance_with;
    use crate::commands::mods::set_mod_enabled_with;
    use petalfall_core::pack_sync::store::{
        BackupClass, BackupOrigin, BackupRecord, SyncState, SYNC_BACKUP_FORMAT, SYNC_STATE_FORMAT,
    };
    use petalfall_core::InstanceModpack;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn modpack(version_id: &str, version: &str) -> InstanceModpack {
        serde_json::from_value(json!({
            "schema": 1,
            "format": "modrinth",
            "platform": "modrinth",
            "project_id": "Sakura01",
            "version_id": version_id,
            "name": "樱花整合包",
            "version": version,
            "minecraft": "1.21.1",
            "loader": { "kind": "fabric", "version": "0.16.10" },
            "remote_files": 0,
            "override_files": 0,
            "installed_at": 1_767_225_600u64,
        }))
        .unwrap()
    }

    /// 游戏目录里一个从 Modrinth 导入的实例：版本 JSON、mods/（有它就强制隔离）与整合包记录。
    fn pack_instance(game_dir: &Path, id: &str, info: &InstanceModpack) -> PathBuf {
        let dir = game_dir.join("versions").join(id);
        std::fs::create_dir_all(dir.join("mods")).unwrap();
        std::fs::write(dir.join("mods").join("a.jar"), b"PK").unwrap();
        std::fs::write(
            dir.join(format!("{id}.json")),
            json!({ "id": id, "type": "release", "mainClass": "M" }).to_string(),
        )
        .unwrap();
        let meta = store::meta_dir(&dir);
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(
            meta.join("modpack.json"),
            serde_json::to_vec_pretty(info).unwrap(),
        )
        .unwrap();
        dir
    }

    /// 更新在等平台回话时实例以「安装」占着：启动、改名、改 Mod 都报 instance_busy。取消后在期限内以 cancelled
    /// 返回，实例目录一个字节没动，占用随之放开。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_update_holds_the_instance_and_cancels_in_time() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let facade = Arc::new(facade_in(dir.path(), &server.uri()));
        let game_dir = current_game_dir(&facade).await;
        let instance = pack_instance(Path::new(&game_dir), "樱花", &modpack("Ver12345", "1.2.0"));
        let before = disk_state(&instance);
        let registry = Arc::new(TaskRegistry::default());
        let locks = InstanceLocks::default();

        let update = tokio::spawn({
            let (facade, registry, locks, game_dir) = (
                facade.clone(),
                registry.clone(),
                locks.clone(),
                game_dir.clone(),
            );
            async move {
                let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
                update_modpack_with(
                    &facade,
                    &registry,
                    &locks,
                    "sync-1",
                    &game_dir,
                    UpdateArgs {
                        id: "樱花",
                        version_id: "Ver67890",
                        plan_digest: "d",
                        confirmed: Vec::new(),
                        choices: None,
                    },
                    &sink,
                )
                .await
            }
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while locks.activity("樱花") != Some(InstanceActivity::Installing) {
            assert!(Instant::now() < deadline, "更新没有占住实例");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let err = locks
            .in_dir(Path::new(&game_dir))
            .acquire("樱花", InstanceActivity::Launching)
            .err()
            .unwrap();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        assert_eq!(err.detail.unwrap()["activity"], json!("installing"));
        let err = rename_instance_with(&facade, &locks, "樱花", "改名")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);
        let err = set_mod_enabled_with(&facade, &locks, "樱花", "a.jar", false)
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INSTANCE_BUSY);

        let cancelled_at = Instant::now();
        assert!(registry.cancel("sync-1"));
        let err = update.await.unwrap().unwrap_err();
        assert!(
            cancelled_at.elapsed() < CANCEL_DEADLINE,
            "{:?}",
            cancelled_at.elapsed()
        );
        assert!(err.is_cancelled(), "{err:?}");
        assert_eq!(disk_state(&instance), before);
        assert_eq!(locks.activity("樱花"), None);
    }

    /// 带着没做完的更新：回到上一版与清备份都报 modpack_sync_pending，任务注销、占用放开。没有没做完的更新时处理
    /// 中断报 modpack_sync_nothing_pending。
    #[tokio::test]
    async fn a_pending_journal_decides_which_commands_may_run() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), "http://127.0.0.1:9");
        let game_dir = current_game_dir(&facade).await;
        let pending = pack_instance(Path::new(&game_dir), "樱花", &modpack("Ver12345", "1.2.0"));
        write_pending_journal(&pending);
        pack_instance(Path::new(&game_dir), "春日", &modpack("Ver12345", "1.2.0"));
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();

        let err = rollback_modpack_with(
            &facade,
            &registry,
            &locks,
            "r",
            &game_dir,
            RollbackArgs {
                id: "樱花",
                backup_id: "1767229200000-pack",
                allow_unlisted: Some(true),
            },
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::MODPACK_SYNC_PENDING, "{err:?}");
        assert_eq!(err.detail.unwrap()["id"], json!("樱花"));
        let err = clear_modpack_backups_with(&facade, &locks, "樱花", "all")
            .await
            .unwrap_err();
        assert_eq!(err.code, code::MODPACK_SYNC_PENDING, "{err:?}");

        let err = finish_modpack_update_with(
            &facade, &registry, &locks, "f", &game_dir, "春日", "complete", &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::MODPACK_SYNC_NOTHING_PENDING, "{err:?}");
        assert_eq!(err.detail.unwrap()["id"], json!("春日"));

        assert!(!registry.is_running("r"));
        assert!(!registry.is_running("f"));
        assert_eq!(locks.activity("樱花"), None);
        assert_eq!(locks.activity("春日"), None);
    }

    /// 带 allowUnlisted 回到上一版不问平台：备份里没有要换的文件时照样回到上一版，平台一个请求都没收到。
    #[tokio::test]
    async fn rolling_back_with_allow_unlisted_asks_the_platform_nothing() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        let game_dir = current_game_dir(&facade).await;
        let previous = modpack("Ver12345", "1.2.0");
        let instance = pack_instance(Path::new(&game_dir), "樱花", &modpack("Ver67890", "1.3.0"));
        let ledger = |at: VersionRef| SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                version: Some(at),
                loader: Some(fabric("0.16.10")),
                ..pack_record("0.16.10")
            },
            files: Vec::new(),
            extra: Default::default(),
        };
        let older = version("Ver12345", "1.2.0", "2026-01-01T10:00:00Z");
        store::save_state(
            &instance,
            &ledger(version("Ver67890", "1.3.0", "2026-01-02T10:00:00Z")),
        )
        .await
        .unwrap();
        store::save_backup_record(
            &instance,
            &BackupRecord {
                format: SYNC_BACKUP_FORMAT,
                backup_id: "1767229200000-pack".into(),
                update_id: "1767229200000".into(),
                class: Lenient::Known(BackupClass::Pack),
                origin: Lenient::Known(BackupOrigin::Update),
                created_at: 1_767_229_200_000,
                version: Some(older.clone()),
                replaced_by: Some("Ver67890".into()),
                files: Vec::new(),
                added: Vec::new(),
                ledger_before: Some(ledger(older)),
                modpack_before: Some(previous),
                instance_json_blob: None,
                filled_lines_before: Default::default(),
                extra: Default::default(),
            },
        )
        .await
        .unwrap();
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();

        let outcome = rollback_modpack_with(
            &facade,
            &registry,
            &locks,
            "r",
            &game_dir,
            RollbackArgs {
                id: "樱花",
                backup_id: "1767229200000-pack",
                allow_unlisted: Some(true),
            },
            &sink,
        )
        .await
        .unwrap();
        assert_eq!(outcome.instance_id, "樱花");
        assert_eq!(outcome.version.version_id, "Ver12345");
        assert!(server.received_requests().await.unwrap().is_empty());
        assert_eq!(locks.activity("樱花"), None);
    }

    /// 远程开关与吊销拦截：
    /// - `stop_apply` 拒绝计划、更新与续做 `complete`，放行回滚与续做 `revert`；
    /// - `stop_source(Modrinth)` 拒绝版本列表、计划与更新；
    /// - 目标版本命中吊销列表时拒绝更新与回滚。
    #[tokio::test]
    async fn kill_switches_and_revocations_gate_sync_commands() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        let game_dir = current_game_dir(&facade).await;
        let previous = modpack("Ver12345", "1.2.0");
        let instance = pack_instance(Path::new(&game_dir), "樱花", &modpack("Ver67890", "1.3.0"));
        let ledger = |at: VersionRef| SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                version: Some(at),
                loader: Some(fabric("0.16.10")),
                ..pack_record("0.16.10")
            },
            files: Vec::new(),
            extra: Default::default(),
        };
        let older = version("Ver12345", "1.2.0", "2026-01-01T10:00:00Z");
        store::save_state(
            &instance,
            &ledger(version("Ver67890", "1.3.0", "2026-01-02T10:00:00Z")),
        )
        .await
        .unwrap();
        store::save_backup_record(
            &instance,
            &BackupRecord {
                format: SYNC_BACKUP_FORMAT,
                backup_id: "1767229200000-pack".into(),
                update_id: "1767229200000".into(),
                class: Lenient::Known(BackupClass::Pack),
                origin: Lenient::Known(BackupOrigin::Update),
                created_at: 1_767_229_200_000,
                version: Some(older.clone()),
                replaced_by: Some("Ver67890".into()),
                files: Vec::new(),
                added: Vec::new(),
                ledger_before: Some(ledger(older)),
                modpack_before: Some(previous),
                instance_json_blob: None,
                filled_lines_before: Default::default(),
                extra: Default::default(),
            },
        )
        .await
        .unwrap();

        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let ver = semver::Version::new(1, 0, 0);

        // 1. stop_apply 拒绝 plan / update / finish(complete)，放行 rollback。
        let stop_apply = RevocationState::with_list(
            petalfall_core::RevocationList {
                serial: 1,
                issued_at: "2026-12-20T00:00:00Z".into(),
                projects: Vec::new(),
                versions: Vec::new(),
                hashes: Vec::new(),
                signer_keys: Vec::new(),
                switches: vec![petalfall_core::RevocationKillSwitch {
                    level: petalfall_core::SwitchLevel::StopApply,
                    from: None,
                    to: None,
                }],
            },
            Some(1_700_000_000_000),
        );
        let plan_err = plan_modpack_update_with_revocations(
            &facade,
            &stop_apply,
            &ver,
            &registry,
            &locks,
            "p1",
            "樱花",
            "Ver99999",
            None,
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(plan_err.code, code::PACK_UPDATES_SUSPENDED);
        assert_eq!(
            plan_err.detail.unwrap(),
            json!({ "scope": "apply", "platform": null })
        );

        let update_err = update_modpack_with_revocations(
            &facade,
            &stop_apply,
            &ver,
            &registry,
            &locks,
            "u1",
            &game_dir,
            UpdateArgs {
                id: "樱花",
                version_id: "Ver99999",
                plan_digest: "digest",
                confirmed: Vec::new(),
                choices: None,
            },
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(update_err.code, code::PACK_UPDATES_SUSPENDED);

        let finish_err = finish_modpack_update_with_revocations(
            &facade,
            &stop_apply,
            &ver,
            &registry,
            &locks,
            "f1",
            &game_dir,
            "樱花",
            "complete",
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(finish_err.code, code::PACK_UPDATES_SUSPENDED);

        // stop_apply 生效时 finish(revert) 不被开关拦截（因当前无未完成日志而正常报 nothing_pending）。
        let revert_err = finish_modpack_update_with_revocations(
            &facade,
            &stop_apply,
            &ver,
            &registry,
            &locks,
            "f2",
            &game_dir,
            "樱花",
            "revert",
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(revert_err.code, code::MODPACK_SYNC_NOTHING_PENDING);

        // 2. stop_source(Modrinth) 拒绝 list_modpack_versions。
        let stop_modrinth = RevocationState::with_list(
            petalfall_core::RevocationList {
                serial: 2,
                issued_at: "2026-12-20T00:00:00Z".into(),
                projects: Vec::new(),
                versions: Vec::new(),
                hashes: Vec::new(),
                signer_keys: Vec::new(),
                switches: vec![petalfall_core::RevocationKillSwitch {
                    level: petalfall_core::SwitchLevel::StopSource(Platform::Modrinth),
                    from: None,
                    to: None,
                }],
            },
            Some(1_700_000_000_000),
        );
        let list_err = list_modpack_versions_with(&facade, &stop_modrinth, &ver, "樱花")
            .await
            .unwrap_err();
        assert_eq!(list_err.code, code::PACK_UPDATES_SUSPENDED);
        assert_eq!(
            list_err.detail.unwrap(),
            json!({ "scope": "source", "platform": "modrinth" })
        );

        // 3. 目标版本被吊销时拒绝更新与回滚。
        let revoked = RevocationState::with_list(
            petalfall_core::RevocationList {
                serial: 3,
                issued_at: "2026-12-20T00:00:00Z".into(),
                projects: Vec::new(),
                versions: vec![
                    petalfall_core::RevokedVersion {
                        platform: Platform::Modrinth,
                        project_id: "Sakura01".into(),
                        version_id: "Ver99999".into(),
                    },
                    petalfall_core::RevokedVersion {
                        platform: Platform::Modrinth,
                        project_id: "Sakura01".into(),
                        version_id: "Ver12345".into(),
                    },
                ],
                hashes: Vec::new(),
                signer_keys: Vec::new(),
                switches: Vec::new(),
            },
            Some(1_700_000_000_000),
        );
        let update_revoked = update_modpack_with_revocations(
            &facade,
            &revoked,
            &ver,
            &registry,
            &locks,
            "u2",
            &game_dir,
            UpdateArgs {
                id: "樱花",
                version_id: "Ver99999",
                plan_digest: "digest",
                confirmed: Vec::new(),
                choices: None,
            },
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(update_revoked.code, code::PACK_REVOKED);
        assert_eq!(
            update_revoked.detail.unwrap(),
            json!({ "id": "樱花", "scope": "version" })
        );

        let rollback_revoked = rollback_modpack_with_revocations(
            &facade,
            &revoked,
            &registry,
            &locks,
            "r1",
            &game_dir,
            RollbackArgs {
                id: "樱花",
                backup_id: "1767229200000-pack",
                allow_unlisted: Some(true),
            },
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(rollback_revoked.code, code::PACK_REVOKED);
        assert_eq!(
            rollback_revoked.detail.unwrap(),
            json!({ "id": "樱花", "scope": "version" })
        );

        // 4. stop_apply 生效但回滚目标未吊销时，回滚照常放行成功。
        let rollback_ok = rollback_modpack_with_revocations(
            &facade,
            &stop_apply,
            &registry,
            &locks,
            "r2",
            &game_dir,
            RollbackArgs {
                id: "樱花",
                backup_id: "1767229200000-pack",
                allow_unlisted: Some(true),
            },
            &sink,
        )
        .await
        .unwrap();
        assert_eq!(rollback_ok.version.version_id, "Ver12345");
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    /// 文件级吊销（`hashes`）全链路拦截：
    /// - 备份账本含被吊销非 `kept_away` 文件时拒绝 `rollback_modpack`（`scope: "file"`）；
    /// - 中断日志 `ledger_after` 含被吊销文件时拒绝 `finish_modpack_update(complete)`，仍允许 `revert`；
    /// - `plan_modpack_update` 目标清单含被吊销 `sha1`（仅在 `file.pack`）时直接拒绝。
    #[tokio::test]
    async fn file_hash_revocation_blocks_plan_rollback_and_finish_complete() {
        let bad_sha1 = "de".repeat(20);
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        let game_dir = current_game_dir(&facade).await;
        let previous = modpack("Ver12345", "1.2.0");
        let instance = pack_instance(Path::new(&game_dir), "樱花", &modpack("Ver67890", "1.3.0"));
        let older = version("Ver12345", "1.2.0", "2026-01-01T10:00:00Z");
        let current = version("Ver67890", "1.3.0", "2026-01-02T10:00:00Z");

        let bad_file = petalfall_core::pack_sync::store::LedgerFile {
            path: "mods/bad.jar".into(),
            origin: Lenient::Known(petalfall_core::pack_sync::store::FileOrigin::Remote),
            policy: Lenient::Known(petalfall_core::pack_sync::policy::FilePolicy::Managed),
            pack: petalfall_core::pack_sync::hash::Checksum::sha1(&bad_sha1),
            pack_size: 16,
            written: petalfall_core::pack_sync::hash::Checksum::sha1(&bad_sha1),
            size: 16,
            mtime_ms: None,
            sha512: None,
            sha1: None,
            provenance: Lenient::Known(Provenance::Platform),
            project_id: None,
            version_id: None,
            from_version: Some("Ver12345".into()),
            kept_away: false,
            extra: Default::default(),
        };
        let current_ledger = SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                version: Some(current),
                loader: Some(fabric("0.16.10")),
                ..pack_record("0.16.10")
            },
            files: Vec::new(),
            extra: Default::default(),
        };
        let older_ledger = SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                version: Some(older.clone()),
                loader: Some(fabric("0.16.10")),
                ..pack_record("0.16.10")
            },
            files: vec![bad_file.clone()],
            extra: Default::default(),
        };
        store::save_state(&instance, &current_ledger).await.unwrap();
        store::save_backup_record(
            &instance,
            &BackupRecord {
                format: SYNC_BACKUP_FORMAT,
                backup_id: "1767229200000-pack".into(),
                update_id: "1767229200000".into(),
                class: Lenient::Known(BackupClass::Pack),
                origin: Lenient::Known(BackupOrigin::Update),
                created_at: 1_767_229_200_000,
                version: Some(older),
                replaced_by: Some("Ver67890".into()),
                files: Vec::new(),
                added: Vec::new(),
                ledger_before: Some(older_ledger),
                modpack_before: Some(previous.clone()),
                instance_json_blob: None,
                filled_lines_before: Default::default(),
                extra: Default::default(),
            },
        )
        .await
        .unwrap();

        let file_revoked = RevocationState::with_list(
            petalfall_core::RevocationList {
                serial: 10,
                issued_at: "2026-12-20T00:00:00Z".into(),
                projects: Vec::new(),
                versions: Vec::new(),
                hashes: vec![petalfall_core::RevokedHash {
                    sha1: Some(bad_sha1.clone()),
                    sha512: None,
                }],
                signer_keys: Vec::new(),
                switches: Vec::new(),
            },
            Some(1_700_000_000_000),
        );
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel::<CoreEvent>();
        let ver = semver::Version::new(1, 0, 0);

        // 1. 回滚备份账本含被吊销文件 -> 拒收 pack_revoked(scope="file")。
        let rb_err = rollback_modpack_with_revocations(
            &facade,
            &file_revoked,
            &registry,
            &locks,
            "rb-file",
            &game_dir,
            RollbackArgs {
                id: "樱花",
                backup_id: "1767229200000-pack",
                allow_unlisted: Some(true),
            },
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(rb_err.code, code::PACK_REVOKED);
        assert_eq!(
            rb_err.detail.unwrap(),
            json!({ "id": "樱花", "scope": "file" })
        );

        // 2. 写入含被吊销文件的待续做日志：complete 被拒（scope="file"），revert 仍放行。
        write_pending_journal(&instance);
        let mut journal = store::load_journal(&instance).await.unwrap().unwrap();
        journal.ledger_after.files.push(bad_file);
        store::save_journal(&instance, &journal).await.unwrap();

        let complete_err = finish_modpack_update_with_revocations(
            &facade,
            &file_revoked,
            &ver,
            &registry,
            &locks,
            "fin-complete",
            &game_dir,
            "樱花",
            "complete",
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(complete_err.code, code::PACK_REVOKED);
        assert_eq!(
            complete_err.detail.unwrap(),
            json!({ "id": "樱花", "scope": "file" })
        );

        // 撤回日志不受吊销拦截（可正常移回）。
        let revert_res = finish_modpack_update_with_revocations(
            &facade,
            &file_revoked,
            &ver,
            &registry,
            &locks,
            "fin-revert",
            &game_dir,
            "樱花",
            "revert",
            &sink,
        )
        .await;
        assert!(
            revert_res
                .as_ref()
                .err()
                .is_none_or(|err| err.code != code::PACK_REVOKED),
            "finish(revert) 不应被文件吊销拦截: {revert_res:?}"
        );

        // 3. plan_modpack_update 目标清单含被吊销 sha1（仅存于 file.pack）-> 拒收 pack_revoked(scope="file")。
        let _ = store::remove_journal(&instance).await;
        let pack_bytes = {
            use std::io::Write;
            let mut cursor = std::io::Cursor::new(Vec::new());
            {
                let mut writer = zip::ZipWriter::new(&mut cursor);
                let options = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored);
                writer.start_file("modrinth.index.json", options).unwrap();
                writer
                    .write_all(
                        json!({
                            "formatVersion": 1,
                            "game": "minecraft",
                            "versionId": "1.4.0",
                            "name": "樱花",
                            "dependencies": {
                                "minecraft": "1.21.1",
                                "fabric-loader": "0.16.10"
                            },
                            "files": [{
                                "path": "mods/revoked.jar",
                                "hashes": { "sha1": bad_sha1, "sha512": "33".repeat(64) },
                                "downloads": ["https://cdn.modrinth.com/data/x/versions/y/revoked.jar"],
                                "fileSize": 64
                            }]
                        })
                        .to_string()
                        .as_bytes(),
                    )
                    .unwrap();
                writer.finish().unwrap();
            }
            cursor.into_inner()
        };
        let pack_sha1 = petalfall_core::pack_sync::hash::checksum_bytes(
            &pack_bytes,
            petalfall_core::pack_sync::hash::ChecksumAlgo::Sha1,
        )
        .as_str()
        .strip_prefix("sha1:")
        .unwrap()
        .to_owned();
        let pack_sha512 = petalfall_core::pack_sync::hash::checksum_bytes(
            &pack_bytes,
            petalfall_core::pack_sync::hash::ChecksumAlgo::Sha512,
        )
        .as_str()
        .strip_prefix("sha512:")
        .unwrap()
        .to_owned();
        let pack_url = format!("{}/pack-1.4.0.mrpack", server.uri());
        Mock::given(method("HEAD"))
            .and(wiremock::matchers::path("/pack-1.4.0.mrpack"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("accept-ranges", "bytes")
                    .insert_header("content-length", pack_bytes.len().to_string()),
            )
            .mount(&server)
            .await;
        let bytes_for_range = pack_bytes.clone();
        Mock::given(method("GET"))
            .and(wiremock::matchers::path("/pack-1.4.0.mrpack"))
            .respond_with(move |req: &wiremock::Request| {
                let total = bytes_for_range.len();
                if let Some(spec) = req
                    .headers
                    .get("range")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|raw| raw.strip_prefix("bytes="))
                {
                    if let Some((start_s, end_s)) = spec.split_once('-') {
                        let (start, end) = if start_s.is_empty() {
                            let suffix: usize = end_s.parse().unwrap_or(total).min(total);
                            (total.saturating_sub(suffix), total.saturating_sub(1))
                        } else {
                            let s: usize = start_s.parse().unwrap_or(0);
                            let e: usize = end_s
                                .parse()
                                .unwrap_or_else(|_| total.saturating_sub(1))
                                .min(total.saturating_sub(1));
                            (s, e)
                        };
                        if start <= end && end < total {
                            return ResponseTemplate::new(206)
                                .insert_header(
                                    "content-range",
                                    format!("bytes {start}-{end}/{total}"),
                                )
                                .set_body_bytes(bytes_for_range[start..=end].to_vec());
                        }
                    }
                }
                ResponseTemplate::new(200)
                    .insert_header("accept-ranges", "bytes")
                    .set_body_bytes(bytes_for_range.clone())
            })
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(wiremock::matchers::path("/version/Ver77777"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "Ver77777",
                "project_id": "Sakura01",
                "name": "樱花 1.4.0",
                "version_number": "1.4.0",
                "version_type": "release",
                "status": "listed",
                "date_published": "2026-01-03T10:00:00Z",
                "game_versions": ["1.21.1"],
                "loaders": ["fabric"],
                "files": [{
                    "hashes": { "sha1": pack_sha1, "sha512": pack_sha512 },
                    "url": pack_url,
                    "filename": "pack-1.4.0.mrpack",
                    "primary": true,
                    "size": pack_bytes.len()
                }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(wiremock::matchers::path("/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&server)
            .await;
        let plan_err = plan_modpack_update_with_revocations(
            &facade,
            &file_revoked,
            &ver,
            &registry,
            &locks,
            "plan-file",
            "樱花",
            "Ver77777",
            None,
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(plan_err.code, code::PACK_REVOKED);
        assert_eq!(
            plan_err.detail.unwrap(),
            json!({ "id": "樱花", "scope": "file" })
        );
    }

    #[tokio::test]
    async fn mixed_modpack_and_signed_instance_still_blocks_revoked_signer() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path(), &server.uri());
        let game_dir = current_game_dir(&facade).await;
        // 同目录同时存在未吊销平台 modpack.json 与已吊销签名档 pack-sync-signed.json。
        let instance = pack_instance(
            Path::new(&game_dir),
            "混装包",
            &modpack("Ver12345", "1.0.0"),
        );
        let revoked_signer = petalfall_base::minisign::SignerKey::from_base64(
            "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3",
        )
        .unwrap();
        let meta = instance.join(".petalfall");
        std::fs::create_dir_all(&meta).unwrap();
        let binding = petalfall_core::pack_signed::SignedBinding {
            schema: petalfall_core::pack_signed::BINDING_SCHEMA,
            manifest_url: "https://pack.example.org/manifest.json".into(),
            signer: revoked_signer.as_base64().to_owned(),
            epoch: 1,
            next_key: None,
            backup_keys: Vec::new(),
            mode: petalfall_core::pack_signed::SignedMode::Auto,
            groups: Vec::new(),
            known_groups: Vec::new(),
            confirmed_hosts: Vec::new(),
            allow_lan: false,
            paused: false,
            applied: None,
            recommended_memory_mb: None,
            java_major: None,
            subscribed_at: 1_767_225_600,
            checked_at_ms: None,
        };
        std::fs::write(
            meta.join(petalfall_core::pack_signed::BINDING_FILE),
            serde_json::to_vec_pretty(&binding).unwrap(),
        )
        .unwrap();

        let revoked = RevocationState::with_list(
            petalfall_core::RevocationList {
                serial: 1,
                issued_at: "2026-06-01T00:00:00Z".into(),
                projects: Vec::new(),
                versions: Vec::new(),
                hashes: Vec::new(),
                signer_keys: vec![revoked_signer],
                switches: Vec::new(),
            },
            Some(1_700_000_000_000),
        );
        let registry = TaskRegistry::default();
        let locks = InstanceLocks::default();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ver = semver::Version::new(1, 0, 0);

        let plan_err = plan_modpack_update_with_revocations(
            &facade,
            &revoked,
            &ver,
            &registry,
            &locks,
            "p-mix",
            "混装包",
            "signed-1-1",
            None,
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(plan_err.code, code::PACK_REVOKED);
        assert_eq!(
            plan_err.detail.unwrap(),
            json!({ "id": "混装包", "scope": "signer" })
        );

        let update_err = update_modpack_with_revocations(
            &facade,
            &revoked,
            &ver,
            &registry,
            &locks,
            "u-mix",
            &game_dir,
            UpdateArgs {
                id: "混装包",
                version_id: "signed-1-1",
                plan_digest: "digest",
                confirmed: Vec::new(),
                choices: None,
            },
            &sink,
        )
        .await
        .unwrap_err();
        assert_eq!(update_err.code, code::PACK_REVOKED);
        assert_eq!(
            update_err.detail.unwrap(),
            json!({ "id": "混装包", "scope": "signer" })
        );
    }
}
