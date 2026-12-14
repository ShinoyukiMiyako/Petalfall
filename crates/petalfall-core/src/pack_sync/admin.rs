//! 整合包卡要的状态、版本表、更新记录、清备份与跟随级别，以及回到上一版、处理中断的两个任务。
//!
//! 入口都只找实例目录、不读版本 JSON：应用中途断掉时版本 JSON 可能正被换下，此刻读不出，而处理中断与查看
//! 状态恰恰要在这种时候能用。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use petalfall_modpack::SafeRelativePath;
use petalfall_modplatform::Platform;

use super::apply::run_journal_with;
use super::backups::{
    backup_usage, clear_backups, rollback_journal, rollback_target, rotate_backups, target_visible,
};
use super::disk::{DiskRequest, ledger_request, snapshot_skipping_links};
use super::error::SyncError;
use super::model::{
    BackupClear, BackupUsage, Binding, FinishMode, ManagedMod, PackLine, PathKey, RollbackTarget,
    StagingDir, SyncOutcome, SyncStatus, VersionChoice, VersionRef,
};
use super::policy::is_mod_path;
use super::resume::{finish_journal, pending_apply};
use super::staging::discard_staging;
use super::store::{
    ApplyJournal, BACKUP_RECORD_FILE, FollowLevel, HistoryEntry, JournalKind, Lenient, Pause,
    PauseReason, SYNC_STAGING_DIR, Subscription, SyncState, backup_dir, list_backups, load_history,
    load_journal, load_state, load_subscription, meta_dir, update_subscription,
};
use super::summary::is_downgrade_versions;
use super::task::{apply_signed_settle, settle_subscription};
use crate::error::{CoreError, Result};
use crate::event::{EventSink, InstallPhase};
use crate::facade::Petalfall;
use crate::instance_install::{PhaseAnnouncer, now_millis};
use crate::modpack::{InstanceModpack, natural_versions_of, read_instance_modpack};
use crate::pack_signed::source::{parse_signed_version_id, signed_version_id};
use crate::pack_signed::{SignedBinding, read_binding, update_binding_in_place};

impl Petalfall {
    /// 整合包卡要的全部本机状态，不联网。没有 `modpack.json` 且不是签名整合包时报
    /// [`SyncError::NotPlatformPack`]；本地文件导入与自托管签名档实例照常返回。
    pub async fn modpack_sync_status(&self, id: &str) -> Result<SyncStatus> {
        let dir = self.existing_instance_dir(id).await?;
        let state = load_state(&dir).await?;
        let pending = pending_apply(&dir).await?;
        let backups = backup_usage(&dir).await?;
        // 应用到一半时账本还是旧的，盘上已经换了一部分，拿它标「来自整合包」会标错。
        let managed_mods = match (&pending, &state) {
            (None, Some(state)) => managed_mods(&dir, state).await?,
            _ => Vec::new(),
        };

        let Some(modpack) = read_instance_modpack(&dir).await? else {
            let Some(signed) = read_binding(&dir).await? else {
                return Err(SyncError::NotPlatformPack { id: id.to_owned() }.into());
            };
            let current = signed_current_version(&signed, state.as_ref());
            let rollback_target = match &current {
                Some(current) => rollback_target(&dir, &current.version_id).await?,
                None => None,
            };
            return Ok(SyncStatus {
                established: state.as_ref().map(|state| state.established.clone()),
                binding: None,
                current,
                loader: state.as_ref().and_then(|state| state.pack.loader.clone()),
                minecraft: state.as_ref().map(|state| state.pack.minecraft.clone()),
                pack_sha512_known: false,
                level: FollowLevel::Auto,
                delay_24h: false,
                paused: signed
                    .paused
                    .then_some(Lenient::Known(PauseReason::Rollback)),
                delisted: None,
                modified_versions: Vec::new(),
                pending,
                backups,
                rollback_target,
                managed_mods,
            });
        };

        let subscription = load_subscription(&dir).await?;
        let current = current_version(&modpack, state.as_ref());
        let rollback_target = match &current {
            Some(current) => rollback_target(&dir, &current.version_id).await?,
            None => None,
        };
        Ok(SyncStatus {
            established: state.as_ref().map(|state| state.established.clone()),
            binding: binding_of(&modpack),
            current,
            loader: modpack.loader.clone(),
            minecraft: Some(modpack.minecraft.clone()),
            pack_sha512_known: state
                .as_ref()
                .is_some_and(|state| state.pack.sha512.is_some()),
            level: follow_level(subscription.as_ref(), &modpack),
            delay_24h: subscription
                .as_ref()
                .is_some_and(|subscription| subscription.delay_24h),
            paused: subscription
                .as_ref()
                .and_then(|subscription| subscription.paused.as_ref())
                .map(|pause| pause.reason.clone()),
            delisted: subscription
                .as_ref()
                .and_then(|subscription| subscription.delisted.clone()),
            modified_versions: subscription
                .iter()
                .flat_map(|subscription| &subscription.modified_versions)
                .map(|modified| modified.version_id.clone())
                .collect(),
            pending,
            backups,
            rollback_target,
            managed_mods,
        })
    }

    /// 版本下拉：平台上公开可用的版本，发布时刻新到旧。
    pub async fn list_modpack_versions(&self, id: &str) -> Result<Vec<VersionChoice>> {
        let dir = self.existing_instance_dir(id).await?;
        let modpack = require_modpack(&dir, id).await?;
        let binding = platform_binding(&modpack, id)?;
        let state = load_state(&dir).await?;
        let subscription = load_subscription(&dir).await?;
        let current = current_version(&modpack, state.as_ref());
        let line = PackLine {
            minecraft: modpack.minecraft.clone(),
            loader: modpack.loader.as_ref().map(|loader| loader.kind),
        };
        let modified = subscription
            .map(|subscription| subscription.modified_versions)
            .unwrap_or_default();
        match binding.platform {
            Platform::Modrinth => {
                self.modrinth_pack_versions(&binding, current.as_ref(), &line, &modified)
                    .await
            }
            Platform::CurseForge => {
                self.curseforge_pack_versions(&binding, current.as_ref(), &line, &modified)
                    .await
            }
        }
    }

    /// 更新记录，新的在前。没有记录文件时为空。
    pub async fn modpack_update_history(&self, id: &str) -> Result<Vec<HistoryEntry>> {
        let dir = self.existing_instance_dir(id).await?;
        let mut entries = load_history(&dir).await?.entries;
        entries.reverse();
        Ok(entries)
    }

    /// 清掉备份，返回清完之后的占用。带着应用日志时拒绝：日志的移出位置就在备份区里，清掉就撤不回去了。
    pub async fn clear_modpack_backups(&self, id: &str, which: BackupClear) -> Result<BackupUsage> {
        let dir = self.existing_instance_dir(id).await?;
        ensure_no_journal(&dir, id).await?;
        clear_backups(&dir, which).await
    }

    /// 这一版只收「不跟随」与「提示」，本地文件导入的实例只收「不跟随」。
    /// 设为「提示」时同时解除暂停，「不跟随」保留。
    pub async fn set_modpack_follow_level(&self, id: &str, level: FollowLevel) -> Result<()> {
        let dir = self.existing_instance_dir(id).await?;
        let modpack = require_modpack(&dir, id).await?;
        let local = modpack.platform.is_none();
        let accepted = match level {
            FollowLevel::None => true,
            FollowLevel::Prompt => !local,
            FollowLevel::Auto => false,
        };
        if !accepted {
            return Err(SyncError::LevelUnsupported {
                level: level_name(level).to_owned(),
            }
            .into());
        }
        // 本地文件导入的实例没有订阅文件时本来就按不跟随；不为它写一份标着平台来源的订阅。
        if local && load_subscription(&dir).await?.is_none() {
            return Ok(());
        }
        update_subscription(&dir, |subscription| {
            subscription.level = Lenient::Known(level);
            // 启动前门禁和后台检查只对「自动」看暂停，「提示」级别下暂停不起作用，所以选「提示」就是恢复跟随；
            // 「自动」的暂停由 enable_auto_follow 清
            if level == FollowLevel::Prompt {
                subscription.paused = None;
            }
        })
        .await
    }

    /// 回到上一版要占住的基底：还原后的实例版本 JSON 继承的原版与加载器。
    pub async fn rollback_bases(&self, id: &str, backup_id: &str) -> Result<Vec<String>> {
        let dir = self.existing_instance_dir(id).await?;
        ensure_no_journal(&dir, id).await?;
        let current_version_id = match read_instance_modpack(&dir).await? {
            Some(modpack) => modpack.version_id,
            None => {
                let signed = read_binding(&dir)
                    .await?
                    .ok_or_else(|| SyncError::NotPlatformPack { id: id.to_owned() })?;
                let state = load_state(&dir).await?;
                signed_current_version(&signed, state.as_ref()).map(|v| v.version_id)
            }
        };
        rollback_target_for_version(&dir, current_version_id.as_deref(), backup_id).await?;
        let record = list_backups(&dir)
            .await?
            .into_iter()
            .find(|record| record.backup_id == backup_id)
            .ok_or(SyncError::NoRollbackTarget)?;
        if let Some(before) = record.modpack_before.as_ref() {
            Ok(natural_versions_of(
                &before.minecraft,
                before.loader.as_ref(),
            ))
        } else if let Some(ledger) = record.ledger_before.as_ref() {
            Ok(natural_versions_of(
                &ledger.pack.minecraft,
                ledger.pack.loader.as_ref(),
            ))
        } else {
            Err(incomplete_backup(&dir, backup_id, "modpack_before"))
        }
    }

    /// 完成或撤回没做完的更新要占住的基底：日志前后两份 modpack.json 各自的自然版本目录。
    pub async fn pending_bases(&self, id: &str) -> Result<Vec<String>> {
        let dir = self.existing_instance_dir(id).await?;
        let journal = load_journal(&dir)
            .await?
            .ok_or_else(|| SyncError::NothingPending { id: id.to_owned() })?;
        let mut bases = natural_versions_of(
            &journal.modpack_before.minecraft,
            journal.modpack_before.loader.as_ref(),
        );
        for base in natural_versions_of(
            &journal.modpack_after.minecraft,
            journal.modpack_after.loader.as_ref(),
        ) {
            if !bases.contains(&base) {
                bases.push(base);
            }
        }
        Ok(bases)
    }

    /// 回到上一版：把上一次更新换下的文件、账本、modpack.json 与版本 JSON 换回来，并暂停跟随。
    ///
    /// `backup_id` 必须是此刻的回滚目标。`allow_unlisted` 为真时不向平台核对上一版还在不在（离线也能回去）；
    /// 为假时核对，看不见报 [`SyncError::RollbackTargetUnlisted`]，请求失败照实报错。应用日志写下之前看取消，
    /// 之后不看。
    pub async fn rollback_modpack(
        &self,
        id: &str,
        backup_id: &str,
        allow_unlisted: bool,
        task_id: &str,
        events: Option<&EventSink>,
    ) -> Result<SyncOutcome> {
        let phases = PhaseAnnouncer::new(events, vec![InstallPhase::ModpackSyncRestore]);
        phases.enter(InstallPhase::ModpackSyncRestore);
        let dir = self.existing_instance_dir(id).await?;
        ensure_no_journal(&dir, id).await?;
        let modpack = read_instance_modpack(&dir).await?;
        let signed = if modpack.is_none() {
            Some(
                read_binding(&dir)
                    .await?
                    .ok_or_else(|| SyncError::NotPlatformPack { id: id.to_owned() })?,
            )
        } else {
            None
        };
        // 有回滚目标就说明更新过、建过账；账本此刻不在，就没法知道要换下哪些文件。
        let ledger = load_state(&dir).await?.ok_or(SyncError::NoRollbackTarget)?;
        let current_version_id = match (&modpack, &signed) {
            (Some(mp), _) => mp.version_id.clone(),
            (None, Some(binding)) => {
                signed_current_version(binding, Some(&ledger)).map(|v| v.version_id)
            }
            (None, None) => unreachable!(),
        };
        let target =
            rollback_target_for_version(&dir, current_version_id.as_deref(), backup_id).await?;
        if let Some(list) = self.active_revocations() {
            if let Some(signed_binding) = &signed
                && let Ok(signer) =
                    petalfall_base::minisign::SignerKey::from_base64(&signed_binding.signer)
                && list.is_signer_revoked(&signer)
            {
                return Err(crate::error::CoreError::PackRevoked {
                    id: id.to_owned(),
                    scope: "signer",
                });
            }
            let binding = modpack.as_ref().and_then(binding_of);
            crate::pack_gate::ensure_backup_not_revoked(&dir, id, binding.as_ref(), &target, list)
                .await?;
        }
        if let Some(mp) = &modpack
            && !allow_unlisted
        {
            let binding = platform_binding(mp, id)?;
            if !target_visible(self, &binding, &target.version.version_id).await? {
                return Err(SyncError::RollbackTargetUnlisted {
                    version_id: target.version.version_id.clone(),
                }
                .into());
            }
        }
        let now = now_millis();
        let update_id = now.to_string();
        let (journal, backups) = rollback_journal(
            &dir,
            id,
            &target,
            &ledger,
            modpack.as_ref(),
            &update_id,
            task_id,
            now,
        )
        .await?;
        if self.is_cancelled() {
            return Err(petalfall_modpack::Error::Cancelled.into());
        }
        let outcome = run_journal_with(&dir, id, journal, backups, || {
            self.mark_apply_committed();
        })
        .await?;
        if signed.is_some() {
            let target_stamp = parse_signed_version_id(&outcome.version.version_id);
            update_binding_in_place(&dir, |binding| {
                binding.paused = true;
                if let Some(stamp) = target_stamp {
                    binding.applied = Some(stamp);
                }
                true
            })
            .await?;
        } else {
            pause_after_rollback(&dir, now).await?;
        }
        rotate_backups(&dir, now).await?;
        phases.check()?;
        Ok(outcome)
    }

    /// 完成或撤回上次没做完的更新（或回到上一版）。全程不看取消：日志从一开始就在，做到一半停下只会再留一份
    /// 没做完的。完成时按原流程补齐订阅状态（回滚写暂停；更新按降级写暂停、清过期下架信号、推后见过的最晚
    /// 发布时刻并清理这次更新的暂存区）。
    pub async fn finish_modpack_update(
        &self,
        id: &str,
        mode: FinishMode,
        events: Option<&EventSink>,
    ) -> Result<SyncOutcome> {
        let phases = PhaseAnnouncer::new(events, vec![InstallPhase::ModpackSyncResume]);
        phases.enter(InstallPhase::ModpackSyncResume);
        let dir = self.existing_instance_dir(id).await?;
        let journal = load_journal(&dir).await?;
        if mode == FinishMode::Complete
            && let (Some(list), Some(journal)) = (self.active_revocations(), &journal)
        {
            if let Some(signed_binding) = read_binding(&dir).await?
                && let Ok(signer) =
                    petalfall_base::minisign::SignerKey::from_base64(&signed_binding.signer)
                && list.is_signer_revoked(&signer)
            {
                return Err(crate::error::CoreError::PackRevoked {
                    id: id.to_owned(),
                    scope: "signer",
                });
            }
            let binding = read_instance_modpack(&dir)
                .await?
                .and_then(|modpack| binding_of(&modpack));
            crate::pack_gate::ensure_journal_not_revoked(&dir, id, binding.as_ref(), journal, list)
                .await?;
        }
        let now = now_millis();
        let outcome = finish_journal(&dir, id, mode, now).await?;
        if mode == FinishMode::Complete
            && let Some(journal) = &journal
        {
            if journal.is_signed() {
                match journal.kind.known() {
                    Some(JournalKind::Rollback) => {
                        let target_stamp = parse_signed_version_id(&journal.to_version.version_id);
                        update_binding_in_place(&dir, |binding| {
                            binding.paused = true;
                            if let Some(stamp) = target_stamp {
                                binding.applied = Some(stamp);
                            }
                            true
                        })
                        .await?;
                    }
                    Some(JournalKind::Update) => {
                        let settle = journal.signed_settle();
                        let fallback_stamp =
                            parse_signed_version_id(&journal.to_version.version_id);
                        update_binding_in_place(&dir, |binding| {
                            if let Some(payload) = settle.as_ref() {
                                apply_signed_settle(binding, payload);
                            } else {
                                binding.paused = false;
                                if let Some(stamp) = fallback_stamp {
                                    binding.applied = Some(stamp);
                                }
                            }
                            true
                        })
                        .await?;
                    }
                    // 改用配置不换版本，绑定不用结算。
                    Some(JournalKind::Adopt) | None => {}
                }
            } else {
                match journal.kind.known() {
                    Some(JournalKind::Rollback) => pause_after_rollback(&dir, now).await?,
                    Some(JournalKind::Update) => {
                        let downgrade = is_downgrade_versions(
                            journal.from_version.as_ref(),
                            &journal.to_version,
                        );
                        update_subscription(&dir, |subscription| {
                            settle_subscription(subscription, &journal.to_version, downgrade, now);
                        })
                        .await?;
                    }
                    Some(JournalKind::Adopt) | None => {}
                }
            }
        }
        // 中断的那次没走到轮换：完成后旧备份可能多出一份，回到上一版的那份 blob 已移回实例。
        rotate_backups(&dir, now).await?;
        if mode == FinishMode::Complete
            && let Some(journal) = &journal
            && matches!(
                journal.kind.known(),
                Some(JournalKind::Update | JournalKind::Adopt)
            )
        {
            for root in staging_dirs_of(&dir, journal) {
                let staging = StagingDir { root };
                if let Err(err) = discard_staging(&staging).await {
                    tracing::warn!(
                        path = %staging.root.display(),
                        error = %err,
                        "删除这次整合包更新的暂存区失败"
                    );
                }
            }
        }
        phases.check()?;
        Ok(outcome)
    }

    /// 实例带着应用日志时报 SyncError::ApplyPending；启动、计划、更新、回滚与清备份前调。
    pub async fn ensure_no_pending_apply(&self, id: &str) -> Result<()> {
        let dir = self.existing_instance_dir(id).await?;
        ensure_no_journal(&dir, id).await
    }
}

async fn ensure_no_journal(dir: &Path, id: &str) -> Result<()> {
    match load_journal(dir).await? {
        Some(journal) => Err(SyncError::ApplyPending {
            id: id.to_owned(),
            to_version: journal.to_version.version_id,
        }
        .into()),
        None => Ok(()),
    }
}

async fn require_modpack(dir: &Path, id: &str) -> Result<InstanceModpack> {
    read_instance_modpack(dir)
        .await?
        .ok_or_else(|| SyncError::NotPlatformPack { id: id.to_owned() }.into())
}

fn binding_of(modpack: &InstanceModpack) -> Option<Binding> {
    Some(Binding {
        platform: modpack.platform?,
        project_id: modpack.project_id.clone()?,
    })
}

/// 跟随的平台工程。本地文件导入（没有平台或工程）报不是平台整合包。
fn platform_binding(modpack: &InstanceModpack, id: &str) -> Result<Binding> {
    binding_of(modpack).ok_or_else(|| SyncError::NotPlatformPack { id: id.to_owned() }.into())
}

/// 实例此刻的整合包版本：以 modpack.json 的版本 id 为准；账本记着同一个版本时取它的称呼（含发布时刻）。
fn current_version(modpack: &InstanceModpack, state: Option<&SyncState>) -> Option<VersionRef> {
    let version_id = modpack.version_id.as_deref()?;
    let recorded = state
        .and_then(|state| state.pack.version.as_ref())
        .filter(|version| version.version_id == version_id);
    Some(recorded.cloned().unwrap_or_else(|| VersionRef {
        version_id: version_id.to_owned(),
        version_number: modpack.version.clone(),
        name: None,
        published_at: None,
    }))
}

/// 没有订阅文件时平台实例按「提示」、本地文件导入按「不跟随」。认不出的级别（更新的版本写的）按「提示」：
/// 级别决定的是要不要打扰玩家，取保守的那一档。
fn follow_level(subscription: Option<&Subscription>, modpack: &InstanceModpack) -> FollowLevel {
    match subscription.map(|subscription| &subscription.level) {
        Some(Lenient::Known(level)) => *level,
        Some(Lenient::Unknown(_)) => FollowLevel::Prompt,
        None if modpack.platform.is_none() => FollowLevel::None,
        None => FollowLevel::Prompt,
    }
}

fn level_name(level: FollowLevel) -> &'static str {
    match level {
        FollowLevel::None => "none",
        FollowLevel::Prompt => "prompt",
        FollowLevel::Auto => "auto",
    }
}

/// 签名档实例此刻的整合包版本：优先账本记录的称呼，缺失时由绑定 `applied` 构造。
fn signed_current_version(
    binding: &SignedBinding,
    state: Option<&SyncState>,
) -> Option<VersionRef> {
    if let Some(version) = state.and_then(|state| state.pack.version.as_ref()) {
        return Some(version.clone());
    }
    let applied = binding.applied.as_ref()?;
    Some(VersionRef {
        version_id: signed_version_id(applied),
        version_number: None,
        name: None,
        published_at: None,
    })
}

/// 此刻的回滚目标，且正是 `backup_id` 那一份；否则报没有可以回到的上一版（目标已变或已被清掉）。
async fn rollback_target_for_version(
    dir: &Path,
    current: Option<&str>,
    backup_id: &str,
) -> Result<RollbackTarget> {
    let Some(current) = current else {
        return Err(SyncError::NoRollbackTarget.into());
    };
    rollback_target(dir, current)
        .await?
        .filter(|target| target.pack_backup == backup_id)
        .ok_or_else(|| SyncError::NoRollbackTarget.into())
}

/// pack 类备份缺了回到上一版必需的一项：记录读得出却不完整，照实报读不懂。
fn incomplete_backup(dir: &Path, backup_id: &str, field: &'static str) -> CoreError {
    CoreError::JsonFileInvalid {
        path: backup_dir(dir, backup_id).join(BACKUP_RECORD_FILE),
        source: <serde_json::Error as serde::de::Error>::missing_field(field),
    }
}

async fn pause_after_rollback(dir: &Path, now: u64) -> Result<()> {
    update_subscription(dir, |subscription| {
        subscription.paused = Some(Pause {
            reason: Lenient::Known(PauseReason::Rollback),
            at: now,
            extra: Default::default(),
        });
        subscription.clear_takedown_ack();
    })
    .await
}

/// 找出这次更新日志对应的暂存目录（都在 `.petalfall/sync-staging/` 下一层）：
/// 步骤的 `staged` 记着实际放过文件的目录；没有放入文件的更新按目标版本与包 `sha512` 推回。
fn staging_dirs_of(version_dir: &Path, journal: &ApplyJournal) -> BTreeSet<PathBuf> {
    let mut dirs = BTreeSet::new();
    let staging_root = meta_dir(version_dir).join(SYNC_STAGING_DIR);
    for step in &journal.steps {
        let Some(staged) = step.staged.as_deref() else {
            continue;
        };
        let Ok(safe) = SafeRelativePath::new(staged) else {
            continue;
        };
        let mut parts = safe.as_str().split('/');
        if parts.next() == Some(SYNC_STAGING_DIR)
            && let Some(sub) = parts.next()
        {
            dirs.insert(staging_root.join(sub));
        }
    }
    if let Some(sha512) = journal.ledger_after.pack.sha512.as_deref() {
        let sha_prefix: String = sha512.chars().take(8).collect();
        let dir_name = format!("{}-{sha_prefix}", journal.to_version.version_id);
        if SafeRelativePath::new(&dir_name).is_ok_and(|safe| !safe.as_str().contains('/')) {
            dirs.insert(staging_root.join(dir_name));
        }
    }
    dirs
}

/// 账本里落在 mods/ 顶层、不是「保持不要」、盘上在（原名或停用名）的 Mod。改没改过走对盘的快路径：大小与
/// 修改时间都对上直接取账本值，否则算校验值与 written 比。
async fn managed_mods(dir: &Path, state: &SyncState) -> Result<Vec<ManagedMod>> {
    let tracked: Vec<_> = state
        .files
        .iter()
        .filter(|file| !file.kept_away && is_mod_path(&file.path))
        .collect();
    if tracked.is_empty() {
        return Ok(Vec::new());
    }
    // 只看改没改过，不要 sha1：算法口径与计划的对盘一致。
    let requests: Vec<DiskRequest> = tracked
        .iter()
        .map(|file| DiskRequest {
            want_sha1: false,
            ..ledger_request(file)
        })
        .collect();
    let disk = snapshot_skipping_links(dir, &requests, Some(state)).await?;
    let mut mods: Vec<ManagedMod> = tracked
        .into_iter()
        .filter_map(|file| {
            let found = disk.files.get(&PathKey::of(&file.path))?;
            let file_name = found
                .path
                .rsplit_once('/')
                .map_or(found.path.as_str(), |(_, name)| name);
            Some(ManagedMod {
                path: found.path.clone(),
                file_name: file_name.to_owned(),
                disabled: found.disabled,
                modified: found.checksum != file.written || found.size != file.size,
                project_id: file.project_id.clone(),
            })
        })
        .collect();
    mods.sort_by_key(|managed| PathKey::of(&managed.path));
    Ok(mods)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use petalfall_modpack::{PackFormat, PackLoader, PackLoaderKind};
    use serde_json::json;
    use tokio::sync::mpsc;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::PetalfallConfig;
    use crate::event::CoreEvent;
    use crate::modpack::{MODPACK_INFO_SCHEMA, write_instance_modpack};
    use crate::pack_sync::hash::{Checksum, ChecksumAlgo, checksum_bytes, mark_bytes};
    use crate::pack_sync::model::PendingApply;
    use crate::pack_sync::policy::FilePolicy;
    use crate::pack_sync::steps::{INSTANCE_JSON_TARGET, StepContext, forward};
    use crate::pack_sync::store::{
        ApplyJournal, BackupClass, BackupFile, BackupOrigin, BackupRecord, DelistKind,
        DelistSignal, Established, FileOrigin, HashSource, HistoryKind, HistoryMod, JournalStep,
        LedgerFile, ModifiedVersion, PackRecord, Provenance, SYNC_BACKUP_FORMAT,
        SYNC_JOURNAL_FORMAT, SYNC_STATE_FORMAT, append_history, meta_dir, save_backup_record,
        save_journal, save_state,
    };

    const INSTANCE: &str = "Petal Pack";
    const PROJECT: &str = "Sakura01";
    /// 把实例从 Ver1 带到 Ver2 的那次更新。
    const UPDATE: &str = "1767229200000";
    const PACK_BACKUP: &str = "1767229200000-pack";
    const PLAYER_BACKUP: &str = "1767229200000-player";
    const STAGING: &str = "sync-staging/Ver2-abcdef12";
    /// 一个不会有人应答的地址：不该联网的用例万一发了请求，立刻失败而不是打到真实平台上。
    const OFFLINE: &str = "http://127.0.0.1:1";

    const A1: &[u8] = b"a-v1";
    const A2: &[u8] = b"a-v2";
    const B1: &[u8] = b"b-v1";
    const B2: &[u8] = b"b-v2";
    const B_PLAYER: &[u8] = b"b-player";
    const OLD: &[u8] = b"old-v1";
    const NEW: &[u8] = b"new-v2";
    const MINE: &[u8] = b"mine";
    const JSON1: &[u8] = br#"{"id":"Petal Pack","inheritsFrom":"1.20.1","v":1}"#;
    const JSON2: &[u8] = br#"{"id":"Petal Pack","inheritsFrom":"1.20.1","v":2}"#;
    const INSTANCE_JSON: &str = "Petal Pack.json";

    struct Fixture {
        _tmp: tempfile::TempDir,
        petalfall: Petalfall,
        dir: PathBuf,
    }

    async fn fixture(base: &str) -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = Petalfall::for_test(
            PetalfallConfig::default(),
            tmp.path().to_path_buf(),
            tmp.path().to_path_buf(),
        )
        .with_modrinth_base(base);
        let dir = tmp.path().join("versions").join(INSTANCE);
        tokio::fs::create_dir_all(meta_dir(&dir)).await.unwrap();
        Fixture {
            _tmp: tmp,
            petalfall,
            dir,
        }
    }

    fn version(id: &str, number: &str, published: &str) -> VersionRef {
        VersionRef {
            version_id: id.into(),
            version_number: Some(number.into()),
            name: Some(format!("Petal Pack {number}")),
            published_at: Some(published.into()),
        }
    }

    fn v1() -> VersionRef {
        version("Ver1", "1.0.0", "2026-01-01T00:00:00Z")
    }

    fn v2() -> VersionRef {
        version("Ver2", "1.1.0", "2026-02-01T00:00:00Z")
    }

    fn fabric(loader: &str) -> Option<PackLoader> {
        Some(PackLoader {
            kind: PackLoaderKind::Fabric,
            version: loader.into(),
        })
    }

    fn modpack(version: &VersionRef, loader: &str) -> InstanceModpack {
        InstanceModpack {
            schema: MODPACK_INFO_SCHEMA,
            format: PackFormat::Modrinth,
            platform: Some(Platform::Modrinth),
            project_id: Some(PROJECT.into()),
            version_id: Some(version.version_id.clone()),
            name: "Petal Pack".into(),
            version: version.version_number.clone(),
            minecraft: "1.20.1".into(),
            loader: fabric(loader),
            remote_files: 3,
            override_files: 0,
            installed_at: 1_767_225_600,
            recommended_ram_mb: None,
            source_format: None,
        }
    }

    fn before_pack() -> InstanceModpack {
        modpack(&v1(), "0.15.11")
    }

    fn after_pack() -> InstanceModpack {
        modpack(&v2(), "0.16.0")
    }

    fn ledger_file(path: &str, bytes: &[u8], project: &str) -> LedgerFile {
        let checksum = checksum_bytes(bytes, ChecksumAlgo::Sha1);
        LedgerFile {
            path: path.into(),
            origin: Lenient::Known(FileOrigin::Remote),
            policy: Lenient::Known(FilePolicy::Managed),
            pack: checksum.clone(),
            pack_size: bytes.len() as u64,
            written: checksum,
            size: bytes.len() as u64,
            mtime_ms: None,
            sha512: None,
            sha1: None,
            provenance: Lenient::Known(Provenance::Platform),
            project_id: Some(project.into()),
            version_id: None,
            from_version: None,
            kept_away: false,
            extra: Default::default(),
        }
    }

    fn ledger(version: &VersionRef, loader: &str, files: Vec<LedgerFile>) -> SyncState {
        SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                platform: Some(Platform::Modrinth),
                project_id: Some(PROJECT.into()),
                version: Some(version.clone()),
                sha512: Some("e".repeat(128)),
                size: Some(4096),
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.20.1".into(),
                loader: fabric(loader),
                extra: Default::default(),
            },
            files,
            extra: Default::default(),
        }
    }

    /// 更新之前（Ver1）的账本：b.jar 记的是整合包的那份，盘上却是玩家改过的。
    fn ledger_v1() -> SyncState {
        ledger(
            &v1(),
            "0.15.11",
            vec![
                ledger_file("mods/a.jar", A1, "AAAA"),
                ledger_file("mods/b.jar", B1, "BBBB"),
                ledger_file("mods/old.jar", OLD, "OOOO"),
            ],
        )
    }

    fn ledger_v2() -> SyncState {
        ledger(
            &v2(),
            "0.16.0",
            vec![
                ledger_file("mods/a.jar", A2, "AAAA"),
                ledger_file("mods/b.jar", B2, "BBBB"),
                ledger_file("mods/new.jar", NEW, "NNNN"),
            ],
        )
    }

    fn history_entry(id: &str, kind: HistoryKind, backup_ids: &[&str]) -> HistoryEntry {
        HistoryEntry {
            id: id.into(),
            at: 1_767_229_200_000,
            kind: Lenient::Known(kind),
            from: Some(v1()),
            to: v2(),
            minecraft_from: Some("1.20.1".into()),
            minecraft_to: Some("1.20.1".into()),
            loader_from: fabric("0.15.11"),
            loader_to: fabric("0.16.0"),
            added: vec![HistoryMod {
                path: "mods/new.jar".into(),
                project_id: Some("NNNN".into()),
                title: None,
                provenance: Lenient::Known(Provenance::Platform),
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
            backup_ids: backup_ids.iter().map(|id| (*id).to_owned()).collect(),
            update_notes: None,
            extra: Default::default(),
        }
    }

    fn backup_file(path: &str, blob: &str, bytes: &[u8]) -> BackupFile {
        BackupFile {
            path: path.into(),
            blob: blob.into(),
            mark: mark_bytes(bytes),
            disabled: false,
            extra: Default::default(),
        }
    }

    async fn put(dir: &Path, relative: &str, bytes: &[u8]) {
        let path = dir.join(relative);
        tokio::fs::create_dir_all(path.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(path, bytes).await.unwrap();
    }

    async fn read(dir: &Path, relative: &str) -> Option<Vec<u8>> {
        match tokio::fs::read(dir.join(relative)).await {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => panic!("读 {relative}：{err}"),
        }
    }

    async fn assert_files(dir: &Path, expected: &[(&str, Option<&[u8]>)]) {
        for (relative, bytes) in expected {
            assert_eq!(read(dir, relative).await.as_deref(), *bytes, "{relative}");
        }
    }

    /// 更新之前盘上的样子：账本外的 mine.jar 自始至终不该被动。
    async fn assert_before_update(dir: &Path) {
        assert_files(
            dir,
            &[
                ("mods/a.jar", Some(A1)),
                ("mods/b.jar", Some(B_PLAYER)),
                ("mods/old.jar", Some(OLD)),
                ("mods/new.jar", None),
                ("mods/mine.jar", Some(MINE)),
                (INSTANCE_JSON, Some(JSON1)),
            ],
        )
        .await;
    }

    /// 账本里每个文件的落点与 written，按落点排序。
    fn written(state: &SyncState) -> Vec<(String, Checksum)> {
        let mut files: Vec<_> = state
            .files
            .iter()
            .map(|file| (file.path.clone(), file.written.clone()))
            .collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        files
    }

    fn phases(rx: &mut mpsc::UnboundedReceiver<CoreEvent>) -> Vec<(Vec<InstallPhase>, usize)> {
        let mut seen = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let CoreEvent::Phase { plan, index } = event {
                seen.push((plan, index));
            }
        }
        seen
    }

    /// 从 Ver1 更新到 Ver2 之后的实例：a.jar 换了新版，玩家改过的 b.jar 进了玩家备份后换回整合包的，old.jar
    /// 进了整合包备份，new.jar 是新放的，版本 JSON 换了一份；mine.jar 不在账本里。两份备份照那次更新写下的样子放好。
    async fn updated_instance(dir: &Path) {
        for (relative, bytes) in [
            ("mods/a.jar", A2),
            ("mods/b.jar", B2),
            ("mods/new.jar", NEW),
            ("mods/mine.jar", MINE),
            (INSTANCE_JSON, JSON2),
        ] {
            put(dir, relative, bytes).await;
        }
        write_instance_modpack(dir, &after_pack()).await.unwrap();
        save_state(dir, &ledger_v2()).await.unwrap();

        let pack = backup_dir(dir, PACK_BACKUP);
        put(&pack, "blobs/0.bak", A1).await;
        put(&pack, "blobs/1.bak", OLD).await;
        put(&pack, "blobs/2.bak", JSON1).await;
        save_backup_record(
            dir,
            &BackupRecord {
                format: SYNC_BACKUP_FORMAT,
                backup_id: PACK_BACKUP.into(),
                update_id: UPDATE.into(),
                class: Lenient::Known(BackupClass::Pack),
                origin: Lenient::Known(BackupOrigin::Update),
                created_at: 1_767_229_200_000,
                version: Some(v1()),
                replaced_by: Some("Ver2".into()),
                files: vec![
                    backup_file("mods/a.jar", "blobs/0.bak", A1),
                    backup_file("mods/old.jar", "blobs/1.bak", OLD),
                ],
                added: vec!["mods/new.jar".into()],
                ledger_before: Some(ledger_v1()),
                modpack_before: Some(before_pack()),
                instance_json_blob: Some("blobs/2.bak".into()),
                filled_lines_before: Default::default(),
                extra: Default::default(),
            },
        )
        .await
        .unwrap();

        let player = backup_dir(dir, PLAYER_BACKUP);
        put(&player, "blobs/0.bak", B_PLAYER).await;
        save_backup_record(
            dir,
            &BackupRecord {
                format: SYNC_BACKUP_FORMAT,
                backup_id: PLAYER_BACKUP.into(),
                update_id: UPDATE.into(),
                class: Lenient::Known(BackupClass::Player),
                origin: Lenient::Known(BackupOrigin::Update),
                created_at: 1_767_229_200_000,
                version: Some(v1()),
                replaced_by: Some("Ver2".into()),
                files: vec![backup_file("mods/b.jar", "blobs/0.bak", B_PLAYER)],
                added: Vec::new(),
                ledger_before: None,
                modpack_before: None,
                instance_json_blob: None,
                filled_lines_before: Default::default(),
                extra: Default::default(),
            },
        )
        .await
        .unwrap();

        append_history(
            dir,
            history_entry(UPDATE, HistoryKind::Update, &[PACK_BACKUP, PLAYER_BACKUP]),
        )
        .await
        .unwrap();
    }

    /// 从 Ver1 更新到 Ver2、走完前两步时断掉的实例：a.jar 已换成新版，old.jar 已进备份，new.jar 与版本 JSON
    /// 还在暂存区。`kind` 是日志的种类。
    async fn interrupted_update(dir: &Path, kind: JournalKind) {
        for (relative, bytes) in [
            ("mods/a.jar", A1),
            ("mods/old.jar", OLD),
            ("mods/mine.jar", MINE),
            (INSTANCE_JSON, JSON1),
        ] {
            put(dir, relative, bytes).await;
        }
        let ledger_before = ledger(
            &v1(),
            "0.15.11",
            vec![
                ledger_file("mods/a.jar", A1, "AAAA"),
                ledger_file("mods/old.jar", OLD, "OOOO"),
            ],
        );
        let ledger_after = ledger(
            &v2(),
            "0.16.0",
            vec![
                ledger_file("mods/a.jar", A2, "AAAA"),
                ledger_file("mods/new.jar", NEW, "NNNN"),
            ],
        );
        write_instance_modpack(dir, &before_pack()).await.unwrap();
        save_state(dir, &ledger_before).await.unwrap();

        let meta = meta_dir(dir);
        put(&meta, &format!("{STAGING}/files/a.bin"), A2).await;
        put(&meta, &format!("{STAGING}/files/new.bin"), NEW).await;
        put(&meta, &format!("{STAGING}/instance.json"), JSON2).await;
        let stash = |n: usize| format!("sync-backups/{PACK_BACKUP}/blobs/{n}.bak");
        let step = |target: &str,
                    before: Option<&[u8]>,
                    after: Option<&[u8]>,
                    stash: Option<String>,
                    staged: Option<String>| JournalStep {
            target: target.into(),
            before: before.map(mark_bytes),
            after: after.map(mark_bytes),
            stash,
            staged,
            extra: Default::default(),
        };
        let steps = vec![
            step(
                "mods/a.jar",
                Some(A1),
                Some(A2),
                Some(stash(0)),
                Some(format!("{STAGING}/files/a.bin")),
            ),
            step("mods/old.jar", Some(OLD), None, Some(stash(1)), None),
            step(
                "mods/new.jar",
                None,
                Some(NEW),
                None,
                Some(format!("{STAGING}/files/new.bin")),
            ),
            step(
                INSTANCE_JSON_TARGET,
                Some(JSON1),
                Some(JSON2),
                Some(stash(2)),
                Some(format!("{STAGING}/instance.json")),
            ),
        ];
        save_backup_record(
            dir,
            &BackupRecord {
                format: SYNC_BACKUP_FORMAT,
                backup_id: PACK_BACKUP.into(),
                update_id: UPDATE.into(),
                class: Lenient::Known(BackupClass::Pack),
                origin: Lenient::Known(BackupOrigin::Update),
                created_at: 1_767_229_200_000,
                version: Some(v1()),
                replaced_by: Some("Ver2".into()),
                files: vec![
                    backup_file("mods/a.jar", "blobs/0.bak", A1),
                    backup_file("mods/old.jar", "blobs/1.bak", OLD),
                ],
                added: vec!["mods/new.jar".into()],
                ledger_before: Some(ledger_before.clone()),
                modpack_before: Some(before_pack()),
                instance_json_blob: Some("blobs/2.bak".into()),
                filled_lines_before: Default::default(),
                extra: Default::default(),
            },
        )
        .await
        .unwrap();
        save_journal(
            dir,
            &ApplyJournal {
                format: SYNC_JOURNAL_FORMAT,
                update_id: UPDATE.into(),
                task_id: "task-update".into(),
                kind: Lenient::Known(kind),
                created_at: 1_767_229_200_000,
                from_version: Some(v1()),
                to_version: v2(),
                steps: steps.clone(),
                ledger_before: Some(ledger_before),
                ledger_after,
                modpack_before: before_pack(),
                modpack_after: after_pack(),
                history: history_entry(UPDATE, HistoryKind::Update, &[PACK_BACKUP]),
                backup_ids: vec![PACK_BACKUP.into()],
                refreshed_mod_defaults: Vec::new(),
                restored_mod_defaults: Default::default(),
                extra: Default::default(),
            },
        )
        .await
        .unwrap();
        let cx = StepContext {
            version_dir: dir,
            instance_name: INSTANCE,
        };
        for step in &steps[..2] {
            forward(&cx, step).await.unwrap();
        }
    }

    fn platform_version(id: &str, status: &str) -> serde_json::Value {
        json!({
            "id": id,
            "project_id": PROJECT,
            "name": format!("Petal Pack {id}"),
            "version_number": "1.0.0",
            "version_type": "release",
            "status": status,
            "date_published": "2026-01-01T00:00:00Z",
            "game_versions": ["1.20.1"],
            "loaders": ["fabric"],
            "files": [{
                "hashes": {"sha1": "0123456789abcdef0123456789abcdef01234567"},
                "url": format!("https://cdn.modrinth.com/data/{PROJECT}/versions/{id}/pack.mrpack"),
                "filename": "pack.mrpack",
                "primary": true,
                "size": 4096
            }]
        })
    }

    async fn mount_version(server: &MockServer, id: &str, response: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(format!("/version/{id}")))
            .respond_with(response)
            .mount(server)
            .await;
    }

    async fn request_paths(server: &MockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .expect("mock 记录请求")
            .iter()
            .map(|request| request.url.path().to_owned())
            .collect()
    }

    fn pending_error(result: Result<impl std::fmt::Debug>) {
        match result {
            Err(CoreError::PackSync(SyncError::ApplyPending { id, to_version })) => {
                assert_eq!(id, INSTANCE);
                assert_eq!(to_version, "Ver2");
            }
            other => panic!("应报上次的更新没有完成，实际为 {other:?}"),
        }
    }

    fn not_platform(result: Result<impl std::fmt::Debug>, id: &str) {
        assert!(
            matches!(
                &result,
                Err(CoreError::PackSync(SyncError::NotPlatformPack { id: reported })) if reported == id
            ),
            "{result:?}"
        );
    }

    // ---- 不依赖其他模块实现的用例 ----

    /// 带着应用日志时，启动前的检查、清备份、回到上一版与它的占用都报上次的更新没有完成，日志与盘上不动。
    #[tokio::test]
    async fn an_unfinished_apply_blocks_commands_that_touch_the_instance() {
        let fx = fixture(OFFLINE).await;
        interrupted_update(&fx.dir, JournalKind::Update).await;

        pending_error(fx.petalfall.ensure_no_pending_apply(INSTANCE).await);
        pending_error(
            fx.petalfall
                .clear_modpack_backups(INSTANCE, BackupClear::All)
                .await,
        );
        pending_error(fx.petalfall.rollback_bases(INSTANCE, PACK_BACKUP).await);
        pending_error(
            fx.petalfall
                .rollback_modpack(INSTANCE, PACK_BACKUP, true, "task-rollback", None)
                .await,
        );

        assert!(load_journal(&fx.dir).await.unwrap().is_some());
        assert!(
            backup_dir(&fx.dir, PACK_BACKUP)
                .join("blobs/0.bak")
                .is_file()
        );
        assert_files(
            &fx.dir,
            &[
                ("mods/a.jar", Some(A2)),
                ("mods/old.jar", None),
                ("mods/new.jar", None),
                (INSTANCE_JSON, Some(JSON1)),
            ],
        )
        .await;
    }

    /// 没有应用日志时放行；实例不存在报未安装。
    #[tokio::test]
    async fn no_journal_passes_and_a_missing_instance_is_not_installed() {
        let fx = fixture(OFFLINE).await;
        updated_instance(&fx.dir).await;

        fx.petalfall
            .ensure_no_pending_apply(INSTANCE)
            .await
            .unwrap();
        let missing = fx.petalfall.ensure_no_pending_apply("missing").await;
        assert!(
            matches!(&missing, Err(CoreError::VersionNotInstalled { id }) if id == "missing"),
            "{missing:?}"
        );
    }

    /// 处理中断要占住的基底：日志前后两份 modpack.json 的原版与加载器，重复的只列一次；没有日志报没有未完成的更新。
    #[tokio::test]
    async fn pending_bases_cover_both_sides_of_the_journal() {
        let fx = fixture(OFFLINE).await;
        let none = fx.petalfall.pending_bases(INSTANCE).await;
        assert!(
            matches!(&none, Err(CoreError::PackSync(SyncError::NothingPending { id })) if id == INSTANCE),
            "{none:?}"
        );

        interrupted_update(&fx.dir, JournalKind::Update).await;

        assert_eq!(
            fx.petalfall.pending_bases(INSTANCE).await.unwrap(),
            vec![
                "1.20.1".to_owned(),
                "fabric-loader-0.15.11-1.20.1".to_owned(),
                "fabric-loader-0.16.0-1.20.1".to_owned(),
            ]
        );
    }

    /// 更新记录新的在前；没有记录文件时为空。
    #[tokio::test]
    async fn history_lists_newest_first() {
        let fx = fixture(OFFLINE).await;
        assert!(
            fx.petalfall
                .modpack_update_history(INSTANCE)
                .await
                .unwrap()
                .is_empty()
        );

        for id in ["1", "2", "3"] {
            append_history(&fx.dir, history_entry(id, HistoryKind::Update, &[]))
                .await
                .unwrap();
        }

        let ids: Vec<String> = fx
            .petalfall
            .modpack_update_history(INSTANCE)
            .await
            .unwrap()
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        assert_eq!(ids, ["3", "2", "1"]);
    }

    /// 跟随级别：平台实例收「不跟随」与「提示」，「自动」不收；本地文件导入的只收「不跟随」，没有订阅文件时
    /// 也不为它写一份；没有 modpack.json 报不是平台整合包。
    #[tokio::test]
    async fn follow_level_accepts_only_none_and_prompt() {
        let fx = fixture(OFFLINE).await;
        not_platform(
            fx.petalfall
                .set_modpack_follow_level(INSTANCE, FollowLevel::None)
                .await,
            INSTANCE,
        );

        write_instance_modpack(&fx.dir, &after_pack())
            .await
            .unwrap();
        fx.petalfall
            .set_modpack_follow_level(INSTANCE, FollowLevel::None)
            .await
            .unwrap();
        let stored = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert_eq!(stored.level, Lenient::Known(FollowLevel::None));
        fx.petalfall
            .set_modpack_follow_level(INSTANCE, FollowLevel::Prompt)
            .await
            .unwrap();
        let stored = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert_eq!(stored.level, Lenient::Known(FollowLevel::Prompt));
        let auto = fx
            .petalfall
            .set_modpack_follow_level(INSTANCE, FollowLevel::Auto)
            .await;
        assert!(
            matches!(&auto, Err(CoreError::PackSync(SyncError::LevelUnsupported { level })) if level == "auto"),
            "{auto:?}"
        );
        assert_eq!(
            load_subscription(&fx.dir).await.unwrap().unwrap().level,
            Lenient::Known(FollowLevel::Prompt)
        );

        let local = fixture(OFFLINE).await;
        write_instance_modpack(
            &local.dir,
            &InstanceModpack {
                platform: None,
                project_id: None,
                version_id: None,
                ..before_pack()
            },
        )
        .await
        .unwrap();
        let prompt = local
            .petalfall
            .set_modpack_follow_level(INSTANCE, FollowLevel::Prompt)
            .await;
        assert!(
            matches!(&prompt, Err(CoreError::PackSync(SyncError::LevelUnsupported { level })) if level == "prompt"),
            "{prompt:?}"
        );
        local
            .petalfall
            .set_modpack_follow_level(INSTANCE, FollowLevel::None)
            .await
            .unwrap();
        assert_eq!(load_subscription(&local.dir).await.unwrap(), None);
    }

    /// 「提示」级别下暂停不起作用：设为「提示」就是恢复跟随，清掉暂停、级别不变，下架信号不动；
    /// 「不跟随」保留暂停。
    #[tokio::test]
    async fn choosing_prompt_resumes_following_and_keeps_the_level() {
        let fx = fixture(OFFLINE).await;
        write_instance_modpack(&fx.dir, &after_pack())
            .await
            .unwrap();
        let signal = DelistSignal {
            kind: Lenient::Known(DelistKind::Version),
            version_id: "Ver2".into(),
            seen_at: 1_767_229_300_000,
            extra: Default::default(),
        };
        update_subscription(&fx.dir, |subscription| {
            subscription.level = Lenient::Known(FollowLevel::Prompt);
            subscription.paused = Some(Pause {
                reason: Lenient::Known(PauseReason::Rollback),
                at: 1_767_229_300_000,
                extra: Default::default(),
            });
            subscription.delisted = Some(signal.clone());
        })
        .await
        .unwrap();

        fx.petalfall
            .set_modpack_follow_level(INSTANCE, FollowLevel::None)
            .await
            .unwrap();
        let stored = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert_eq!(stored.level, Lenient::Known(FollowLevel::None));
        assert_eq!(
            stored.paused.map(|pause| pause.reason),
            Some(Lenient::Known(PauseReason::Rollback))
        );

        fx.petalfall
            .set_modpack_follow_level(INSTANCE, FollowLevel::Prompt)
            .await
            .unwrap();
        let stored = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert_eq!(stored.level, Lenient::Known(FollowLevel::Prompt));
        assert_eq!(stored.paused, None);
        assert_eq!(stored.delisted, Some(signal));
        let status = fx.petalfall.modpack_sync_status(INSTANCE).await.unwrap();
        assert_eq!(status.level, FollowLevel::Prompt);
        assert_eq!(status.paused, None);
    }

    /// 没有 modpack.json 的实例查状态与版本表都报不是平台整合包；本地文件导入的查版本表同样如此，都不联网。
    #[tokio::test]
    async fn version_list_needs_a_platform_pack() {
        let fx = fixture(OFFLINE).await;
        not_platform(fx.petalfall.modpack_sync_status(INSTANCE).await, INSTANCE);
        not_platform(fx.petalfall.list_modpack_versions(INSTANCE).await, INSTANCE);

        write_instance_modpack(
            &fx.dir,
            &InstanceModpack {
                platform: None,
                project_id: None,
                version_id: None,
                ..before_pack()
            },
        )
        .await
        .unwrap();
        not_platform(fx.petalfall.list_modpack_versions(INSTANCE).await, INSTANCE);
    }

    /// CurseForge 版本下拉：只留状态可用的文件，标出同线、当前、更新（含小数秒比较）与被改过标记，
    /// 按发布时刻新到旧、同刻按文件 id 降序，且不下推加载器。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curseforge_version_list_filters_usable_and_sorts_newest_first() {
        use petalfall_modplatform::{MOD_FILES_PAGE_SIZE, file_status};

        let server = MockServer::start().await;
        let cf_file = |id: u32, date: &str, status: u8, available: bool, tags: &[&str]| {
            json!({
                "id": id,
                "modId": 925300u32,
                "displayName": format!("CF Pack {id}"),
                "fileName": format!("cf-pack-{id}.zip"),
                "releaseType": 1,
                "fileDate": date,
                "fileLength": 2048,
                "gameVersions": tags,
                "fileStatus": status,
                "isAvailable": available
            })
        };
        let files = vec![
            cf_file(
                101,
                "2026-01-01T00:00:00Z",
                file_status::APPROVED,
                true,
                &["1.20.1", "Fabric"],
            ),
            cf_file(
                102,
                "2026-01-01T00:00:00.500Z",
                file_status::RELEASED,
                true,
                &["1.20.1", "Fabric"],
            ),
            cf_file(
                103,
                "2026-01-01T00:00:00.5Z",
                file_status::APPROVED,
                true,
                &["1.21.1", "NeoForge"],
            ),
            cf_file(
                104,
                "2026-02-01T00:00:00Z",
                file_status::ARCHIVED,
                true,
                &["1.20.1", "Fabric"],
            ),
            cf_file(
                105,
                "2026-03-01T00:00:00Z",
                file_status::MALWARE_DETECTED,
                true,
                &["1.20.1", "Fabric"],
            ),
            cf_file(
                106,
                "2026-04-01T00:00:00Z",
                file_status::APPROVED,
                false,
                &["1.20.1", "Fabric"],
            ),
        ];
        Mock::given(method("GET"))
            .and(path("/v1/mods/925300/files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": files,
                "pagination": {
                    "index": 0,
                    "pageSize": MOD_FILES_PAGE_SIZE,
                    "resultCount": 6,
                    "totalCount": 6
                }
            })))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = Petalfall::for_test(
            PetalfallConfig::default(),
            tmp.path().to_path_buf(),
            tmp.path().to_path_buf(),
        )
        .with_curseforge_base(server.uri())
        .with_curseforge_key("test-cf-key");
        let dir = tmp.path().join("versions").join(INSTANCE);
        tokio::fs::create_dir_all(meta_dir(&dir)).await.unwrap();
        write_instance_modpack(
            &dir,
            &InstanceModpack {
                format: PackFormat::CurseForge,
                platform: Some(Platform::CurseForge),
                project_id: Some("925300".into()),
                version_id: Some("101".into()),
                ..before_pack()
            },
        )
        .await
        .unwrap();

        let versions = petalfall.list_modpack_versions(INSTANCE).await.unwrap();
        let ids: Vec<&str> = versions
            .iter()
            .map(|choice| choice.brief.version_id.as_str())
            .collect();
        assert_eq!(ids, vec!["103", "102", "101"]);

        assert!(!versions[0].same_line);
        assert!(versions[0].newer);
        assert!(!versions[0].current);

        assert!(versions[1].same_line);
        assert!(versions[1].newer);
        assert!(!versions[1].current);

        assert!(versions[2].same_line);
        assert!(!versions[2].newer);
        assert!(versions[2].current);

        let sent = server.received_requests().await.unwrap();
        assert_eq!(sent.len(), 1);
        assert!(!sent[0].url.query_pairs().any(|(k, _)| k == "modLoaderType"));
    }

    // ---- 要与对盘、备份、应用、续做的实现合在一起才跑得通的用例 ----

    /// 回到上一版：mods/ 与版本 JSON 换回更新之前的字节（含玩家备份里的那份），账本、modpack.json 换回更新
    /// 之前的，账本外的文件不动；写下回到上一版的暂停与记录。上一版在平台上还是 listed，只问了一次。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rollback_restores_the_bytes_from_before_the_update_and_pauses() {
        let server = MockServer::start().await;
        mount_version(
            &server,
            "Ver1",
            ResponseTemplate::new(200).set_body_json(platform_version("Ver1", "listed")),
        )
        .await;
        let fx = fixture(&server.uri()).await;
        updated_instance(&fx.dir).await;

        assert_eq!(
            fx.petalfall
                .rollback_bases(INSTANCE, PACK_BACKUP)
                .await
                .unwrap(),
            vec![
                "1.20.1".to_owned(),
                "fabric-loader-0.15.11-1.20.1".to_owned()
            ]
        );
        let (tx, mut rx) = mpsc::unbounded_channel();
        let committed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let outcome = fx
            .petalfall
            .clone()
            .with_apply_committed(std::sync::Arc::clone(&committed))
            .rollback_modpack(INSTANCE, PACK_BACKUP, false, "task-rollback", Some(&tx))
            .await
            .unwrap();
        assert!(committed.load(std::sync::atomic::Ordering::Acquire));

        assert_eq!(outcome.version.version_id, "Ver1");
        assert_before_update(&fx.dir).await;
        assert_eq!(
            read_instance_modpack(&fx.dir).await.unwrap(),
            Some(before_pack())
        );
        assert_eq!(
            written(&load_state(&fx.dir).await.unwrap().unwrap()),
            written(&ledger_v1())
        );
        assert!(load_journal(&fx.dir).await.unwrap().is_none());
        let subscription = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert_eq!(
            subscription.paused.map(|pause| pause.reason),
            Some(Lenient::Known(PauseReason::Rollback))
        );
        let history = fx.petalfall.modpack_update_history(INSTANCE).await.unwrap();
        assert_eq!(history[0].kind, Lenient::Known(HistoryKind::Rollback));
        assert_eq!(history[0].to.version_id, "Ver1");
        assert_eq!(request_paths(&server).await, ["/version/Ver1"]);
        assert_eq!(
            phases(&mut rx),
            [(vec![InstallPhase::ModpackSyncRestore], 0)]
        );
    }

    /// 上一版在平台上已不是 listed：不带 allow_unlisted 被拦下、实例不动；带上之后不再问平台，照常回去。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rollback_to_an_unlisted_version_needs_allow_unlisted() {
        let server = MockServer::start().await;
        mount_version(
            &server,
            "Ver1",
            ResponseTemplate::new(200).set_body_json(platform_version("Ver1", "unlisted")),
        )
        .await;
        let fx = fixture(&server.uri()).await;
        updated_instance(&fx.dir).await;

        let blocked = fx
            .petalfall
            .rollback_modpack(INSTANCE, PACK_BACKUP, false, "task-rollback", None)
            .await;
        assert!(
            matches!(
                &blocked,
                Err(CoreError::PackSync(SyncError::RollbackTargetUnlisted { version_id })) if version_id == "Ver1"
            ),
            "{blocked:?}"
        );
        assert_files(
            &fx.dir,
            &[("mods/a.jar", Some(A2)), ("mods/new.jar", Some(NEW))],
        )
        .await;
        assert_eq!(load_subscription(&fx.dir).await.unwrap(), None);
        let asked = request_paths(&server).await.len();

        fx.petalfall
            .rollback_modpack(INSTANCE, PACK_BACKUP, true, "task-rollback", None)
            .await
            .unwrap();

        assert_eq!(request_paths(&server).await.len(), asked);
        assert_before_update(&fx.dir).await;
    }

    /// 向平台核对上一版时请求失败：照实报错，不当成看不见，也不当成看得见；实例不动。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rollback_reports_a_failed_platform_check() {
        let server = MockServer::start().await;
        mount_version(&server, "Ver1", ResponseTemplate::new(500)).await;
        let fx = fixture(&server.uri()).await;
        updated_instance(&fx.dir).await;

        let failed = fx
            .petalfall
            .rollback_modpack(INSTANCE, PACK_BACKUP, false, "task-rollback", None)
            .await;

        assert!(
            matches!(
                &failed,
                Err(CoreError::ModPlatform(
                    petalfall_modplatform::Error::Status { status: 500, .. }
                ))
            ),
            "{failed:?}"
        );
        assert_files(&fx.dir, &[("mods/a.jar", Some(A2)), ("mods/old.jar", None)]).await;
        assert!(load_journal(&fx.dir).await.unwrap().is_none());
    }

    /// 传入的备份不是此刻的回滚目标：报没有可以回到的上一版，不联网。
    #[tokio::test]
    async fn rollback_rejects_a_backup_that_is_not_the_target() {
        let fx = fixture(OFFLINE).await;
        updated_instance(&fx.dir).await;

        for backup in [PLAYER_BACKUP, "1700000000000-pack"] {
            let result = fx
                .petalfall
                .rollback_modpack(INSTANCE, backup, false, "task-rollback", None)
                .await;
            assert!(
                matches!(
                    &result,
                    Err(CoreError::PackSync(SyncError::NoRollbackTarget))
                ),
                "{backup}: {result:?}"
            );
            let bases = fx.petalfall.rollback_bases(INSTANCE, backup).await;
            assert!(
                matches!(
                    &bases,
                    Err(CoreError::PackSync(SyncError::NoRollbackTarget))
                ),
                "{backup}: {bases:?}"
            );
        }
        assert_files(&fx.dir, &[("mods/a.jar", Some(A2))]).await;
    }

    /// 完成中断的更新：剩下的步骤做完，账本、modpack.json 换成更新之后的，日志删掉，记一条完成记录。
    #[tokio::test]
    async fn finishing_an_interrupted_update_completes_it() {
        let fx = fixture(OFFLINE).await;
        interrupted_update(&fx.dir, JournalKind::Update).await;

        let (tx, mut rx) = mpsc::unbounded_channel();
        let outcome = fx
            .petalfall
            .finish_modpack_update(INSTANCE, FinishMode::Complete, Some(&tx))
            .await
            .unwrap();

        assert_eq!(outcome.version.version_id, "Ver2");
        assert!(outcome.unlinked.is_empty());
        assert_files(
            &fx.dir,
            &[
                ("mods/a.jar", Some(A2)),
                ("mods/old.jar", None),
                ("mods/new.jar", Some(NEW)),
                ("mods/mine.jar", Some(MINE)),
                (INSTANCE_JSON, Some(JSON2)),
            ],
        )
        .await;
        assert_eq!(
            read_instance_modpack(&fx.dir).await.unwrap(),
            Some(after_pack())
        );
        let ledger = load_state(&fx.dir).await.unwrap().unwrap();
        assert_eq!(
            written(&ledger),
            [
                (
                    "mods/a.jar".to_owned(),
                    checksum_bytes(A2, ChecksumAlgo::Sha1)
                ),
                (
                    "mods/new.jar".to_owned(),
                    checksum_bytes(NEW, ChecksumAlgo::Sha1)
                ),
            ]
        );
        fx.petalfall
            .ensure_no_pending_apply(INSTANCE)
            .await
            .unwrap();
        let history = fx.petalfall.modpack_update_history(INSTANCE).await.unwrap();
        assert_eq!(history[0].kind, Lenient::Known(HistoryKind::Finish));
        assert_eq!(history[0].to.version_id, "Ver2");
        assert_eq!(
            load_subscription(&fx.dir)
                .await
                .unwrap()
                .and_then(|subscription| subscription.paused),
            None
        );
        assert_eq!(
            phases(&mut rx),
            [(vec![InstallPhase::ModpackSyncResume], 0)]
        );
    }

    /// 撤回中断的更新：做过的步骤移回，账本、modpack.json 换回更新之前的，这次的备份删掉，记一条撤回记录
    /// （从中断时的目标回到更新之前的版本）。
    #[tokio::test]
    async fn reverting_an_interrupted_update_puts_everything_back() {
        let fx = fixture(OFFLINE).await;
        interrupted_update(&fx.dir, JournalKind::Update).await;

        let outcome = fx
            .petalfall
            .finish_modpack_update(INSTANCE, FinishMode::Revert, None)
            .await
            .unwrap();

        assert_eq!(outcome.version.version_id, "Ver1");
        assert_files(
            &fx.dir,
            &[
                ("mods/a.jar", Some(A1)),
                ("mods/old.jar", Some(OLD)),
                ("mods/new.jar", None),
                ("mods/mine.jar", Some(MINE)),
                (INSTANCE_JSON, Some(JSON1)),
            ],
        )
        .await;
        assert_eq!(
            read_instance_modpack(&fx.dir).await.unwrap(),
            Some(before_pack())
        );
        let ledger = load_state(&fx.dir).await.unwrap().unwrap();
        assert_eq!(
            written(&ledger),
            [
                (
                    "mods/a.jar".to_owned(),
                    checksum_bytes(A1, ChecksumAlgo::Sha1)
                ),
                (
                    "mods/old.jar".to_owned(),
                    checksum_bytes(OLD, ChecksumAlgo::Sha1)
                ),
            ]
        );
        assert!(!backup_dir(&fx.dir, PACK_BACKUP).exists());
        fx.petalfall
            .ensure_no_pending_apply(INSTANCE)
            .await
            .unwrap();
        let history = fx.petalfall.modpack_update_history(INSTANCE).await.unwrap();
        assert_eq!(history[0].kind, Lenient::Known(HistoryKind::Revert));
        assert_eq!(
            history[0]
                .from
                .as_ref()
                .map(|from| from.version_id.as_str()),
            Some("Ver2")
        );
        assert_eq!(history[0].to.version_id, "Ver1");
    }

    /// 完成的是一次中断的回到上一版时，与没断过一样暂停跟随；没有未完成的更新时报没有可处理的。
    #[tokio::test]
    async fn finishing_an_interrupted_rollback_pauses_following() {
        let fx = fixture(OFFLINE).await;
        interrupted_update(&fx.dir, JournalKind::Rollback).await;

        fx.petalfall
            .finish_modpack_update(INSTANCE, FinishMode::Complete, None)
            .await
            .unwrap();

        let subscription = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert_eq!(
            subscription.paused.map(|pause| pause.reason),
            Some(Lenient::Known(PauseReason::Rollback))
        );
        let again = fx
            .petalfall
            .finish_modpack_update(INSTANCE, FinishMode::Complete, None)
            .await;
        assert!(
            matches!(&again, Err(CoreError::PackSync(SyncError::NothingPending { id })) if id == INSTANCE),
            "{again:?}"
        );
    }

    /// 续做完成中断的降级更新：写降级暂停、清掉指向旧版本的下架信号、推后 latest_seen_published_at、删暂存区；
    /// 撤回时不动订阅也不删暂存区。
    #[tokio::test]
    async fn completing_an_interrupted_downgrade_settles_subscription_and_discards_staging() {
        let setup_downgrade = || async {
            let fx = fixture(OFFLINE).await;
            interrupted_update(&fx.dir, JournalKind::Update).await;
            // 把日志两端对调成从 Ver2（2026-02-01）降到 Ver1（2026-01-01），并放一份整包在暂存区。
            let mut journal = load_journal(&fx.dir).await.unwrap().unwrap();
            journal.from_version = Some(v2());
            journal.to_version = v1();
            journal.history.from = Some(v2());
            journal.history.to = v1();
            save_journal(&fx.dir, &journal).await.unwrap();
            put(
                &meta_dir(&fx.dir),
                &format!("{STAGING}/pack.mrpack"),
                b"zip",
            )
            .await;
            update_subscription(&fx.dir, |subscription| {
                subscription.delisted = Some(DelistSignal {
                    kind: Lenient::Known(DelistKind::Version),
                    version_id: "Ver2".into(),
                    seen_at: 1_767_229_000_000,
                    extra: Default::default(),
                });
                subscription.latest_seen_published_at = Some("2025-12-01T00:00:00Z".into());
            })
            .await
            .unwrap();
            fx
        };

        // 完成降级：写 downgrade 暂停、清旧版本下架信号、更新 latest_seen_published_at、删暂存区。
        let fx = setup_downgrade().await;
        fx.petalfall
            .finish_modpack_update(INSTANCE, FinishMode::Complete, None)
            .await
            .unwrap();
        let subscription = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert_eq!(
            subscription.paused.map(|pause| pause.reason),
            Some(Lenient::Known(PauseReason::Downgrade))
        );
        assert_eq!(subscription.delisted, None);
        assert_eq!(
            subscription.latest_seen_published_at.as_deref(),
            Some("2026-01-01T00:00:00Z")
        );
        assert!(
            !meta_dir(&fx.dir).join(STAGING).exists(),
            "完成更新后这次的暂存目录应已删掉"
        );

        // 撤回降级：不写暂停、保留原下架信号、保留暂存目录供下次复用。
        let fx = setup_downgrade().await;
        fx.petalfall
            .finish_modpack_update(INSTANCE, FinishMode::Revert, None)
            .await
            .unwrap();
        let subscription = load_subscription(&fx.dir).await.unwrap().unwrap();
        assert_eq!(subscription.paused, None);
        assert_eq!(
            subscription
                .delisted
                .as_ref()
                .map(|s| s.version_id.as_str()),
            Some("Ver2")
        );
        assert!(meta_dir(&fx.dir).join(STAGING).exists());
    }

    /// 整合包卡的状态：建账来源、绑定、当前版本（取账本里的称呼）、跟随级别与暂停、下架信号、发布后被改过的
    /// 版本、备份占用与回滚目标；账本里落在 mods/ 顶层、盘上在的 Mod，玩家改过的标出来，停用的认得出，
    /// 「保持不要」的与 mods/ 以外的不列。
    #[tokio::test]
    async fn status_describes_the_card() {
        let fx = fixture(OFFLINE).await;
        updated_instance(&fx.dir).await;
        put(&fx.dir, "mods/b.jar", b"b-mine").await;
        tokio::fs::rename(
            fx.dir.join("mods/new.jar"),
            fx.dir.join("mods/new.jar.disabled"),
        )
        .await
        .unwrap();
        put(&fx.dir, "mods/away.jar", b"away").await;
        put(&fx.dir, "config/x.toml", b"x = 1").await;
        let mut state = ledger_v2();
        state.files.push(LedgerFile {
            kept_away: true,
            ..ledger_file("mods/away.jar", b"away", "WWWW")
        });
        state
            .files
            .push(ledger_file("config/x.toml", b"x = 1", "XXXX"));
        save_state(&fx.dir, &state).await.unwrap();
        let signal = DelistSignal {
            kind: Lenient::Known(DelistKind::Version),
            version_id: "Ver0".into(),
            seen_at: 1_767_229_300_000,
            extra: Default::default(),
        };
        update_subscription(&fx.dir, |subscription| {
            subscription.paused = Some(Pause {
                reason: Lenient::Known(PauseReason::Downgrade),
                at: 1_767_229_300_000,
                extra: Default::default(),
            });
            subscription.delisted = Some(signal.clone());
            subscription.modified_versions = vec![ModifiedVersion {
                version_id: "Ver2".into(),
                recorded_sha512: "e".repeat(128),
                seen_sha512: "f".repeat(128),
                seen_at: 1_767_229_300_000,
                extra: Default::default(),
            }];
        })
        .await
        .unwrap();

        let status = fx.petalfall.modpack_sync_status(INSTANCE).await.unwrap();

        assert_eq!(
            status.established,
            Some(Lenient::Known(Established::Import))
        );
        assert_eq!(
            status.binding,
            Some(Binding {
                platform: Platform::Modrinth,
                project_id: PROJECT.into(),
            })
        );
        assert_eq!(status.current, Some(v2()));
        assert_eq!(status.minecraft.as_deref(), Some("1.20.1"));
        assert_eq!(status.loader, fabric("0.16.0"));
        assert!(status.pack_sha512_known);
        assert_eq!(status.level, FollowLevel::Prompt);
        assert_eq!(status.paused, Some(Lenient::Known(PauseReason::Downgrade)));
        assert_eq!(status.delisted, Some(signal));
        assert_eq!(status.modified_versions, ["Ver2"]);
        assert_eq!(status.pending, None);
        let pack_ids: Vec<&str> = status
            .backups
            .pack
            .iter()
            .map(|backup| backup.backup_id.as_str())
            .collect();
        assert_eq!(pack_ids, [PACK_BACKUP]);
        assert_eq!(status.backups.pack[0].version.version_id, "Ver1");
        assert_eq!(status.backups.player_bytes, B_PLAYER.len() as u64);
        assert_eq!(
            status.backups.total_bytes,
            status.backups.pack[0].bytes + status.backups.player_bytes
        );
        let target = status.rollback_target.expect("应有回滚目标");
        assert_eq!(target.pack_backup, PACK_BACKUP);
        assert_eq!(target.player_backup.as_deref(), Some(PLAYER_BACKUP));
        assert_eq!(target.version.version_id, "Ver1");
        let managed = |path: &str, disabled: bool, modified: bool, project: &str| ManagedMod {
            path: path.into(),
            file_name: path.trim_start_matches("mods/").into(),
            disabled,
            modified,
            project_id: Some(project.into()),
        };
        assert_eq!(
            status.managed_mods,
            [
                managed("mods/a.jar", false, false, "AAAA"),
                managed("mods/b.jar", false, true, "BBBB"),
                managed("mods/new.jar", true, false, "NNNN"),
            ]
        );
    }

    /// 应用到一半：状态带出未完成的种类与两端版本，不列受管 Mod。
    #[tokio::test]
    async fn status_during_an_unfinished_apply_lists_no_managed_mods() {
        let fx = fixture(OFFLINE).await;
        interrupted_update(&fx.dir, JournalKind::Update).await;

        let status = fx.petalfall.modpack_sync_status(INSTANCE).await.unwrap();

        assert_eq!(
            status.pending,
            Some(PendingApply {
                kind: Lenient::Known(JournalKind::Update),
                from: Some(v1()),
                to: v2(),
                created_at: 1_767_229_200_000,
            })
        );
        assert!(status.managed_mods.is_empty());
    }

    /// 本地文件导入、还没建账的实例：没有绑定与当前版本，缺省不跟随。
    #[tokio::test]
    async fn local_import_status_does_not_follow() {
        let fx = fixture(OFFLINE).await;
        write_instance_modpack(
            &fx.dir,
            &InstanceModpack {
                platform: None,
                project_id: None,
                version_id: None,
                ..before_pack()
            },
        )
        .await
        .unwrap();

        let status = fx.petalfall.modpack_sync_status(INSTANCE).await.unwrap();

        assert_eq!(status.established, None);
        assert_eq!(status.binding, None);
        assert_eq!(status.current, None);
        assert_eq!(status.level, FollowLevel::None);
        assert!(!status.pack_sha512_known);
        assert_eq!(status.rollback_target, None);
        assert!(status.managed_mods.is_empty());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn status_skips_links_in_mods_instead_of_failing_with_alias() {
        let make_junction = |link: &Path, target: &Path| {
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::fs::create_dir_all(target).unwrap();
            let out = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        };

        // 1. 整个 mods/ 目录是目录联接：状态查询照常成功，managed_mods 为空，其余状态字段齐全。
        let fx = fixture(OFFLINE).await;
        updated_instance(&fx.dir).await;
        std::fs::remove_dir_all(fx.dir.join("mods")).unwrap();
        let shared = fx._tmp.path().join("shared-mods");
        make_junction(&fx.dir.join("mods"), &shared);
        std::fs::write(shared.join("a.jar"), A2).unwrap();

        let status = fx.petalfall.modpack_sync_status(INSTANCE).await.unwrap();
        assert_eq!(status.current, Some(v2()));
        assert_eq!(status.level, FollowLevel::Prompt);
        assert!(status.rollback_target.is_some());
        assert!(status.managed_mods.is_empty());

        // 2. mods/ 是正常目录，其中个别条目是联接：只跳过链接条目，其余正常 Mod 仍照常列出。
        let fx = fixture(OFFLINE).await;
        updated_instance(&fx.dir).await;
        std::fs::remove_file(fx.dir.join("mods/b.jar")).unwrap();
        make_junction(
            &fx.dir.join("mods/b.jar"),
            &fx._tmp.path().join("linked-mod"),
        );

        let status = fx.petalfall.modpack_sync_status(INSTANCE).await.unwrap();
        let names: Vec<&str> = status
            .managed_mods
            .iter()
            .map(|m| m.file_name.as_str())
            .collect();
        assert_eq!(names, vec!["a.jar", "new.jar"]);
    }

    #[tokio::test]
    async fn status_reflects_delay_24h_toggle() {
        let fx = fixture(OFFLINE).await;
        updated_instance(&fx.dir).await;

        let initial = fx.petalfall.modpack_sync_status(INSTANCE).await.unwrap();
        assert!(!initial.delay_24h);

        fx.petalfall
            .set_auto_follow_delay(INSTANCE, true)
            .await
            .unwrap();
        let enabled = fx.petalfall.modpack_sync_status(INSTANCE).await.unwrap();
        assert!(enabled.delay_24h);

        fx.petalfall
            .set_auto_follow_delay(INSTANCE, false)
            .await
            .unwrap();
        let disabled = fx.petalfall.modpack_sync_status(INSTANCE).await.unwrap();
        assert!(!disabled.delay_24h);
    }
}
