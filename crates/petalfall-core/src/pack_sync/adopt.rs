//! 改用整合包的配置：更新时保留了玩家改过的 soft 文件之后，事后把它们换成整合包当前版本里的内容。
//!
//! 保留之后账本已记下新版的校验值，之后的计划判为没有变化，不会再给机会，所以这里对着当前版本的期望状态单独排一次
//! 应用：玩家那份进玩家备份（`origin` 为 `adopt`），放入整合包那份，账本记成落樱写下的样子，版本不变。覆盖文件从
//! 整合包本体里取，暂存区里没有就重新下载。回到上一版时，这几份玩家备份随换成当前版本的那次更新一起放回。

use std::collections::{HashMap, HashSet};

use super::apply::{self, JournalInputs};
use super::backups::ensure_space;
use super::disk::{self, DiskRequest};
use super::error::SyncError;
use super::model::{
    Action, DesiredState, DiskFile, FileFetch, ItemNote, LineChange, PathKey, Plan, PlanItem,
    Rewrite, StagingDir, StashClass, SyncOutcome, VersionRef,
};
use super::planner::landing;
use super::policy::FilePolicy;
use super::staging::discard_staging;
use super::store::{
    self, FileOrigin, HistoryEntry, HistoryKind, JournalKind, LedgerFile, Lenient, Provenance,
    SyncState,
};
use super::task::{
    BoundSource, desired_for, preflight, seen_manifest, staged_bytes, stop_if_cancelled,
    until_cancelled,
};
use crate::error::Result;
use crate::event::{EventSink, InstallPhase};
use crate::facade::Petalfall;
use crate::instance_install::{PhaseAnnouncer, now_millis};
use crate::pack_desired_curseforge::DesiredPurpose;
use crate::pack_signed::read_binding;
use crate::pack_signed::source::signed_version_id;

impl Petalfall {
    /// 此刻可以改用整合包版本的配置，按比较键排序，写法取盘上的。只读本机，不联网。
    ///
    /// 只列曾在某次更新里「保留现有内容」的文件（更新记录的 `soft_kept`），且此刻仍是 soft 策略、不是保持不要、
    /// 盘上与落樱写下的不同（玩家改过）、也与整合包当前声明的不同。带着应用日志或还没建账时为空：账本此刻不可信。
    /// 签名整合包缓存的已验签清单不是当前这一版时也为空。
    pub async fn adoptable_pack_files(&self, id: &str) -> Result<Vec<String>> {
        let dir = self.existing_instance_dir(id).await?;
        if store::load_journal(&dir).await?.is_some() {
            return Ok(Vec::new());
        }
        let Some(state) = store::load_state(&dir).await? else {
            return Ok(Vec::new());
        };
        let kept: HashSet<PathKey> = store::load_history(&dir)
            .await?
            .entries
            .iter()
            .flat_map(|entry| &entry.soft_kept)
            .map(|path| PathKey::of(path))
            .collect();
        let candidates: Vec<&LedgerFile> = state
            .files
            .iter()
            .filter(|file| {
                !file.kept_away
                    && file.effective_policy() == FilePolicy::Soft
                    && kept.contains(&PathKey::of(&file.path))
            })
            .collect();
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        // 签名整合包改用时只能取缓存的已验签清单，那是见过的最高一版：回到上一版之后、查到新版还没更新时它不是
        // 当前这一版，改用必然被拒，这时不列。
        if let Some(binding) = read_binding(&dir).await? {
            let current = state
                .pack
                .version
                .as_ref()
                .map(|version| &version.version_id);
            let seen = seen_manifest(&dir, &binding).await?;
            if seen.is_none_or(|seen| {
                current != Some(&signed_version_id(&seen.manifest.release.stamp))
            }) {
                return Ok(Vec::new());
            }
        }
        let requests: Vec<DiskRequest> = candidates
            .iter()
            .map(|file| DiskRequest {
                want_sha1: false,
                ..disk::ledger_request(file)
            })
            .collect();
        let found = disk::snapshot_skipping_links(&dir, &requests, Some(&state)).await?;
        let mut adoptable: Vec<(PathKey, String)> = candidates
            .into_iter()
            .filter_map(|file| {
                let key = PathKey::of(&file.path);
                let on_disk = found.files.get(&key)?;
                let modified = on_disk.checksum != file.written || on_disk.size != file.size;
                let differs = on_disk.checksum != file.pack || on_disk.size != file.pack_size;
                (modified && differs).then(|| (key, on_disk.path.clone()))
            })
            .collect();
        adoptable.sort();
        Ok(adoptable.into_iter().map(|(_, path)| path).collect())
    }

    /// 把 `paths` 里的配置换成整合包当前版本里的内容：玩家那份进玩家备份，账本记成整合包的样子，记一条 `adopt`
    /// 更新记录。盘上已经与整合包那份相同的只改账本，不动文件。
    ///
    /// 每个路径都要在账本里、不是保持不要、在当前版本里且是 soft 策略，否则报 [`SyncError::AdoptUnavailable`]，
    /// 什么都不动；平台整合包的账本不在 `modpack.json` 记的版本上、签名整合包缓存的清单已不是当前这一版时同样报它。
    /// 应用日志写下之前看取消，之后做完为止，同更新任务。
    pub async fn adopt_pack_files(
        &self,
        id: &str,
        paths: &[String],
        task_id: &str,
        events: Option<&EventSink>,
    ) -> Result<SyncOutcome> {
        let announcer = PhaseAnnouncer::new(
            events,
            vec![
                InstallPhase::ModpackSyncAdopt,
                InstallPhase::ModpackSyncApply,
            ],
        );
        announcer.enter(InstallPhase::ModpackSyncAdopt);
        let (bound, desired, ledger) = until_cancelled(self, async {
            let bound = preflight(self, id).await?;
            let ledger = store::load_state(&bound.version_dir)
                .await?
                .ok_or(SyncError::AdoptUnavailable)?;
            let current = ledger
                .pack
                .version
                .as_ref()
                .ok_or(SyncError::AdoptUnavailable)?
                .version_id
                .clone();
            let desired = match &bound.source {
                BoundSource::Platform {
                    binding,
                    current: recorded,
                    ..
                } => {
                    if *recorded != current {
                        return Err(SyncError::AdoptUnavailable.into());
                    }
                    if let Some(list) = self.active_revocations() {
                        crate::pack_gate::ensure_version_not_revoked(id, binding, &current, list)?;
                    }
                    desired_for(self, binding, &current, DesiredPurpose::Target).await?
                }
                BoundSource::Signed { binding } => {
                    let seen = seen_manifest(&bound.version_dir, binding)
                        .await?
                        .filter(|seen| signed_version_id(&seen.manifest.release.stamp) == current)
                        .ok_or(SyncError::AdoptUnavailable)?;
                    self.build_signed_desired(&bound.name, binding, &seen, false)
                        .await?
                }
            };
            Ok((bound, desired, ledger))
        })
        .await?;
        let version_dir = bound.version_dir.as_path();
        let current = ledger
            .pack
            .version
            .clone()
            .expect("取期望状态之前已核对账本记着当前版本");

        let wanted = adopt_targets(&desired, &ledger, paths)?;
        let requests: Vec<DiskRequest> = wanted
            .iter()
            .map(|(_, tracked)| disk::ledger_request(tracked))
            .collect();
        let on_disk =
            until_cancelled(self, disk::snapshot(version_dir, &requests, Some(&ledger))).await?;
        let plan = adopt_plan(&desired, &ledger, &current, &wanted, &on_disk.files)?;
        crate::pack_gate::ensure_ledger_files_not_revoked(
            id,
            self.active_revocations(),
            &plan.ledger_after,
        )?;

        let staging = StagingDir::for_target(version_dir, &desired);
        let from_pack = plan.items.iter().any(|item| {
            desired
                .files
                .iter()
                .any(|file| file.key == item.key && matches!(file.fetch, FileFetch::PackEntry(_)))
        });
        let pack_bytes = if from_pack { desired.pack.size } else { 0 };
        ensure_space(version_dir, staged_bytes(&plan.items) + pack_bytes).await?;
        // 覆盖文件只在整合包本体里：暂存区里有核对得上的一份就直接用，没有就重新下载。
        let staged_pack = if from_pack {
            Some(
                self.stage_pack_verified(&staging, &desired.pack, events)
                    .await?,
            )
        } else {
            None
        };
        let pack_path = staged_pack
            .as_ref()
            .map_or(std::path::Path::new(""), |pack| pack.path.as_path());
        let staged = self
            .stage_files(&staging, pack_path, &plan, &desired, events)
            .await?;
        crate::pack_gate::ensure_staged_not_revoked(
            id,
            self.active_revocations(),
            &plan.ledger_after,
            &staged,
        )
        .await?;
        stop_if_cancelled(self)?;

        announcer.enter(InstallPhase::ModpackSyncApply);
        let now = now_millis();
        let update_id = now.to_string();
        let history = adopt_history(&update_id, now, &plan, &ledger);
        let modpack_before = match &bound.source {
            BoundSource::Platform { modpack, .. } => Some(modpack.as_ref()),
            BoundSource::Signed { .. } => None,
        };
        let (journal, backups) = until_cancelled(
            self,
            apply::build_journal(
                version_dir,
                id,
                JournalInputs {
                    update_id: &update_id,
                    task_id,
                    kind: JournalKind::Adopt,
                    plan: &plan,
                    staged: &staged,
                    // 包记录不变：这次没有换版本，整包只是用来取覆盖文件。
                    staged_pack: None,
                    staging: &staging,
                    loader: None,
                    ledger_before: Some(&ledger),
                    modpack_before,
                    desired: &desired,
                    history,
                    now,
                },
            ),
        )
        .await?;
        announcer.check()?;
        stop_if_cancelled(self)?;
        let outcome = apply::run_journal_with(version_dir, id, journal, backups, || {
            self.mark_apply_committed();
        })
        .await?;
        // 暂存区只是这次的中间产物，删不掉不影响实例，过期清理会再删一次。
        if let Err(err) = discard_staging(&staging).await {
            tracing::warn!(
                path = %staging.root.display(),
                error = %err,
                "删除改用整合包配置的暂存区失败"
            );
        }
        Ok(outcome)
    }
}

/// 要改用的每个路径在账本里的那一条，按比较键去重。路径对不上可改用的文件（不在账本或当前版本里、保持不要、
/// 不是 soft 策略、改写后不该放下）时整次拒绝：界面给的清单已经过时。
fn adopt_targets<'l>(
    desired: &DesiredState,
    ledger: &'l SyncState,
    paths: &[String],
) -> Result<Vec<(PathKey, &'l LedgerFile)>> {
    let index = ledger.index();
    let offered: HashMap<&PathKey, _> =
        desired.files.iter().map(|file| (&file.key, file)).collect();
    let mut seen = HashSet::new();
    let mut wanted = Vec::new();
    for path in paths {
        let key = PathKey::of(path);
        if !seen.insert(key.clone()) {
            continue;
        }
        let usable = offered.get(&key).is_some_and(|file| {
            file.policy == FilePolicy::Soft && !matches!(file.rewrite, Some(Rewrite::Removed))
        });
        let tracked = index
            .get(&key)
            .copied()
            .filter(|tracked| !tracked.kept_away);
        match (usable, tracked) {
            (true, Some(tracked)) => wanted.push((key, tracked)),
            _ => return Err(SyncError::AdoptUnavailable.into()),
        }
    }
    wanted.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(wanted)
}

/// 版本不变的一份计划：盘上与整合包那份不同的排成换掉，玩家那份进玩家备份；已经相同的不排，只把账本记成整合包
/// 写下的样子。放入的文件落地后的 written、大小、sha1 与修改时刻由排日志时从暂存区补齐。盘上已经没有的（清单
/// 给出之后被删了）同样当作清单过时，整次拒绝。
fn adopt_plan(
    desired: &DesiredState,
    ledger: &SyncState,
    current: &VersionRef,
    wanted: &[(PathKey, &LedgerFile)],
    on_disk: &HashMap<PathKey, DiskFile>,
) -> Result<Plan> {
    let by_key: HashMap<&PathKey, _> = desired.files.iter().map(|file| (&file.key, file)).collect();
    let mut items = Vec::new();
    let mut refreshed: HashMap<PathKey, LedgerFile> = HashMap::new();
    let mut download_bytes = 0;
    for (key, tracked) in wanted {
        let file = by_key[key];
        let found = on_disk.get(key).ok_or(SyncError::AdoptUnavailable)?;
        let (expected, expected_size) = landing(file);
        let record = LedgerFile {
            pack: file.pack.clone(),
            pack_size: file.size,
            written: expected.clone(),
            size: expected_size,
            from_version: Some(current.version_id.clone()),
            ..(*tracked).clone()
        };
        if found.checksum == *expected && found.size == expected_size {
            refreshed.insert(
                key.clone(),
                LedgerFile {
                    mtime_ms: found.mtime_ms,
                    sha1: found.sha1.clone().or(record.sha1.clone()),
                    ..record
                },
            );
            continue;
        }
        if file.origin == FileOrigin::Remote {
            download_bytes += file.size;
        }
        items.push(PlanItem {
            key: key.clone(),
            path: found.path.clone(),
            action: Action::Replace {
                stash: StashClass::Player,
            },
            policy: FilePolicy::Soft,
            origin: file.origin,
            provenance: tracked
                .provenance
                .known()
                .copied()
                .unwrap_or(Provenance::Unknown),
            project_id: tracked.project_id.clone(),
            title: None,
            as_disabled: found.disabled,
            expect: Some(expected.clone()),
            size: expected_size,
            notes: vec![ItemNote::PlayerModified],
        });
        refreshed.insert(key.clone(), record);
    }
    let mut ledger_after = ledger.clone();
    for file in &mut ledger_after.files {
        if let Some(fresh) = refreshed.remove(&PathKey::of(&file.path)) {
            *file = fresh;
        }
    }
    Ok(Plan {
        from: Some(current.clone()),
        target: current.clone(),
        target_key: desired.key(),
        line_change: LineChange::Same,
        items,
        unchanged: 0,
        tracked_before: ledger.files.iter().filter(|file| !file.kept_away).count(),
        download_bytes,
        ledger_after,
        backfill: None,
    })
}

/// `adopt` 记录：两端都是当前版本，换下进备份的玩家文件列在 `player_backed_up`。
fn adopt_history(id: &str, at: u64, plan: &Plan, ledger: &SyncState) -> HistoryEntry {
    HistoryEntry {
        id: id.to_owned(),
        at,
        kind: Lenient::Known(HistoryKind::Adopt),
        from: plan.from.clone(),
        to: plan.target.clone(),
        minecraft_from: Some(ledger.pack.minecraft.clone()),
        minecraft_to: Some(ledger.pack.minecraft.clone()),
        loader_from: ledger.pack.loader.clone(),
        loader_to: ledger.pack.loader.clone(),
        added: Vec::new(),
        updated: Vec::new(),
        removed: Vec::new(),
        bundled_changed: Vec::new(),
        scripts_changed: 0,
        player_backed_up: plan
            .items
            .iter()
            .filter(|item| matches!(item.action, Action::Replace { .. }))
            .map(|item| item.path.clone())
            .collect(),
        soft_kept: Vec::new(),
        not_placed: Vec::new(),
        unlinked: Vec::new(),
        disabled_maybe_reenabled: Vec::new(),
        backup_ids: Vec::new(),
        update_notes: None,
        extra: Default::default(),
    }
}
