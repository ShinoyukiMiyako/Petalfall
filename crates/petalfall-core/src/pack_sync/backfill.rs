//! 补账：导入时还没有账本的老实例，第一次计划时对着当初导入的那一版逐个比盘，算出账本。
//!
//! 只看那一版整合包里有的文件，账本外的文件不碰、不记。每个文件的「应有值」是落樱导入时会写下的样子：改写集合里
//! 改过的取改写之后的校验值，其余取整合包声明的。盘上与应有值相同的记为没改过；不同的同样以应有值为基线入账，
//! 之后的计划据此按「玩家改过」处理；盘上没有的列出来，由玩家选补回还是保持不要。

use std::collections::HashSet;

use super::hash::Checksum;
use super::model::{
    BackfillReport, DesiredFile, DesiredState, DiskFile, DiskSnapshot, FileFetch, PathKey,
    PlanChoices, Rewrite,
};
use super::store::{
    Established, HashSource, LedgerFile, Lenient, PackRecord, Provenance, SYNC_STATE_FORMAT,
    SyncState,
};

pub fn backfill(
    desired_old: &DesiredState,
    disk: &DiskSnapshot,
    choices: &PlanChoices,
    now: u64,
) -> (SyncState, BackfillReport) {
    let kept_away: HashSet<PathKey> = choices
        .keep_missing
        .iter()
        .map(|path| PathKey::of(path))
        .collect();
    let mut report = BackfillReport {
        version: desired_old.version.clone(),
        unmodified: 0,
        modified: Vec::new(),
        missing: Vec::new(),
    };
    let mut files = Vec::with_capacity(desired_old.files.len());
    for desired in &desired_old.files {
        // 导入时就删掉了（改写后为空的 options.txt）：盘上即使有，也是玩家或游戏自己写的，不归整合包。
        let Some((expected, expected_size)) = expected_of(desired) else {
            continue;
        };
        let found = disk.files.get(&desired.key);
        let state = match found {
            Some(found) if found.checksum == expected && found.size == expected_size => {
                report.unmodified += 1;
                OnDisk::Unmodified(found)
            }
            Some(found) => {
                report.modified.push(found.path.clone());
                OnDisk::Modified(found)
            }
            None => {
                report.missing.push(desired.path.as_str().to_owned());
                OnDisk::Missing
            }
        };
        files.push(ledger_file(
            desired_old,
            desired,
            expected,
            expected_size,
            &state,
            &kept_away,
        ));
    }
    let state = SyncState {
        format: SYNC_STATE_FORMAT,
        established: Lenient::Known(Established::Backfill),
        established_at: now,
        pack: PackRecord {
            platform: desired_old.binding.as_ref().map(|b| b.platform),
            project_id: desired_old.binding.as_ref().map(|b| b.project_id.clone()),
            version: Some(desired_old.version.clone()),
            sha512: desired_old.pack.sha512.clone(),
            size: Some(desired_old.pack.size),
            // 当初导入的那份包没有留下，只能信平台此刻给的校验值。
            hash_source: Lenient::Known(HashSource::PlatformNow),
            minecraft: desired_old.minecraft.clone(),
            loader: desired_old.loader.clone(),
            extra: Default::default(),
        },
        files,
        extra: Default::default(),
    };
    (state, report)
}

enum OnDisk<'a> {
    Unmodified(&'a DiskFile),
    Modified(&'a DiskFile),
    Missing,
}

/// 落樱导入时写下的样子；改写后被删掉的为 None。
fn expected_of(desired: &DesiredFile) -> Option<(Checksum, u64)> {
    match &desired.rewrite {
        Some(Rewrite::Removed) => None,
        Some(Rewrite::Changed { checksum, size }) => Some((checksum.clone(), *size)),
        Some(Rewrite::Same) | None => Some((desired.pack.clone(), desired.size)),
    }
}

fn ledger_file(
    desired_old: &DesiredState,
    desired: &DesiredFile,
    expected: Checksum,
    expected_size: u64,
    state: &OnDisk<'_>,
    kept_away: &HashSet<PathKey>,
) -> LedgerFile {
    let found = match state {
        OnDisk::Unmodified(found) | OnDisk::Modified(found) => Some(*found),
        OnDisk::Missing => None,
    };
    // 只给没改过的记修改时间：对盘的快路径在大小与修改时间都对上时直接取账本的 written，改过的文件若记了
    // 盘上的修改时间，同样大小的改动下次就会被当成没改过。
    let mtime_ms = match state {
        OnDisk::Unmodified(found) => found.mtime_ms,
        OnDisk::Modified(_) | OnDisk::Missing => None,
    };
    let sha1 = expected
        .as_str()
        .strip_prefix("sha1:")
        .map(str::to_owned)
        .or_else(|| match state {
            OnDisk::Unmodified(found) => found.sha1.clone(),
            OnDisk::Modified(_) | OnDisk::Missing => None,
        });
    let (provenance, project_id, version_id) = match &desired.fetch {
        FileFetch::CurseForge {
            project_id,
            file_id,
            ..
        } => (
            Lenient::Known(Provenance::Platform),
            Some(project_id.to_string()),
            Some(file_id.to_string()),
        ),
        FileFetch::Guarded {
            platform_verified, ..
        } => (
            Lenient::Known(if *platform_verified {
                Provenance::Platform
            } else {
                Provenance::Bundled
            }),
            None,
            None,
        ),
        // Modrinth 与覆盖文件的来源推到第一次更新时与新版本的文件一起批量反查。
        FileFetch::Remote { .. } | FileFetch::PackEntry(_) => {
            (Lenient::Known(Provenance::Unknown), None, None)
        }
    };
    LedgerFile {
        // 盘上有就照盘上的写法记，落盘时不改玩家那边的大小写。
        path: found.map_or_else(
            || desired.path.as_str().to_owned(),
            |found| found.path.clone(),
        ),
        origin: Lenient::Known(desired.origin),
        policy: Lenient::Known(desired.policy),
        pack: desired.pack.clone(),
        pack_size: desired.size,
        written: expected,
        size: expected_size,
        mtime_ms,
        sha512: desired.sha512.clone(),
        sha1,
        provenance,
        project_id,
        version_id,
        from_version: Some(desired_old.version.version_id.clone()),
        kept_away: matches!(state, OnDisk::Missing) && kept_away.contains(&desired.key),
        extra: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack_sync::hash::{ChecksumAlgo, checksum_bytes};
    use crate::pack_sync::model::{Binding, FileFetch, PackFile, VersionRef};
    use crate::pack_sync::policy::{FilePolicy, policy_for};
    use crate::pack_sync::store::{FileOrigin, SYNC_STATE_FILE, load_state, meta_dir, save_state};
    use petalfall_modpack::{OverrideEntry, PackLoader, PackLoaderKind, SafeRelativePath};
    use petalfall_modplatform::Platform;

    const NOW: u64 = 1_764_000_000_000;
    const SHA512: &str = "ab";

    fn version() -> VersionRef {
        VersionRef {
            version_id: "OldVer01".into(),
            version_number: Some("1.0.0".into()),
            name: Some("Petal Pack 1.0.0".into()),
            published_at: Some("2025-01-01T00:00:00Z".into()),
        }
    }

    /// 清单里的远程文件：按 sha1 记。
    fn remote(path: &str, bytes: &[u8]) -> DesiredFile {
        DesiredFile {
            key: PathKey::of(path),
            path: SafeRelativePath::new(path).unwrap(),
            origin: FileOrigin::Remote,
            policy: policy_for(path),
            pack: checksum_bytes(bytes, ChecksumAlgo::Sha1),
            size: bytes.len() as u64,
            sha512: Some(SHA512.repeat(64)),
            fetch: FileFetch::Remote {
                urls: vec![format!("https://cdn.modrinth.com/data/x/{path}")],
            },
            optional: false,
            rewrite: None,
        }
    }

    /// 包里的覆盖文件：按 crc32 记。
    fn override_file(path: &str, bytes: &[u8], rewrite: Option<Rewrite>) -> DesiredFile {
        DesiredFile {
            key: PathKey::of(path),
            path: SafeRelativePath::new(path).unwrap(),
            origin: FileOrigin::Override,
            policy: policy_for(path),
            pack: checksum_bytes(bytes, ChecksumAlgo::Crc32),
            size: bytes.len() as u64,
            sha512: None,
            fetch: FileFetch::PackEntry(OverrideEntry {
                index: 0,
                entry_name: format!("overrides/{path}"),
                path: SafeRelativePath::new(path).unwrap(),
                size: bytes.len() as u64,
                crc32: crc32fast::hash(bytes),
            }),
            optional: false,
            rewrite,
        }
    }

    fn desired(mut files: Vec<DesiredFile>) -> DesiredState {
        files.sort_by(|a, b| a.key.cmp(&b.key));
        DesiredState {
            binding: Some(Binding {
                platform: Platform::Modrinth,
                project_id: "1KVo5zza".into(),
            }),
            signed: None,
            version: version(),
            pack: PackFile {
                url: "https://cdn.modrinth.com/data/1KVo5zza/versions/OldVer01/pack.mrpack".into(),
                file_name: "pack.mrpack".into(),
                sha1: Some("0123456789abcdef0123456789abcdef01234567".into()),
                sha512: Some("cd".repeat(64)),
                size: 4096,
                send_cdn_credential: false,
            },
            name: "Petal Pack".into(),
            minecraft: "1.20.1".into(),
            loader: Some(PackLoader {
                kind: PackLoaderKind::Fabric,
                version: "0.15.11".into(),
            }),
            recommended_ram_mb: None,
            source_format: None,
            files,
            remote_files: 0,
            override_files: 0,
        }
    }

    /// 盘上一个文件，校验值按与期望相同的算法算出。
    fn on_disk(path: &str, bytes: &[u8], algo: ChecksumAlgo) -> (PathKey, DiskFile) {
        (
            PathKey::of(path),
            DiskFile {
                path: path.into(),
                disabled: false,
                size: bytes.len() as u64,
                mtime_ms: Some(1_700_000_000_123),
                checksum: checksum_bytes(bytes, algo),
                sha1: None,
            },
        )
    }

    fn snapshot(files: Vec<(PathKey, DiskFile)>) -> DiskSnapshot {
        DiskSnapshot {
            files: files.into_iter().collect(),
            extra_mods: 0,
        }
    }

    fn entry<'a>(state: &'a SyncState, path: &str) -> &'a LedgerFile {
        state
            .files
            .iter()
            .find(|file| PathKey::of(&file.path) == PathKey::of(path))
            .unwrap_or_else(|| panic!("账本里应有 {path}"))
    }

    /// 盘上与整合包相同：记为没改过，written 取整合包的值，修改时间照盘上记，远程文件的 sha1 照清单记；
    /// 停用着、大小写不同的照盘上写法记，不另算改过。包记录取那一版与平台此刻的包校验值。
    #[test]
    fn files_matching_the_pack_are_recorded_as_unmodified() {
        let old = desired(vec![
            remote("mods/sodium.jar", b"sodium"),
            override_file("config/sodium.json", b"{\"a\":1}", None),
        ]);
        let (key, mut disabled) = on_disk("Mods/Sodium.jar", b"sodium", ChecksumAlgo::Sha1);
        disabled.disabled = true;
        let disk = snapshot(vec![
            (key, disabled),
            on_disk("config/sodium.json", b"{\"a\":1}", ChecksumAlgo::Crc32),
        ]);

        let (state, report) = backfill(&old, &disk, &PlanChoices::default(), NOW);

        assert_eq!(report.version, version());
        assert_eq!(report.unmodified, 2);
        assert!(report.modified.is_empty());
        assert!(report.missing.is_empty());

        let jar = entry(&state, "mods/sodium.jar");
        assert_eq!(jar.path, "Mods/Sodium.jar");
        assert_eq!(jar.origin, Lenient::Known(FileOrigin::Remote));
        assert_eq!(jar.policy, Lenient::Known(FilePolicy::Managed));
        assert_eq!(jar.pack, checksum_bytes(b"sodium", ChecksumAlgo::Sha1));
        assert_eq!(jar.written, jar.pack);
        assert_eq!((jar.pack_size, jar.size), (6, 6));
        assert_eq!(jar.mtime_ms, Some(1_700_000_000_123));
        assert_eq!(jar.sha1.as_deref(), jar.pack.as_str().strip_prefix("sha1:"));
        assert_eq!(jar.sha512, Some(SHA512.repeat(64)));
        assert_eq!(jar.provenance, Lenient::Known(Provenance::Unknown));
        assert_eq!(jar.from_version.as_deref(), Some("OldVer01"));
        assert!(!jar.kept_away);

        let config = entry(&state, "config/sodium.json");
        assert_eq!(
            config.written,
            checksum_bytes(b"{\"a\":1}", ChecksumAlgo::Crc32)
        );
        assert_eq!(config.sha1, None);
        assert_eq!(config.policy, Lenient::Known(FilePolicy::Soft));

        assert_eq!(state.format, SYNC_STATE_FORMAT);
        assert_eq!(state.established, Lenient::Known(Established::Backfill));
        assert_eq!(state.established_at, NOW);
        assert_eq!(
            state.pack,
            PackRecord {
                platform: Some(Platform::Modrinth),
                project_id: Some("1KVo5zza".into()),
                version: Some(version()),
                sha512: Some("cd".repeat(64)),
                size: Some(4096),
                hash_source: Lenient::Known(HashSource::PlatformNow),
                minecraft: "1.20.1".into(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: "0.15.11".into(),
                }),
                extra: Default::default(),
            }
        );
    }

    /// 盘上与整合包不同（内容不同，或同内容前缀但大小不同）：列为改过，written 仍以整合包的值为基线，不记修改时间，
    /// 以免对盘的快路径把它当成没改过。账本外的文件不入账。
    #[test]
    fn files_differing_from_the_pack_keep_the_pack_value_as_baseline() {
        let old = desired(vec![
            remote("mods/lithium.jar", b"lithium"),
            override_file("config/a.toml", b"x = 1", None),
        ]);
        let disk = snapshot(vec![
            on_disk("mods/lithium.jar", b"lithium-patched", ChecksumAlgo::Sha1),
            on_disk("config/a.toml", b"x = 2", ChecksumAlgo::Crc32),
            on_disk("mods/own.jar", b"mine", ChecksumAlgo::Sha1),
        ]);

        let (state, report) = backfill(&old, &disk, &PlanChoices::default(), NOW);

        assert_eq!(report.unmodified, 0);
        assert_eq!(report.modified, vec!["config/a.toml", "mods/lithium.jar"]);
        assert_eq!(state.files.len(), 2, "账本外的 mods/own.jar 不该入账");

        let jar = entry(&state, "mods/lithium.jar");
        assert_eq!(jar.written, checksum_bytes(b"lithium", ChecksumAlgo::Sha1));
        assert_eq!(jar.size, 7);
        assert_eq!(jar.mtime_ms, None);
        assert_eq!(
            jar.sha1.as_deref(),
            jar.written.as_str().strip_prefix("sha1:")
        );

        let config = entry(&state, "config/a.toml");
        assert_eq!(
            config.written,
            checksum_bytes(b"x = 1", ChecksumAlgo::Crc32)
        );
        assert_eq!(config.mtime_ms, None);
        assert_eq!(config.sha1, None);
    }

    /// 盘上没有的列进 missing（期望写法）；照样入账，只有选了「保持不要」的记 kept_away，选了补回与两边都没选的
    /// 一样照常入账。
    #[test]
    fn missing_files_are_listed_and_kept_away_only_when_chosen() {
        let old = desired(vec![
            remote("mods/a.jar", b"a"),
            remote("mods/b.jar", b"b"),
            remote("mods/c.jar", b"c"),
        ]);
        let choices = PlanChoices {
            restore_missing: vec!["mods/a.jar".into()],
            keep_missing: vec!["MODS/B.jar".into()],
            adopt_pack: Vec::new(),
        };

        let (state, report) = backfill(&old, &snapshot(Vec::new()), &choices, NOW);

        assert_eq!(
            report.missing,
            vec!["mods/a.jar", "mods/b.jar", "mods/c.jar"]
        );
        assert_eq!(report.unmodified, 0);
        assert!(report.modified.is_empty());
        let kept: Vec<(&str, bool)> = state
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.kept_away))
            .collect();
        assert_eq!(
            kept,
            vec![
                ("mods/a.jar", false),
                ("mods/b.jar", true),
                ("mods/c.jar", false)
            ]
        );
        for file in &state.files {
            assert_eq!(file.written, file.pack);
            assert_eq!(file.mtime_ms, None);
        }
    }

    /// 改写集合：应有值是改写之后的；盘上还是整合包原样的反而算改过；改写后被删掉的不入账、也不列为缺失。
    #[test]
    fn rewritten_files_are_compared_with_what_import_wrote() {
        let rewritten = b"fov:90\n";
        let changed = Rewrite::Changed {
            checksum: checksum_bytes(rewritten, ChecksumAlgo::Crc32),
            size: rewritten.len() as u64,
        };
        let old = desired(vec![
            override_file(
                "config/yosbr/options.txt",
                b"fov:90\nlang:en_us\n",
                Some(changed.clone()),
            ),
            override_file("config/b.json", b"{}", Some(Rewrite::Same)),
            override_file("options.txt", b"lang:en_us\n", Some(Rewrite::Removed)),
            override_file(
                "config/c/options.txt",
                b"lang:en_us\nfov:70\n",
                Some(changed),
            ),
        ]);
        let disk = snapshot(vec![
            on_disk("config/yosbr/options.txt", rewritten, ChecksumAlgo::Crc32),
            on_disk("config/b.json", b"{}", ChecksumAlgo::Crc32),
            // 游戏第一次启动时自己写的 options.txt：不归整合包。
            on_disk("options.txt", b"fov:100\n", ChecksumAlgo::Crc32),
            on_disk(
                "config/c/options.txt",
                b"lang:en_us\nfov:70\n",
                ChecksumAlgo::Crc32,
            ),
        ]);

        let (state, report) = backfill(&old, &disk, &PlanChoices::default(), NOW);

        assert_eq!(report.unmodified, 2);
        assert_eq!(report.modified, vec!["config/c/options.txt"]);
        assert!(report.missing.is_empty());
        assert!(
            state
                .files
                .iter()
                .all(|file| PathKey::of(&file.path) != PathKey::of("options.txt")),
            "改写后删掉的 options.txt 不该入账"
        );

        let yosbr = entry(&state, "config/yosbr/options.txt");
        assert_eq!(
            yosbr.written,
            checksum_bytes(rewritten, ChecksumAlgo::Crc32)
        );
        assert_eq!(yosbr.size, rewritten.len() as u64);
        assert_eq!(
            yosbr.pack,
            checksum_bytes(b"fov:90\nlang:en_us\n", ChecksumAlgo::Crc32)
        );
        assert_eq!(yosbr.pack_size, 18);
        assert_eq!(yosbr.mtime_ms, Some(1_700_000_000_123));

        let untouched = entry(&state, "config/b.json");
        assert_eq!(untouched.written, untouched.pack);

        let stale = entry(&state, "config/c/options.txt");
        assert_eq!(
            stale.written,
            checksum_bytes(rewritten, ChecksumAlgo::Crc32)
        );
        assert_eq!(stale.mtime_ms, None);
    }

    /// 补账得出的账本落盘读回不变，kept_away 写进文件。
    #[tokio::test]
    async fn kept_away_survives_saving_the_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let old = desired(vec![remote("mods/a.jar", b"a"), remote("mods/b.jar", b"b")]);
        let choices = PlanChoices {
            keep_missing: vec!["mods/a.jar".into()],
            ..PlanChoices::default()
        };
        let (state, _) = backfill(&old, &snapshot(Vec::new()), &choices, NOW);

        save_state(dir.path(), &state).await.unwrap();

        assert_eq!(load_state(dir.path()).await.unwrap(), Some(state));
        let raw: serde_json::Value = serde_json::from_slice(
            &std::fs::read(meta_dir(dir.path()).join(SYNC_STATE_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(raw["established"], "backfill");
        assert_eq!(raw["pack"]["hash_source"], "platform_now");
        assert_eq!(raw["files"][0]["kept_away"], true);
        assert!(raw["files"][1].get("kept_away").is_none());
    }
}
