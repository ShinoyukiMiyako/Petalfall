//! 续做：应用中途断掉留下的日志，逐步核对后做完或移回。
//!
//! 每一步先看此刻做到了哪里，做完的方向走 [`steps::forward`]，移回的方向倒序走 [`steps::backward`]，已经到位的跳过。
//! 目标处既不是应用前、也不是应用后的样子（两次核对都对不上，多半是中断之后被玩家改过）的那一步不碰，落点移出账本，
//! 记进更新记录的 `unlinked`。收尾中途再断掉时日志还在，下次从头核对一遍得到同样的结果，记录也不会重复追加。

use std::collections::HashSet;
use std::path::Path;

use super::apply::settle_journal;
use super::error::SyncError;
use super::model::{FinishMode, PathKey, PendingApply, SyncOutcome, VersionRef};
use super::policy::strip_disabled;
use super::steps::{self, INSTANCE_JSON_TARGET, StepContext, StepState};
use super::store::{
    self, ApplyJournal, HistoryEntry, HistoryKind, JournalKind, JournalStep, Lenient,
    SYNC_JOURNAL_FILE, SYNC_STATE_FILE,
};
use crate::error::{CoreError, Result};
use crate::modpack::{InstanceModpack, write_instance_modpack};

/// from、to 取日志的 from_version、to_version。
pub async fn pending_apply(version_dir: &Path) -> Result<Option<PendingApply>> {
    Ok(store::load_journal(version_dir)
        .await?
        .map(|journal| PendingApply {
            kind: journal.kind,
            from: journal.from_version,
            to: journal.to_version,
            created_at: journal.created_at,
        }))
}

pub async fn finish_journal(
    version_dir: &Path,
    instance_name: &str,
    mode: FinishMode,
    now: u64,
) -> Result<SyncOutcome> {
    let journal =
        store::load_journal(version_dir)
            .await?
            .ok_or_else(|| SyncError::NothingPending {
                id: instance_name.to_owned(),
            })?;
    let cx = StepContext {
        version_dir,
        instance_name,
    };
    match mode {
        FinishMode::Complete => complete(&cx, journal, now).await,
        FinishMode::Revert => revert(&cx, journal, now).await,
    }
}

/// 照日志做完：没做的与做了一半的往前走，再照应用的收尾写账本、modpack.json 与记录，删日志。
///
/// 日志里的 `ledger_after` 排日志时已经按要放进来的那份补齐（回到上一版的则是备份记着的那份账本），这里只去掉对不上
/// 的落点，不再按盘重算：回到上一版放回的玩家文件若按盘重算，会被记成整合包的原样。
async fn complete(cx: &StepContext<'_>, journal: ApplyJournal, now: u64) -> Result<SyncOutcome> {
    let mut diverged = Vec::new();
    for step in &journal.steps {
        match steps::step_state(cx, step).await? {
            StepState::NotStarted | StepState::Halfway => steps::forward(cx, step).await?,
            StepState::Done => {}
            StepState::Diverged => diverged.push(step),
        }
    }
    let dropped = dropped_keys(&diverged, &journal.ledger_after, FinishMode::Complete);
    let unlinked = unlinked_paths(cx, &diverged);

    let mut settled = journal.clone();
    settled
        .ledger_after
        .files
        .retain(|file| !dropped.contains(&PathKey::of(&file.path)));
    // 没换成的那份（玩家改过、不碰）还是旧文件，旧记录里的行仍是落樱补的，导出时要靠它去掉。
    settled
        .refreshed_mod_defaults
        .retain(|relative| !dropped.contains(&PathKey::of(relative)));
    settled
        .restored_mod_defaults
        .retain(|relative, _| !dropped.contains(&PathKey::of(relative)));
    // 改用配置不换版本，两端是同一版：仍记作改用配置。记成「继续完成」的话，更新记录照两端版本写成「a → a」。
    if journal.kind != Lenient::Known(JournalKind::Adopt) {
        settled.history.kind = Lenient::Known(HistoryKind::Finish);
    }
    settled.history.at = now;
    settled.history.unlinked = unlinked.clone();
    settled.history.backup_ids = journal.backup_ids.clone();
    settle_journal(cx.version_dir, &settled).await?;

    Ok(SyncOutcome {
        version: settled.history.to,
        history_id: settled.history.id,
        loader_changed: line_or_loader_changed(&journal.modpack_before, &journal.modpack_after),
        backup_ids: journal.backup_ids,
        unlinked,
        missing_assets: 0,
    })
}

/// 移回应用前：倒序把做了的与做了一半的撤回，写回应用前的账本与 modpack.json，记撤回记录、删日志，最后删掉这次的备份。
async fn revert(cx: &StepContext<'_>, journal: ApplyJournal, now: u64) -> Result<SyncOutcome> {
    let mut diverged = Vec::new();
    for step in journal.steps.iter().rev() {
        match steps::step_state(cx, step).await? {
            StepState::Done | StepState::Halfway => {
                if steps::target_blocked_by_dir(cx, step).await? {
                    diverged.push(step);
                } else {
                    steps::backward(cx, step).await?;
                }
            }
            StepState::NotStarted => {}
            StepState::Diverged => diverged.push(step),
        }
    }
    // 记录里按日志的先后列。
    diverged.reverse();
    let unlinked = unlinked_paths(cx, &diverged);

    match &journal.ledger_before {
        Some(before) => {
            let dropped = dropped_keys(&diverged, before, FinishMode::Revert);
            let mut ledger = before.clone();
            ledger
                .files
                .retain(|file| !dropped.contains(&PathKey::of(&file.path)));
            store::save_state(cx.version_dir, &ledger).await?;
        }
        // 应用前还没建账：回到「未建账」。
        None => remove_state(cx.version_dir).await?,
    }
    if !journal.is_signed() {
        write_instance_modpack(cx.version_dir, &journal.modpack_before).await?;
    }

    let to = match &journal.from_version {
        Some(from) => from.clone(),
        None => version_of(&journal.modpack_before).ok_or_else(|| {
            malformed(
                cx.version_dir,
                "日志既没有 from_version，modpack_before 也没有版本 id",
            )
        })?,
    };
    let entry = HistoryEntry {
        // 由这次更新的 id 定下：收尾重来时认得出已经记过。
        id: format!("{}-revert", journal.update_id),
        at: now,
        kind: Lenient::Known(HistoryKind::Revert),
        from: Some(journal.to_version.clone()),
        to,
        minecraft_from: Some(journal.modpack_after.minecraft.clone()),
        minecraft_to: Some(journal.modpack_before.minecraft.clone()),
        loader_from: journal.modpack_after.loader.clone(),
        loader_to: journal.modpack_before.loader.clone(),
        added: Vec::new(),
        updated: Vec::new(),
        removed: Vec::new(),
        bundled_changed: Vec::new(),
        scripts_changed: 0,
        player_backed_up: Vec::new(),
        soft_kept: Vec::new(),
        not_placed: Vec::new(),
        unlinked: unlinked.clone(),
        disabled_maybe_reenabled: Vec::new(),
        backup_ids: Vec::new(),
        update_notes: None,
        extra: Default::default(),
    };
    store::append_history_once(cx.version_dir, entry.clone()).await?;
    store::remove_journal(cx.version_dir).await?;
    // 备份目录必须在删掉应用日志之后再删：若在删日志前中断、玩家改选「继续完成」，
    // backup.json 必须仍在，否则新迁入的旧文件与玩家文件会变成 list_backups 看不见的孤儿目录。
    // 日志已删代表撤回已完成；此处删不掉只记警告，留着完整的 backup.json 交给后续轮换清理。
    for backup_id in &journal.backup_ids {
        if let Err(err) = store::remove_backup(cx.version_dir, backup_id).await {
            tracing::warn!(
                backup_id = %backup_id,
                error = %err,
                "撤回完成后删除备份目录失败，留待后续轮换清理"
            );
        }
    }

    Ok(SyncOutcome {
        version: entry.to,
        history_id: entry.id,
        loader_changed: line_or_loader_changed(&journal.modpack_before, &journal.modpack_after),
        backup_ids: Vec::new(),
        unlinked,
        missing_assets: 0,
    })
}

/// 对不上的那几步在 `ledger` 里对应的落点比较键（版本 JSON 不在账本里，不算）。
///
/// 完成时只看写入新文件的步骤（`after.is_some()`），撤回时只看动到旧文件的步骤（`before.is_some()`）；
/// 整合包自带 `.disabled` 后缀的文件在账本里原样记带后缀，先按原目标在账本里匹配，找不到再去掉一层
/// `.disabled` 匹配停用名落地的条目。
fn dropped_keys(
    diverged: &[&JournalStep],
    ledger: &store::SyncState,
    mode: FinishMode,
) -> HashSet<PathKey> {
    let entries: HashSet<PathKey> = ledger
        .files
        .iter()
        .map(|file| PathKey::of(&file.path))
        .collect();
    diverged
        .iter()
        .filter(|step| step.target != INSTANCE_JSON_TARGET)
        .filter(|step| match mode {
            FinishMode::Complete => step.after.is_some(),
            FinishMode::Revert => step.before.is_some(),
        })
        .map(|step| {
            let exact = PathKey::of(&step.target);
            if entries.contains(&exact) {
                exact
            } else {
                PathKey::of(strip_disabled(&step.target))
            }
        })
        .collect()
}

/// 记录里的写法：盘上的实际落点；版本 JSON 写成 `<实例名>.json`。
fn unlinked_paths(cx: &StepContext<'_>, diverged: &[&JournalStep]) -> Vec<String> {
    diverged
        .iter()
        .map(|step| {
            if step.target == INSTANCE_JSON_TARGET {
                format!("{}.json", cx.instance_name)
            } else {
                step.target.clone()
            }
        })
        .collect()
}

/// 已经不在也算删掉了：收尾可能在删完之后中断。
async fn remove_state(version_dir: &Path) -> Result<()> {
    let path = store::meta_dir(version_dir).join(SYNC_STATE_FILE);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(&path, source)),
    }
}

fn version_of(modpack: &InstanceModpack) -> Option<VersionRef> {
    Some(VersionRef {
        version_id: modpack.version_id.clone()?,
        version_number: modpack.version.clone(),
        name: None,
        published_at: None,
    })
}

fn line_or_loader_changed(before: &InstanceModpack, after: &InstanceModpack) -> bool {
    before.minecraft != after.minecraft || before.loader != after.loader
}

fn malformed(version_dir: &Path, reason: &str) -> CoreError {
    CoreError::JsonFileInvalid {
        path: store::meta_dir(version_dir).join(SYNC_JOURNAL_FILE),
        source: <serde_json::Error as serde::de::Error>::custom(reason),
    }
}

fn io_error(path: &Path, source: std::io::Error) -> CoreError {
    petalfall_base::Error::Io {
        path: path.to_owned(),
        source,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};

    use petalfall_modpack::{PackFormat, PackLoader, PackLoaderKind};
    use petalfall_modplatform::Platform;

    use crate::game_lang::{read_filled_lines, record_filled_lines};
    use crate::modpack::{MODPACK_INFO_SCHEMA, read_instance_modpack};
    use crate::pack_sync::hash::{Checksum, ChecksumAlgo, checksum_bytes, mark_bytes};
    use crate::pack_sync::policy::policy_for;
    use crate::pack_sync::store::{
        BackupClass, BackupOrigin, BackupRecord, Established, FileOrigin, HashSource, HistoryMod,
        JournalKind, LedgerFile, PackRecord, Provenance, SYNC_BACKUP_FORMAT, SYNC_JOURNAL_FORMAT,
        SYNC_STATE_FORMAT, SyncState,
    };

    const NAME: &str = "Pack";
    const UPDATE_ID: &str = "1767229200000";
    const HISTORY_ID: &str = "1767229200000-0";
    const PACK_BACKUP: &str = "1767229200000-pack";
    const PLAYER_BACKUP: &str = "1767229200000-player";
    /// 暂存处那几份的修改时间；改名不改修改时间，落地后账本记的就是它。
    const LANDED_MTIME_MS: i64 = 1_767_225_600_123;
    const NOW: u64 = 1_767_229_300_000;
    const REFRESHED: &str = "config/yosbr/options.txt";
    const OTHER_DEFAULTS: &str = "config/defaultoptions/options.txt";

    /// 应用日志里的一步，连同应用前后的字节。
    struct Case {
        target: &'static str,
        before: Option<&'static [u8]>,
        after: Option<&'static [u8]>,
        stash: Option<&'static str>,
        staged: Option<&'static str>,
    }

    /// 先把旧文件移进备份，再放新文件，版本 JSON 最后。
    const CASES: [Case; 6] = [
        Case {
            target: "mods/c.jar",
            before: Some(b"c-old"),
            after: None,
            stash: Some("sync-backups/1767229200000-pack/blobs/0.bak"),
            staged: None,
        },
        Case {
            target: "mods/a.jar",
            before: Some(b"a-old"),
            after: Some(b"a-new"),
            stash: Some("sync-backups/1767229200000-pack/blobs/1.bak"),
            staged: Some("sync-staging/v2-abcdef12/files/0.bin"),
        },
        // 玩家改过的受管文件：玩家那份进玩家备份。
        Case {
            target: REFRESHED,
            before: Some(b"b-player"),
            after: Some(b"b-new"),
            stash: Some("sync-backups/1767229200000-player/blobs/0.bak"),
            staged: Some("sync-staging/v2-abcdef12/files/1.bin"),
        },
        Case {
            target: "kubejs/d.js",
            before: None,
            after: Some(b"d-new"),
            stash: None,
            staged: Some("sync-staging/v2-abcdef12/files/2.bin"),
        },
        // 停用延续：新文件以停用名落地，账本里是启用名。
        Case {
            target: "mods/e.jar.disabled",
            before: None,
            after: Some(b"e-new"),
            stash: None,
            staged: Some("sync-staging/v2-abcdef12/files/3.bin"),
        },
        Case {
            target: INSTANCE_JSON_TARGET,
            before: Some(b"{\"id\":\"old\"}"),
            after: Some(b"{\"id\":\"new\"}"),
            stash: Some("sync-backups/1767229200000-pack/blobs/2.bak"),
            staged: Some("sync-staging/v2-abcdef12/instance.json"),
        },
    ];

    /// 账本外的文件与没动的账本文件：哪条路都不该碰。
    const UNTOUCHED: [(&str, &[u8]); 3] = [
        ("mods/mine.jar", b"my own jar"),
        ("saves/w/level.dat", b"world"),
        ("config/same.json", b"same"),
    ];

    fn version_ref(id: &str, number: &str) -> VersionRef {
        VersionRef {
            version_id: id.into(),
            version_number: Some(number.into()),
            name: Some(format!("樱花整合包 {number}")),
            published_at: Some("2026-01-01T10:00:00Z".into()),
        }
    }

    fn fabric(version: &str) -> Option<PackLoader> {
        Some(PackLoader {
            kind: PackLoaderKind::Fabric,
            version: version.into(),
        })
    }

    fn sha1(bytes: &[u8]) -> Checksum {
        checksum_bytes(bytes, ChecksumAlgo::Sha1)
    }

    fn crc32(bytes: &[u8]) -> Checksum {
        checksum_bytes(bytes, ChecksumAlgo::Crc32)
    }

    fn ledger_file(path: &str, pack: Checksum, size: u64) -> LedgerFile {
        LedgerFile {
            path: path.into(),
            origin: Lenient::Known(FileOrigin::Override),
            policy: Lenient::Known(policy_for(path)),
            written: pack.clone(),
            pack,
            pack_size: size,
            size,
            mtime_ms: None,
            sha512: None,
            sha1: None,
            provenance: Lenient::Known(Provenance::Unknown),
            project_id: None,
            version_id: None,
            from_version: None,
            kept_away: false,
            extra: BTreeMap::new(),
        }
    }

    fn state(version: VersionRef, loader: Option<PackLoader>, files: Vec<LedgerFile>) -> SyncState {
        SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1,
            pack: PackRecord {
                platform: Some(Platform::Modrinth),
                project_id: Some("Sakura01".into()),
                version: Some(version),
                sha512: None,
                size: None,
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.21.1".into(),
                loader,
                extra: BTreeMap::new(),
            },
            files,
            extra: BTreeMap::new(),
        }
    }

    fn same_json() -> LedgerFile {
        LedgerFile {
            mtime_ms: Some(42),
            ..ledger_file("config/same.json", crc32(b"same"), 4)
        }
    }

    fn ledger_before() -> SyncState {
        let mut a = ledger_file("mods/a.jar", sha1(b"a-old"), 5);
        a.sha1 = Some(mark_bytes(b"a-old").sha1);
        let mut c = ledger_file("mods/c.jar", sha1(b"c-old"), 5);
        c.sha1 = Some(mark_bytes(b"c-old").sha1);
        state(
            version_ref("v1", "1.0"),
            fabric("0.15.11"),
            vec![
                a,
                ledger_file(REFRESHED, crc32(b"b-old"), 5),
                c,
                same_json(),
            ],
        )
    }

    /// 计划给出的账本：落地后才知道的几项还空着。
    fn ledger_after_planned() -> SyncState {
        let placeholder = |path: &str, pack: Checksum| LedgerFile {
            written: Checksum::crc32(0),
            size: 0,
            ..ledger_file(path, pack, 5)
        };
        state(
            version_ref("v2", "2.0"),
            fabric("0.16.10"),
            vec![
                placeholder("mods/a.jar", sha1(b"a-new")),
                // 整合包里的原样是 b-pack，暂存时改写成 b-new：pack 不变，written 按落地的字节算。
                placeholder(REFRESHED, crc32(b"b-pack")),
                placeholder("kubejs/d.js", crc32(b"d-new")),
                placeholder("mods/e.jar", sha1(b"e-new")),
                same_json(),
            ],
        )
    }

    /// 日志里的账本：排日志时已按暂存那份补齐落地后的 written、大小、修改时间与 sha1。
    fn ledger_after_landed() -> SyncState {
        let mut ledger = ledger_after_planned();
        for file in &mut ledger.files {
            let (written, sha1_hex) = match file.path.as_str() {
                "mods/a.jar" => (sha1(b"a-new"), Some(mark_bytes(b"a-new").sha1)),
                REFRESHED => (crc32(b"b-new"), None),
                "kubejs/d.js" => (crc32(b"d-new"), None),
                "mods/e.jar" => (sha1(b"e-new"), Some(mark_bytes(b"e-new").sha1)),
                _ => continue,
            };
            file.written = written;
            file.size = 5;
            file.mtime_ms = Some(LANDED_MTIME_MS);
            file.sha1 = sha1_hex;
        }
        ledger
    }

    fn modpack(version_id: &str, version: &str, loader: Option<PackLoader>) -> InstanceModpack {
        InstanceModpack {
            schema: MODPACK_INFO_SCHEMA,
            format: PackFormat::Modrinth,
            platform: Some(Platform::Modrinth),
            project_id: Some("Sakura01".into()),
            version_id: Some(version_id.into()),
            name: "樱花整合包".into(),
            version: Some(version.into()),
            minecraft: "1.21.1".into(),
            loader,
            remote_files: 3,
            override_files: 2,
            installed_at: 1_767_225_600,
            recommended_ram_mb: None,
            source_format: None,
        }
    }

    fn journal_history() -> HistoryEntry {
        HistoryEntry {
            id: HISTORY_ID.into(),
            at: 1_767_229_200_000,
            kind: Lenient::Known(HistoryKind::Update),
            from: Some(version_ref("v1", "1.0")),
            to: version_ref("v2", "2.0"),
            minecraft_from: Some("1.21.1".into()),
            minecraft_to: Some("1.21.1".into()),
            loader_from: fabric("0.15.11"),
            loader_to: fabric("0.16.10"),
            added: vec![HistoryMod {
                path: "mods/e.jar".into(),
                project_id: None,
                title: None,
                provenance: Lenient::Known(Provenance::Unknown),
                extra: BTreeMap::new(),
            }],
            updated: Vec::new(),
            removed: Vec::new(),
            bundled_changed: vec!["kubejs/d.js".into()],
            scripts_changed: 1,
            player_backed_up: vec![REFRESHED.into()],
            soft_kept: Vec::new(),
            not_placed: Vec::new(),
            unlinked: Vec::new(),
            disabled_maybe_reenabled: Vec::new(),
            backup_ids: Vec::new(),
            update_notes: None,
            extra: BTreeMap::new(),
        }
    }

    fn journal() -> ApplyJournal {
        ApplyJournal {
            format: SYNC_JOURNAL_FORMAT,
            update_id: UPDATE_ID.into(),
            task_id: "task-1".into(),
            kind: Lenient::Known(JournalKind::Update),
            created_at: 1_767_229_200_000,
            from_version: Some(version_ref("v1", "1.0")),
            to_version: version_ref("v2", "2.0"),
            steps: CASES
                .iter()
                .map(|case| JournalStep {
                    target: case.target.into(),
                    before: case.before.map(mark_bytes),
                    after: case.after.map(mark_bytes),
                    stash: case.stash.map(Into::into),
                    staged: case.staged.map(Into::into),
                    extra: BTreeMap::new(),
                })
                .collect(),
            ledger_before: Some(ledger_before()),
            ledger_after: ledger_after_landed(),
            modpack_before: modpack("v1", "1.0", fabric("0.15.11")),
            modpack_after: modpack("v2", "2.0", fabric("0.16.10")),
            history: journal_history(),
            backup_ids: vec![PACK_BACKUP.into(), PLAYER_BACKUP.into()],
            refreshed_mod_defaults: vec![REFRESHED.into()],
            restored_mod_defaults: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }

    fn backup_record(backup_id: &str, class: BackupClass) -> BackupRecord {
        BackupRecord {
            format: SYNC_BACKUP_FORMAT,
            backup_id: backup_id.into(),
            update_id: UPDATE_ID.into(),
            class: Lenient::Known(class),
            origin: Lenient::Known(BackupOrigin::Update),
            created_at: 1_767_229_200_000,
            version: Some(version_ref("v1", "1.0")),
            replaced_by: Some("v2".into()),
            files: Vec::new(),
            added: Vec::new(),
            ledger_before: None,
            modpack_before: None,
            instance_json_blob: None,
            filled_lines_before: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }

    /// 一个写下了应用日志、还没走任何一步的实例。
    struct Fixture {
        _temp: tempfile::TempDir,
        version_dir: PathBuf,
        journal: ApplyJournal,
    }

    impl Fixture {
        async fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let version_dir = temp.path().join("versions").join(NAME);
            std::fs::create_dir_all(&version_dir).unwrap();
            let fx = Self {
                _temp: temp,
                version_dir,
                journal: journal(),
            };
            let cx = fx.cx();
            for (case, step) in CASES.iter().zip(&fx.journal.steps) {
                if let Some(before) = case.before {
                    write(&cx.target_path(step), before);
                }
                if let Some(after) = case.after {
                    let staged = cx.meta_path(case.staged.unwrap());
                    write(&staged, after);
                    std::fs::File::options()
                        .write(true)
                        .open(&staged)
                        .unwrap()
                        .set_modified(UNIX_EPOCH + Duration::from_millis(LANDED_MTIME_MS as u64))
                        .unwrap();
                }
            }
            for (path, bytes) in UNTOUCHED {
                write(&fx.version_dir.join(path), bytes);
            }
            store::save_state(&fx.version_dir, &ledger_before())
                .await
                .unwrap();
            write_instance_modpack(&fx.version_dir, &fx.journal.modpack_before)
                .await
                .unwrap();
            record_filled_lines(
                &fx.version_dir,
                &[
                    (REFRESHED, vec!["lang:zh_cn".to_owned()]),
                    (OTHER_DEFAULTS, vec!["lang:zh_cn".to_owned()]),
                ],
            )
            .await
            .unwrap();
            for (id, class) in [
                (PACK_BACKUP, BackupClass::Pack),
                (PLAYER_BACKUP, BackupClass::Player),
            ] {
                store::save_backup_record(&fx.version_dir, &backup_record(id, class))
                    .await
                    .unwrap();
            }
            store::save_journal(&fx.version_dir, &fx.journal)
                .await
                .unwrap();
            fx
        }

        fn cx(&self) -> StepContext<'_> {
            StepContext {
                version_dir: &self.version_dir,
                instance_name: NAME,
            }
        }

        /// 应用在第 `done` 步之前断掉；`halfway` 时第 `done` 步只做了前一半（旧文件进了备份，新文件还在暂存处）。
        async fn interrupt(&self, done: usize, halfway: bool) {
            let cx = self.cx();
            for step in &self.journal.steps[..done] {
                steps::forward(&cx, step).await.unwrap();
            }
            if halfway {
                let step = &self.journal.steps[done];
                let stash = cx.meta_path(step.stash.as_deref().unwrap());
                std::fs::create_dir_all(stash.parent().unwrap()).unwrap();
                std::fs::rename(cx.target_path(step), stash).unwrap();
            }
        }

        fn read_target(&self, case: &Case) -> Option<Vec<u8>> {
            let cx = self.cx();
            let step = JournalStep {
                target: case.target.into(),
                before: None,
                after: None,
                stash: None,
                staged: None,
                extra: BTreeMap::new(),
            };
            read(&cx.target_path(&step))
        }

        fn read_meta(&self, relative: &str) -> Option<Vec<u8>> {
            read(&self.cx().meta_path(relative))
        }

        fn assert_untouched(&self) {
            for (path, bytes) in UNTOUCHED {
                assert_eq!(
                    read(&self.version_dir.join(path)).as_deref(),
                    Some(bytes),
                    "{path}"
                );
            }
        }

        async fn filled_lines_for(&self, relative: &str) -> Option<Vec<String>> {
            read_filled_lines(&self.version_dir)
                .await
                .unwrap()
                .lines_for(relative)
                .map(<[String]>::to_vec)
        }
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn read(path: &Path) -> Option<Vec<u8>> {
        match std::fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => panic!("{}: {err}", path.display()),
        }
    }

    /// 应用可能断在的每一处：第 k 步之前，以及换文件的那几步两次改名之间。
    fn interruptions() -> Vec<(usize, bool)> {
        let mut points: Vec<(usize, bool)> = (0..=CASES.len()).map(|k| (k, false)).collect();
        points.extend(
            CASES
                .iter()
                .enumerate()
                .filter(|(_, case)| case.before.is_some() && case.after.is_some())
                .map(|(k, _)| (k, true)),
        );
        points
    }

    fn finish_entry(unlinked: Vec<String>) -> HistoryEntry {
        HistoryEntry {
            kind: Lenient::Known(HistoryKind::Finish),
            at: NOW,
            unlinked,
            backup_ids: vec![PACK_BACKUP.into(), PLAYER_BACKUP.into()],
            ..journal_history()
        }
    }

    fn revert_entry(unlinked: Vec<String>) -> HistoryEntry {
        HistoryEntry {
            id: format!("{UPDATE_ID}-revert"),
            at: NOW,
            kind: Lenient::Known(HistoryKind::Revert),
            from: Some(version_ref("v2", "2.0")),
            to: version_ref("v1", "1.0"),
            minecraft_from: Some("1.21.1".into()),
            minecraft_to: Some("1.21.1".into()),
            loader_from: fabric("0.16.10"),
            loader_to: fabric("0.15.11"),
            added: Vec::new(),
            updated: Vec::new(),
            removed: Vec::new(),
            bundled_changed: Vec::new(),
            scripts_changed: 0,
            player_backed_up: Vec::new(),
            soft_kept: Vec::new(),
            not_placed: Vec::new(),
            unlinked,
            disabled_maybe_reenabled: Vec::new(),
            backup_ids: Vec::new(),
            update_notes: None,
            extra: BTreeMap::new(),
        }
    }

    async fn assert_completed(fx: &Fixture, outcome: &SyncOutcome, point: (usize, bool)) {
        for case in &CASES {
            assert_eq!(
                fx.read_target(case).as_deref(),
                case.after,
                "{point:?} {}",
                case.target
            );
            if let Some(stash) = case.stash {
                assert_eq!(
                    fx.read_meta(stash).as_deref(),
                    case.before,
                    "{point:?} {stash}"
                );
            }
        }
        fx.assert_untouched();
        assert_eq!(
            store::load_state(&fx.version_dir).await.unwrap(),
            Some(ledger_after_landed()),
            "{point:?}"
        );
        assert_eq!(
            read_instance_modpack(&fx.version_dir).await.unwrap(),
            Some(fx.journal.modpack_after.clone())
        );
        assert_eq!(fx.filled_lines_for(REFRESHED).await, None);
        assert_eq!(
            fx.filled_lines_for(OTHER_DEFAULTS).await,
            Some(vec!["lang:zh_cn".to_owned()])
        );
        assert_eq!(store::load_journal(&fx.version_dir).await.unwrap(), None);
        assert_eq!(
            store::load_history(&fx.version_dir).await.unwrap().entries,
            vec![finish_entry(Vec::new())]
        );
        assert_eq!(
            *outcome,
            SyncOutcome {
                version: version_ref("v2", "2.0"),
                history_id: HISTORY_ID.into(),
                loader_changed: true,
                backup_ids: vec![PACK_BACKUP.into(), PLAYER_BACKUP.into()],
                unlinked: Vec::new(),
                missing_assets: 0,
            }
        );
    }

    async fn assert_reverted(fx: &Fixture, outcome: &SyncOutcome, point: (usize, bool)) {
        for case in &CASES {
            assert_eq!(
                fx.read_target(case).as_deref(),
                case.before,
                "{point:?} {}",
                case.target
            );
            if let Some(staged) = case.staged {
                assert_eq!(
                    fx.read_meta(staged).as_deref(),
                    case.after,
                    "{point:?} {staged}"
                );
            }
        }
        fx.assert_untouched();
        assert_eq!(
            store::load_state(&fx.version_dir).await.unwrap(),
            Some(ledger_before()),
            "{point:?}"
        );
        assert_eq!(
            read_instance_modpack(&fx.version_dir).await.unwrap(),
            Some(fx.journal.modpack_before.clone())
        );
        for relative in [REFRESHED, OTHER_DEFAULTS] {
            assert_eq!(
                fx.filled_lines_for(relative).await,
                Some(vec!["lang:zh_cn".to_owned()])
            );
        }
        assert!(
            store::list_backups(&fx.version_dir)
                .await
                .unwrap()
                .is_empty()
        );
        for id in [PACK_BACKUP, PLAYER_BACKUP] {
            assert!(
                !store::backup_dir(&fx.version_dir, id).exists(),
                "{point:?} {id}"
            );
        }
        assert_eq!(store::load_journal(&fx.version_dir).await.unwrap(), None);
        assert_eq!(
            store::load_history(&fx.version_dir).await.unwrap().entries,
            vec![revert_entry(Vec::new())]
        );
        assert_eq!(
            *outcome,
            SyncOutcome {
                version: version_ref("v1", "1.0"),
                history_id: format!("{UPDATE_ID}-revert"),
                loader_changed: true,
                backup_ids: Vec::new(),
                unlinked: Vec::new(),
                missing_assets: 0,
            }
        );
    }

    #[tokio::test]
    async fn completing_from_every_interruption_point_lands_the_update() {
        for point in interruptions() {
            let fx = Fixture::new().await;
            fx.interrupt(point.0, point.1).await;
            let outcome = finish_journal(&fx.version_dir, NAME, FinishMode::Complete, NOW)
                .await
                .unwrap();
            assert_completed(&fx, &outcome, point).await;
        }
    }

    #[tokio::test]
    async fn reverting_from_every_interruption_point_restores_the_instance() {
        for point in interruptions() {
            let fx = Fixture::new().await;
            fx.interrupt(point.0, point.1).await;
            let outcome = finish_journal(&fx.version_dir, NAME, FinishMode::Revert, NOW)
                .await
                .unwrap();
            assert_reverted(&fx, &outcome, point).await;
        }
    }

    #[tokio::test]
    async fn files_changed_after_the_interruption_are_left_alone_and_unlinked() {
        let expected_unlinked = vec!["mods/a.jar".to_owned(), format!("{NAME}.json")];
        for mode in [FinishMode::Complete, FinishMode::Revert] {
            let fx = Fixture::new().await;
            // 前三步已落地，随后玩家改了已落地的 mods/a.jar 与还没换的版本 JSON。
            fx.interrupt(3, false).await;
            write(&fx.version_dir.join("mods/a.jar"), b"a-player");
            write(&fx.version_dir.join("Pack.json"), b"{\"id\":\"mine\"}");

            let outcome = finish_journal(&fx.version_dir, NAME, mode, NOW)
                .await
                .unwrap();

            assert_eq!(outcome.unlinked, expected_unlinked, "{mode:?}");
            assert_eq!(
                read(&fx.version_dir.join("mods/a.jar")).as_deref(),
                Some(&b"a-player"[..])
            );
            assert_eq!(
                read(&fx.version_dir.join("Pack.json")).as_deref(),
                Some(&b"{\"id\":\"mine\"}"[..])
            );
            fx.assert_untouched();
            let ledger = store::load_state(&fx.version_dir).await.unwrap().unwrap();
            let history = store::load_history(&fx.version_dir).await.unwrap().entries;
            match mode {
                FinishMode::Complete => {
                    let mut expected = ledger_after_landed();
                    expected.files.retain(|file| file.path != "mods/a.jar");
                    assert_eq!(ledger, expected);
                    assert_eq!(
                        read(&fx.version_dir.join("kubejs/d.js")).as_deref(),
                        Some(&b"d-new"[..])
                    );
                    assert_eq!(history, vec![finish_entry(expected_unlinked.clone())]);
                }
                FinishMode::Revert => {
                    let mut expected = ledger_before();
                    expected.files.retain(|file| file.path != "mods/a.jar");
                    assert_eq!(ledger, expected);
                    assert_eq!(
                        read(&fx.version_dir.join("mods/c.jar")).as_deref(),
                        Some(&b"c-old"[..])
                    );
                    assert_eq!(
                        read(&fx.version_dir.join(REFRESHED)).as_deref(),
                        Some(&b"b-player"[..])
                    );
                    assert_eq!(history, vec![revert_entry(expected_unlinked.clone())]);
                }
            }
            assert_eq!(store::load_journal(&fx.version_dir).await.unwrap(), None);
        }
    }

    #[tokio::test]
    async fn finishing_again_after_a_cut_before_the_journal_was_removed_records_once() {
        for mode in [FinishMode::Complete, FinishMode::Revert] {
            let fx = Fixture::new().await;
            fx.interrupt(2, false).await;
            let first = finish_journal(&fx.version_dir, NAME, mode, NOW)
                .await
                .unwrap();
            // 收尾在删日志之前断掉：日志还在，重来一遍。
            store::save_journal(&fx.version_dir, &fx.journal)
                .await
                .unwrap();
            let second = finish_journal(&fx.version_dir, NAME, mode, NOW + 1)
                .await
                .unwrap();
            assert_eq!(second, first, "{mode:?}");
            match mode {
                FinishMode::Complete => assert_completed(&fx, &second, (2, false)).await,
                FinishMode::Revert => assert_reverted(&fx, &second, (2, false)).await,
            }
        }
    }

    /// 改用配置不换版本：续做完成仍记作改用配置，不记成「继续完成」，更新记录才不会写出两端相同的版本。
    #[tokio::test]
    async fn completing_an_adopt_journal_keeps_it_recorded_as_adopt() {
        let mut fx = Fixture::new().await;
        fx.journal.kind = Lenient::Known(JournalKind::Adopt);
        fx.journal.history.kind = Lenient::Known(HistoryKind::Adopt);
        store::save_journal(&fx.version_dir, &fx.journal)
            .await
            .unwrap();
        fx.interrupt(2, false).await;

        finish_journal(&fx.version_dir, NAME, FinishMode::Complete, NOW)
            .await
            .unwrap();

        let history = store::load_history(&fx.version_dir).await.unwrap().entries;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].kind, Lenient::Known(HistoryKind::Adopt));
    }

    /// 完成时账本照日志里的写，不按盘重算：回到上一版放回的玩家文件与账本记的整合包原样不同，完成后账本仍记原样，
    /// 之后对盘才认得出它改过。
    #[tokio::test]
    async fn completing_keeps_the_ledger_written_in_the_journal() {
        let fx = Fixture::new().await;
        let mut journal = fx.journal.clone();
        journal.kind = Lenient::Known(JournalKind::Rollback);
        let baseline = sha1(b"a-pack");
        let a = journal
            .ledger_after
            .files
            .iter_mut()
            .find(|file| file.path == "mods/a.jar")
            .unwrap();
        a.written = baseline.clone();
        store::save_journal(&fx.version_dir, &journal)
            .await
            .unwrap();
        fx.interrupt(3, false).await;

        finish_journal(&fx.version_dir, NAME, FinishMode::Complete, NOW)
            .await
            .unwrap();

        assert_eq!(
            read(&fx.version_dir.join("mods/a.jar")).as_deref(),
            Some(&b"a-new"[..])
        );
        let ledger = store::load_state(&fx.version_dir).await.unwrap().unwrap();
        assert_eq!(ledger, journal.ledger_after);
        let a = ledger
            .files
            .iter()
            .find(|file| file.path == "mods/a.jar")
            .unwrap();
        assert_eq!(a.written, baseline);
    }

    #[tokio::test]
    async fn reverting_a_journal_without_a_ledger_before_returns_to_unestablished() {
        let fx = Fixture::new().await;
        let mut journal = fx.journal.clone();
        journal.ledger_before = None;
        journal.from_version = None;
        store::save_journal(&fx.version_dir, &journal)
            .await
            .unwrap();
        fx.interrupt(CASES.len(), false).await;

        let outcome = finish_journal(&fx.version_dir, NAME, FinishMode::Revert, NOW)
            .await
            .unwrap();

        assert_eq!(store::load_state(&fx.version_dir).await.unwrap(), None);
        assert!(
            !store::meta_dir(&fx.version_dir)
                .join(SYNC_STATE_FILE)
                .exists()
        );
        // 日志没记应用前的版本时取 modpack_before 的。
        let to = VersionRef {
            version_id: "v1".into(),
            version_number: Some("1.0".into()),
            name: None,
            published_at: None,
        };
        assert_eq!(outcome.version, to);
        assert_eq!(
            store::load_history(&fx.version_dir).await.unwrap().entries[0].to,
            to
        );
    }

    #[tokio::test]
    async fn finishing_without_a_journal_reports_nothing_pending() {
        let temp = tempfile::tempdir().unwrap();
        for mode in [FinishMode::Complete, FinishMode::Revert] {
            assert!(matches!(
                finish_journal(temp.path(), NAME, mode, NOW).await,
                Err(CoreError::PackSync(SyncError::NothingPending { ref id })) if id == NAME
            ));
        }
    }

    #[tokio::test]
    async fn pending_apply_reads_the_journal_ends() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(pending_apply(temp.path()).await.unwrap(), None);
        let fx = Fixture::new().await;
        assert_eq!(
            pending_apply(&fx.version_dir).await.unwrap(),
            Some(PendingApply {
                kind: Lenient::Known(JournalKind::Update),
                from: Some(version_ref("v1", "1.0")),
                to: version_ref("v2", "2.0"),
                created_at: 1_767_229_200_000,
            })
        );
        // 读不懂的日志照实报错，不当成没有。
        write(
            &store::meta_dir(&fx.version_dir).join(SYNC_JOURNAL_FILE),
            b"{ broken",
        );
        assert!(matches!(
            pending_apply(&fx.version_dir).await,
            Err(CoreError::JsonFileInvalid { .. })
        ));
    }

    #[tokio::test]
    async fn replace_with_same_bytes_survives_revert_and_writes_backup_on_complete() {
        use crate::pack_sync::backups::rollback_target;
        use crate::pack_sync::store::BackupFile;

        let setup = || async {
            let fx = Fixture::new().await;
            let script = "kubejs/server_scripts/fix.js";
            let same = b"same-hotfix";
            let stash = format!("sync-backups/{PLAYER_BACKUP}/blobs/1.bak");
            let staged = "sync-staging/v2-abcdef12/files/fix.bin";
            write(&fx.version_dir.join(script), same);
            write(&fx.cx().meta_path(staged), same);

            let mut journal = fx.journal.clone();
            journal.steps.push(JournalStep {
                target: script.into(),
                before: Some(mark_bytes(same)),
                after: Some(mark_bytes(same)),
                stash: Some(stash.clone()),
                staged: Some(staged.into()),
                extra: BTreeMap::new(),
            });
            store::save_journal(&fx.version_dir, &journal)
                .await
                .unwrap();

            let mut player = backup_record(PLAYER_BACKUP, BackupClass::Player);
            player.files.push(BackupFile {
                path: script.into(),
                blob: "blobs/1.bak".into(),
                mark: mark_bytes(same),
                disabled: false,
                extra: BTreeMap::new(),
            });
            store::save_backup_record(&fx.version_dir, &player)
                .await
                .unwrap();
            (fx, script, same, stash, staged)
        };

        // 在该步之前中断，选撤回：原文件必须留在实例里，不能被移走。
        let (fx, script, same, _, staged) = setup().await;
        fx.interrupt(1, false).await;
        let outcome = finish_journal(&fx.version_dir, NAME, FinishMode::Revert, NOW)
            .await
            .unwrap();
        assert!(outcome.unlinked.is_empty());
        assert_eq!(
            read(&fx.version_dir.join(script)).as_deref(),
            Some(&same[..])
        );
        assert_eq!(fx.read_meta(staged).as_deref(), Some(&same[..]));

        // 在该步之前中断，选完成：必须执行这一步把备份 blob 写出来，回滚目标才完整可用。
        let (fx, script, same, stash, staged) = setup().await;
        fx.interrupt(1, false).await;
        let outcome = finish_journal(&fx.version_dir, NAME, FinishMode::Complete, NOW)
            .await
            .unwrap();
        assert!(outcome.unlinked.is_empty());
        assert_eq!(
            read(&fx.version_dir.join(script)).as_deref(),
            Some(&same[..])
        );
        assert_eq!(fx.read_meta(&stash).as_deref(), Some(&same[..]));
        assert_eq!(fx.read_meta(staged), None);
        assert!(
            rollback_target(&fx.version_dir, "v2")
                .await
                .unwrap()
                .is_some(),
            "完成后的玩家备份 blob 应齐全，能作为回滚目标"
        );
    }

    #[tokio::test]
    async fn file_replaced_by_same_name_directory_resumes_in_both_modes() {
        let make = || async {
            let fx = Fixture::new().await;
            let old_file = "config/foo";
            let new_child = "config/foo/sub/bar.toml";
            let stash = format!("sync-backups/{PACK_BACKUP}/blobs/9.bak");
            let staged = "sync-staging/v2-abcdef12/files/bar.bin";
            write(&fx.version_dir.join(old_file), b"v1-file");
            write(&fx.cx().meta_path(staged), b"v2-child");

            let mut journal = fx.journal.clone();
            journal.steps.clear();
            journal.steps.push(JournalStep {
                target: old_file.into(),
                before: Some(mark_bytes(b"v1-file")),
                after: None,
                stash: Some(stash.clone()),
                staged: None,
                extra: BTreeMap::new(),
            });
            journal.steps.push(JournalStep {
                target: new_child.into(),
                before: None,
                after: Some(mark_bytes(b"v2-child")),
                stash: None,
                staged: Some(staged.into()),
                extra: BTreeMap::new(),
            });
            journal.steps.push(JournalStep {
                target: INSTANCE_JSON_TARGET.into(),
                before: Some(mark_bytes(b"{\"id\":\"old\"}")),
                after: Some(mark_bytes(b"{\"id\":\"new\"}")),
                stash: Some(format!("sync-backups/{PACK_BACKUP}/blobs/2.bak")),
                staged: Some("sync-staging/v2-abcdef12/instance.json".into()),
                extra: BTreeMap::new(),
            });
            journal
                .ledger_before
                .as_mut()
                .unwrap()
                .files
                .push(ledger_file(old_file, crc32(b"v1-file"), 7));
            journal
                .ledger_after
                .files
                .push(ledger_file(new_child, crc32(b"v2-child"), 8));
            store::save_journal(&fx.version_dir, &journal)
                .await
                .unwrap();
            (fx, journal, old_file, new_child, stash, staged)
        };

        // 1. Add 落地后、版本 JSON 之前中断：完成与撤回都必须成功。
        for mode in [FinishMode::Complete, FinishMode::Revert] {
            let (fx, journal, old_file, new_child, stash, staged) = make().await;
            let cx = fx.cx();
            steps::forward(&cx, &journal.steps[0]).await.unwrap();
            steps::forward(&cx, &journal.steps[1]).await.unwrap();

            let outcome = finish_journal(&fx.version_dir, NAME, mode, NOW)
                .await
                .unwrap();
            assert!(outcome.unlinked.is_empty(), "{mode:?}");
            assert_eq!(store::load_journal(&fx.version_dir).await.unwrap(), None);
            match mode {
                FinishMode::Complete => {
                    assert_eq!(
                        read(&fx.version_dir.join(new_child)).as_deref(),
                        Some(&b"v2-child"[..])
                    );
                    assert_eq!(fx.read_meta(&stash).as_deref(), Some(&b"v1-file"[..]));
                }
                FinishMode::Revert => {
                    assert_eq!(
                        read(&fx.version_dir.join(old_file)).as_deref(),
                        Some(&b"v1-file"[..])
                    );
                    assert_eq!(fx.read_meta(staged).as_deref(), Some(&b"v2-child"[..]));
                }
            }
        }

        // 2. 建出空目录后、新文件改名之前中断：撤回同样清掉空目录并放回旧文件。
        let (fx, journal, old_file, _, _, staged) = make().await;
        let cx = fx.cx();
        steps::forward(&cx, &journal.steps[0]).await.unwrap();
        std::fs::create_dir_all(fx.version_dir.join("config/foo/sub")).unwrap();
        let outcome = finish_journal(&fx.version_dir, NAME, FinishMode::Revert, NOW)
            .await
            .unwrap();
        assert!(outcome.unlinked.is_empty());
        assert_eq!(
            read(&fx.version_dir.join(old_file)).as_deref(),
            Some(&b"v1-file"[..])
        );
        assert_eq!(fx.read_meta(staged).as_deref(), Some(&b"v2-child"[..]));

        // 3. 中断后玩家往新目录里放了自己的文件：撤回不能删玩家文件，而是将旧文件落点标为偏离并移出账本。
        let (fx, journal, old_file, _, _, _) = make().await;
        let cx = fx.cx();
        steps::forward(&cx, &journal.steps[0]).await.unwrap();
        steps::forward(&cx, &journal.steps[1]).await.unwrap();
        write(&fx.version_dir.join("config/foo/mine.txt"), b"keep");
        let outcome = finish_journal(&fx.version_dir, NAME, FinishMode::Revert, NOW)
            .await
            .unwrap();
        assert_eq!(outcome.unlinked, vec![old_file.to_owned()]);
        assert_eq!(
            read(&fx.version_dir.join("config/foo/mine.txt")).as_deref(),
            Some(&b"keep"[..])
        );
        let ledger = store::load_state(&fx.version_dir).await.unwrap().unwrap();
        assert!(!ledger.files.iter().any(|f| f.path == old_file));
    }

    #[tokio::test]
    async fn diverged_native_disabled_file_is_dropped_without_touching_its_enabled_sibling() {
        for mode in [FinishMode::Complete, FinishMode::Revert] {
            let fx = Fixture::new().await;
            let native_disabled = "mods/opt.jar.disabled";
            let enabled_sibling = "mods/opt.jar";
            let staged_opt = "sync-staging/v2-abcdef12/files/opt.bin";
            write(&fx.version_dir.join(native_disabled), b"opt-old");
            write(&fx.version_dir.join(enabled_sibling), b"sib-same");
            write(&fx.cx().meta_path(staged_opt), b"opt-new");

            let mut journal = fx.journal.clone();
            journal.steps.push(JournalStep {
                target: native_disabled.into(),
                before: Some(mark_bytes(b"opt-old")),
                after: Some(mark_bytes(b"opt-new")),
                stash: Some(format!("sync-backups/{PACK_BACKUP}/blobs/8.bak")),
                staged: Some(staged_opt.into()),
                extra: BTreeMap::new(),
            });
            for ledger in [
                journal.ledger_before.as_mut().unwrap(),
                &mut journal.ledger_after,
            ] {
                ledger
                    .files
                    .push(ledger_file(native_disabled, sha1(b"opt-old"), 7));
                ledger
                    .files
                    .push(ledger_file(enabled_sibling, sha1(b"sib-same"), 8));
            }
            store::save_journal(&fx.version_dir, &journal)
                .await
                .unwrap();

            // 玩家改掉了自带停用后缀的 mods/opt.jar.disabled，并改掉了以停用名落地的 mods/e.jar.disabled。
            fx.interrupt(5, false).await;
            write(&fx.version_dir.join(native_disabled), b"opt-player");
            write(&fx.version_dir.join("mods/e.jar.disabled"), b"e-player");

            let outcome = finish_journal(&fx.version_dir, NAME, mode, NOW)
                .await
                .unwrap();
            assert!(outcome.unlinked.contains(&native_disabled.to_owned()));
            assert!(outcome.unlinked.contains(&"mods/e.jar.disabled".to_owned()));

            let ledger = store::load_state(&fx.version_dir).await.unwrap().unwrap();
            assert!(
                !ledger.files.iter().any(|f| f.path == native_disabled),
                "{mode:?}: 自带 .disabled 后缀且偏离的条目必须移出账本"
            );
            assert!(
                ledger.files.iter().any(|f| f.path == enabled_sibling),
                "{mode:?}: 同名不带后缀的兄弟条目不能被误删"
            );
            if mode == FinishMode::Complete {
                assert!(
                    !ledger.files.iter().any(|f| f.path == "mods/e.jar"),
                    "以停用名落地的启用条目偏离时仍应按启用名移出账本"
                );
            }
        }
    }

    #[tokio::test]
    async fn revert_interrupted_before_removing_journal_keeps_backups_usable_for_complete() {
        use crate::pack_sync::backups::{backup_usage, rollback_target};

        // 1. 写完账本与 modpack.json 后、写更新记录时失败：日志仍在，备份记录不能已被删掉。
        let fx = Fixture::new().await;
        fx.interrupt(3, false).await;
        let history_path = store::meta_dir(&fx.version_dir).join(store::SYNC_HISTORY_FILE);
        write(&history_path, b"{ broken");

        assert!(
            finish_journal(&fx.version_dir, NAME, FinishMode::Revert, NOW)
                .await
                .is_err()
        );
        assert!(
            store::load_journal(&fx.version_dir)
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(store::list_backups(&fx.version_dir).await.unwrap().len(), 2);

        // 解除故障后改选「继续完成」：备份目录带着完整 backup.json，占用与回滚目标都正常。
        std::fs::remove_file(&history_path).unwrap();
        let outcome = finish_journal(&fx.version_dir, NAME, FinishMode::Complete, NOW)
            .await
            .unwrap();
        assert!(outcome.unlinked.is_empty());
        assert_eq!(store::list_backups(&fx.version_dir).await.unwrap().len(), 2);
        let usage = backup_usage(&fx.version_dir).await.unwrap();
        assert_eq!(usage.pack.len(), 1);
        assert!(usage.pack[0].bytes > 0);
        assert!(usage.player_bytes > 0);
        let target = rollback_target(&fx.version_dir, "v2")
            .await
            .unwrap()
            .expect("改选完成后应仍可回到上一版");
        assert_eq!(target.pack_backup, PACK_BACKUP);
        assert_eq!(target.player_backup.as_deref(), Some(PLAYER_BACKUP));

        // 2. Windows 上只读共享打开 sync-journal.json，模拟恰好在删日志一步失败：备份记录同样仍在。
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;

            let fx = Fixture::new().await;
            fx.interrupt(3, false).await;
            let journal_path = store::meta_dir(&fx.version_dir).join(SYNC_JOURNAL_FILE);
            // FILE_SHARE_READ = 1：允许 load_journal 读，但拦住 remove_file。
            let lock = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&journal_path)
                .unwrap();

            assert!(
                finish_journal(&fx.version_dir, NAME, FinishMode::Revert, NOW)
                    .await
                    .is_err()
            );
            drop(lock);
            assert!(
                store::load_journal(&fx.version_dir)
                    .await
                    .unwrap()
                    .is_some()
            );
            assert_eq!(store::list_backups(&fx.version_dir).await.unwrap().len(), 2);

            finish_journal(&fx.version_dir, NAME, FinishMode::Complete, NOW)
                .await
                .unwrap();
            assert_eq!(store::list_backups(&fx.version_dir).await.unwrap().len(), 2);
            assert!(
                rollback_target(&fx.version_dir, "v2")
                    .await
                    .unwrap()
                    .is_some()
            );
        }
    }
}
