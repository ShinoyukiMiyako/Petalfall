//! 两类备份（整合包旧文件、玩家文件）的占用、轮换与清理，以及回到上一版要走的日志。
//!
//! 一份备份是 `.petalfall/sync-backups/<备份 id>/`：`backup.json` 加 `blobs/<序号>.bak`。记录里 blob 的写法相对
//! 备份目录（`blobs/0.bak`），应用日志里 stash、staged 的写法相对 `.petalfall`（`sync-backups/<备份 id>/blobs/0.bak`）。
//! 记录里文件的 `path` 与 `added` 都是账本写法（不含 `.disabled`），盘上是不是停用名看 `BackupFile.disabled`。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use petalfall_modpack::{PackFormat, SafeRelativePath};
use petalfall_modplatform::{CurseForgeClient, CurseForgeFileState, ModrinthClient, Platform};

use super::apply::{mod_default_key, snapshot_filled_lines};
use super::error::SyncError;
use super::hash::{Checksum, ChecksumAlgo, FileMark, checksum_file, mark_file};
use super::model::{
    BackupClear, BackupUsage, Binding, PackBackupInfo, PathKey, RollbackTarget, VersionRef,
};
use super::policy::{DISABLED_SUFFIX, is_mod_path};
use super::steps::INSTANCE_JSON_TARGET;
use super::store::{
    ApplyJournal, BACKUP_RECORD_FILE, BackupClass, BackupFile, BackupOrigin, BackupRecord,
    HistoryEntry, HistoryKind, HistoryMod, JOURNAL_SIGNED_KEY, JournalKind, JournalStep,
    LedgerFile, Lenient, PackRecord, Provenance, SYNC_BACKUP_FORMAT, SYNC_BACKUPS_DIR,
    SYNC_JOURNAL_FORMAT, SyncState, backup_dir, list_backups, meta_dir, remove_backup,
    save_backup_record,
};
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::game_lang::MOD_DEFAULT_OPTIONS;
use crate::modpack::{InstanceModpack, MODPACK_INFO_SCHEMA};

/// pack 类备份按创建时刻留最新的这么多份；回到上一版时换下来的那份也算一份。
const PACK_KEEP: usize = 2;
/// player 类备份放满这么久（毫秒）就删：玩家的文件不跟整合包旧文件一起只留两版，单独按时间留。
const PLAYER_KEEP_MS: u64 = 90 * 24 * 60 * 60 * 1000;
/// 卷上在这次要写的字节之外再留的余量：写满整个卷会连带游戏与系统一起出问题。
const SPACE_MARGIN: u64 = 64 * 1024 * 1024;

/// 逐份累计 blob 占的字节。pack 类按创建时刻从旧到新逐份列出，player 类只给合计；新版本写的、认不出类别的
/// 只算进总数。
pub async fn backup_usage(version_dir: &Path) -> Result<BackupUsage> {
    let records = list_backups(version_dir).await?;
    let mut usage = BackupUsage::default();
    for record in &records {
        let bytes = stored_bytes(version_dir, &record.backup_id).await?;
        usage.total_bytes += bytes;
        match record.class.known() {
            Some(BackupClass::Pack) => usage.pack.push(PackBackupInfo {
                backup_id: record.backup_id.clone(),
                version: pack_version(version_dir, record)?.clone(),
                bytes,
                created_at: record.created_at,
            }),
            Some(BackupClass::Player) => usage.player_bytes += bytes,
            None => {}
        }
    }
    Ok(usage)
}

/// 删掉 blob 已经全部移回实例的备份（回到上一版用掉的那份），pack 类按创建时刻只留最新 [`PACK_KEEP`] 份，
/// player 类放满 90 天的删掉。返回删掉的 id，按创建时刻从旧到新。
///
/// 一个 blob 都没记的备份（那次只新放了文件）认不出用没用过，照 pack 类的份数轮换。签名档照同一版重新对齐留下的
/// 那份不算一版，先并进换成这一版的那份再删，见 [`fold_realigns`]。
pub async fn rotate_backups(version_dir: &Path, now: u64) -> Result<Vec<String>> {
    let mut records = list_backups(version_dir).await?;
    let folded = fold_realigns(version_dir, &mut records).await?;
    let mut doomed: HashSet<&str> = folded.iter().map(String::as_str).collect();
    let mut live_packs = Vec::new();
    for record in &records {
        if doomed.contains(record.backup_id.as_str()) {
            continue;
        }
        let presence = blob_presence(version_dir, record).await?;
        if !presence.is_empty() && presence.iter().all(|present| !present) {
            doomed.insert(record.backup_id.as_str());
            continue;
        }
        match record.class.known() {
            Some(BackupClass::Pack) => live_packs.push(record.backup_id.as_str()),
            Some(BackupClass::Player)
                if now.saturating_sub(record.created_at) >= PLAYER_KEEP_MS =>
            {
                doomed.insert(record.backup_id.as_str());
            }
            _ => {}
        }
    }
    // list_backups 从旧到新排好，前面多出来的就是旧的。
    let surplus = live_packs.len().saturating_sub(PACK_KEEP);
    doomed.extend(&live_packs[..surplus]);
    remove_in_order(version_dir, &records, |record| {
        doomed.contains(record.backup_id.as_str())
    })
    .await
}

/// 签名档照已应用的同一版重新对齐（改选可选组、补下缺的文件）时留下的整合包备份。签名档同一序号的清单不会变，
/// 里面只有取消选择的组的文件，重新选上就能下回来。平台整合包同一版本 id 的包可能被换过内容，不算在内。
fn is_signed_realign(record: &BackupRecord) -> bool {
    record.class.known() == Some(&BackupClass::Pack)
        && record.origin.known() == Some(&BackupOrigin::Update)
        && record.modpack_before.is_none()
        && record
            .version
            .as_ref()
            .is_some_and(|version| record.replaced_by.as_deref() == Some(&version.version_id))
}

/// 把重新对齐留下的备份并进换成这一版的那份，返回并完可以删掉的 id。
///
/// 留着它们的话，更新之后改选两次可选组就把真正的上一版挤出轮换，再也回不去。并进去的只有新放入的落点：回到上一版
/// 时要把更新之后才选上的组一并移走；上一版的账本本来就记着的（取消之后又选回来的）不算新放入。
async fn fold_realigns(
    version_dir: &Path,
    records: &mut [BackupRecord],
) -> Result<HashSet<String>> {
    let mut folded = HashSet::new();
    for at in 0..records.len() {
        let (earlier, rest) = records.split_at_mut(at);
        let realign = &rest[0];
        if !is_signed_realign(realign) {
            continue;
        }
        folded.insert(realign.backup_id.clone());
        let Some(update) = earlier.iter_mut().rev().find(|record| {
            record.class.known() == Some(&BackupClass::Pack)
                && record.origin.known() == Some(&BackupOrigin::Update)
                && record.replaced_by == realign.replaced_by
                && !is_signed_realign(record)
        }) else {
            continue;
        };
        let mut known: HashSet<PathKey> =
            update.added.iter().map(|path| PathKey::of(path)).collect();
        if let Some(ledger) = &update.ledger_before {
            known.extend(ledger.index().into_keys());
        }
        let fresh: Vec<String> = realign
            .added
            .iter()
            .filter(|path| known.insert(PathKey::of(path)))
            .cloned()
            .collect();
        if !fresh.is_empty() {
            update.added.extend(fresh);
            save_backup_record(version_dir, update).await?;
        }
    }
    Ok(folded)
}

/// 实例所在的卷上剩余空间不到 `needed` 加 64 MiB 时，从旧到新删 pack 类备份，删到够了或只剩一份为止；仍不够报
/// [`SyncError::DiskSpace`]（`needed` 报含余量的数）。返回删掉的 id。
pub async fn ensure_space(version_dir: &Path, needed: u64) -> Result<Vec<String>> {
    ensure_space_with(version_dir, needed, crate::move_copy::available_space).await
}

async fn ensure_space_with(
    version_dir: &Path,
    needed: u64,
    available: impl Fn(&Path) -> Result<u64>,
) -> Result<Vec<String>> {
    let wanted = needed.saturating_add(SPACE_MARGIN);
    let mut free = available(version_dir)?;
    let mut removed = Vec::new();
    if free >= wanted {
        return Ok(removed);
    }
    let packs: Vec<String> = list_backups(version_dir)
        .await?
        .into_iter()
        .filter(|record| record.class.known() == Some(&BackupClass::Pack))
        .map(|record| record.backup_id)
        .collect();
    for id in packs.iter().take(packs.len().saturating_sub(1)) {
        remove_backup(version_dir, id).await?;
        removed.push(id.clone());
        free = available(version_dir)?;
        if free >= wanted {
            return Ok(removed);
        }
    }
    Err(SyncError::DiskSpace {
        needed: wanted,
        available: free,
    }
    .into())
}

/// 清掉一类或全部备份，返回清完之后的占用。`All` 连同新版本写的、认不出类别的与没写下记录的残留目录一起删。
pub async fn clear_backups(version_dir: &Path, which: BackupClear) -> Result<BackupUsage> {
    let class = match which {
        BackupClear::Pack => BackupClass::Pack,
        BackupClear::Player => BackupClass::Player,
        BackupClear::All => {
            let root = meta_dir(version_dir).join(SYNC_BACKUPS_DIR);
            match tokio::fs::remove_dir_all(&root).await {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(petalfall_base::Error::Io { path: root, source }.into());
                }
            }
            return backup_usage(version_dir).await;
        }
    };
    let records = list_backups(version_dir).await?;
    remove_in_order(version_dir, &records, |record| {
        record.class.known() == Some(&class)
    })
    .await?;
    backup_usage(version_dir).await
}

/// 回到上一版的目标：换成当前版本的那次更新留下的 pack 类备份里最新的一份，连同同一次更新的 player 类备份。
/// 两份的 blob 都得齐（在盘上、大小与记录相符）才算：回到上一版用掉的那份 blob 已移回实例，缺了的还原不全。
///
/// 那次更新之后在当前版本上改用整合包的配置时换下的玩家文件一并带上，从旧到新；blob 不齐的（被清掉了）不带，
/// 那几个文件回去之后留着整合包的版本。
pub async fn rollback_target(
    version_dir: &Path,
    current_version: &str,
) -> Result<Option<RollbackTarget>> {
    let records = list_backups(version_dir).await?;
    let candidates = records.iter().rev().filter(|record| {
        record.class.known() == Some(&BackupClass::Pack)
            && record.origin.known() == Some(&BackupOrigin::Update)
            && record.replaced_by.as_deref() == Some(current_version)
    });
    for pack in candidates {
        if !blobs_intact(version_dir, pack).await? {
            continue;
        }
        let player = records.iter().find(|record| {
            record.class.known() == Some(&BackupClass::Player) && record.update_id == pack.update_id
        });
        if let Some(player) = player
            && !blobs_intact(version_dir, player).await?
        {
            continue;
        }
        let mut adopted_backups = Vec::new();
        for record in records.iter().filter(|record| {
            record.class.known() == Some(&BackupClass::Player)
                && record.origin.known() == Some(&BackupOrigin::Adopt)
                && record.replaced_by.as_deref() == Some(current_version)
                && record.created_at >= pack.created_at
        }) {
            if blobs_intact(version_dir, record).await? {
                adopted_backups.push(record.backup_id.clone());
            }
        }
        return Ok(Some(RollbackTarget {
            pack_backup: pack.backup_id.clone(),
            player_backup: player.map(|record| record.backup_id.clone()),
            adopted_backups,
            version: pack_version(version_dir, pack)?.clone(),
        }));
    }
    Ok(None)
}

/// 版本在平台上取得到、属于绑定的工程、且公开可用才算看得见。平台说没有这个版本（404）是看不见；
/// 其余请求失败照实报错，不当成看不见。
pub async fn target_visible(
    petalfall: &Petalfall,
    binding: &Binding,
    version_id: &str,
) -> Result<bool> {
    match binding.platform {
        Platform::Modrinth => {
            let client = petalfall.modrinth_client();
            target_visible_modrinth(&client, binding, version_id).await
        }
        Platform::CurseForge => target_visible_curseforge(petalfall, binding, version_id).await,
    }
}

async fn target_visible_modrinth(
    client: &ModrinthClient,
    binding: &Binding,
    version_id: &str,
) -> Result<bool> {
    let Some(version) = client.version(version_id).await? else {
        return Ok(false);
    };
    Ok(version.project_id == binding.project_id && version.status.as_deref() == Some("listed"))
}

/// CurseForge 版本在平台上取得到、属于绑定的工程、且状态可用（已批准/已发布且可下载）才算看得见。
async fn target_visible_curseforge(
    petalfall: &Petalfall,
    binding: &Binding,
    version_id: &str,
) -> Result<bool> {
    let client = petalfall.curseforge_client()?;
    target_visible_curseforge_with(&client, binding, version_id).await
}

async fn target_visible_curseforge_with(
    client: &CurseForgeClient,
    binding: &Binding,
    version_id: &str,
) -> Result<bool> {
    let invalid = || CoreError::InvalidProjectId {
        platform: Platform::CurseForge.display_name(),
        project_id: format!("{}/{version_id}", binding.project_id),
    };
    let mod_id: u32 = binding.project_id.parse().map_err(|_| invalid())?;
    let file_id: u32 = version_id.parse().map_err(|_| invalid())?;
    let Some(file) = client.mod_file(mod_id, file_id).await? else {
        return Ok(false);
    };
    Ok(file.mod_id == mod_id && file.state() == CurseForgeFileState::Usable)
}

/// 回到上一版的应用日志与这次要写的备份记录（还没落盘）。
///
/// 备份里的每个文件排成一步：盘上此刻那份改名进这次新写的备份，备份那份改名回原处；盘上已经是备份那份的不排。
/// 受管文件在盘上换成了另一种启用状态（停用名与启用名互换）的，那份也移进备份，免得两份同时在。那次更新新放进来、
/// 此刻仍在账本里的落点排成移走。实例的版本 JSON 排在最后。日志写下之前什么都不动：账本与 `modpack.json` 换回
/// 备份记着的那两份由应用日志的收尾去写。那次更新之后改用整合包配置时换下的玩家文件同样放回。
///
/// 换下来的文件按此刻的账本分两类：与账本记的 written 相同的是整合包的，进 pack 类；玩家改过的、玩家自己放在那个
/// 位置的进 player 类。两份新备份的 `origin` 都是 `rollback`，没有文件的那类不生成。
#[allow(clippy::too_many_arguments)]
pub async fn rollback_journal(
    version_dir: &Path,
    instance_name: &str,
    target: &RollbackTarget,
    current_ledger: &SyncState,
    current_modpack: Option<&InstanceModpack>,
    update_id: &str,
    task_id: &str,
    now: u64,
) -> Result<(ApplyJournal, Vec<BackupRecord>)> {
    let records = list_backups(version_dir).await?;
    let find = |id: &str| {
        records
            .iter()
            .find(|record| record.backup_id == id)
            .ok_or(SyncError::NoRollbackTarget)
    };
    let pack = find(&target.pack_backup)?;
    let player = target.player_backup.as_deref().map(find).transpose()?;
    let adopted = target
        .adopted_backups
        .iter()
        .map(|id| find(id))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for record in std::iter::once(pack)
        .chain(player)
        .chain(adopted.iter().copied())
    {
        if !blobs_intact(version_dir, record).await? {
            return Err(SyncError::NoRollbackTarget.into());
        }
    }
    let ledger_after = pack
        .ledger_before
        .clone()
        .ok_or_else(|| broken_record(version_dir, pack, "缺少 ledger_before".to_owned()))?;
    let is_signed = current_modpack.is_none();
    let (journal_modpack_before, journal_modpack_after) = match current_modpack {
        Some(before) => {
            let after = pack.modpack_before.clone().ok_or_else(|| {
                broken_record(version_dir, pack, "缺少 modpack_before".to_owned())
            })?;
            (before.clone(), after)
        }
        None => (
            signed_pack_placeholder(&current_ledger.pack, instance_name, now),
            signed_pack_placeholder(&ledger_after.pack, instance_name, now),
        ),
    };

    let current_index = current_ledger.index();
    let restored_index = ledger_after.index();
    let mut out = Outgoing::new(
        update_id,
        now,
        current_ledger.pack.version.clone(),
        &target.version.version_id,
    );
    let mut removals = Vec::new();
    let mut restores = Vec::new();
    let mut touched = Vec::new();
    let mut restored_mod_defaults: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut outgoing_mod_defaults: BTreeSet<&'static str> = BTreeSet::new();
    let mut history = HistoryLists::default();
    // 已经排了一步的盘上落点（按比较键）：同一个位置不排两步。
    let mut seen: HashSet<PathKey> = HashSet::new();

    // 先收成 Vec 再遍历：带闭包的迭代器跨 await 存活时，编译器证不出闭包对任意生命周期都成立，
    // 命令层要求的 Send future 就过不了。
    // 改用配置的玩家备份排在最后、从旧到新：同一个落点那次更新的备份或更早一次改用已经放回时不再排，回去的是
    // 更新之前的那一份。
    let restorable: Vec<(&BackupRecord, &BackupFile)> = pack
        .files
        .iter()
        .map(|file| (pack, file))
        .chain(
            player
                .into_iter()
                .chain(adopted.iter().copied())
                .flat_map(|record| record.files.iter().map(move |file| (record, file))),
        )
        .collect();
    for (record, file) in restorable {
        check_path(version_dir, record, &file.path)?;
        let staged = meta_relative(version_dir, record, &file.blob)?;
        let target_rel = on_disk(&file.path, file.disabled);
        let adoption = record.origin.known() == Some(&BackupOrigin::Adopt);
        if !seen.insert(PathKey::of(&target_rel)) && adoption {
            continue;
        }
        // 改用配置时的补行记账记在那份玩家备份上，其余记在那次更新的整合包备份上。
        let filled = if adoption {
            &record.filled_lines_before
        } else {
            &pack.filled_lines_before
        };
        if let Some(known) = mod_default_key(&file.path)
            && let Some((_, lines)) = filled
                .iter()
                .find(|(path, lines)| path.eq_ignore_ascii_case(known) && !lines.is_empty())
        {
            restored_mod_defaults.insert(known.to_owned(), lines.clone());
        }
        let current = mark_file(&instance_path(version_dir, &target_rel)).await?;
        if current.as_ref() == Some(&file.mark) {
            continue;
        }
        let mut replaced = current.is_some();
        if replaced && let Some(known) = mod_default_key(&file.path) {
            outgoing_mod_defaults.insert(known);
        }
        let stash = match &current {
            Some(mark) => Some(
                out.take(&current_index, version_dir, &file.path, file.disabled, mark)
                    .await?,
            ),
            None => None,
        };
        restores.push(JournalStep {
            target: target_rel,
            before: current,
            after: Some(file.mark.clone()),
            stash,
            staged: Some(staged),
            extra: Default::default(),
        });
        let other_rel = on_disk(&file.path, !file.disabled);
        if current_index.contains_key(&PathKey::of(&file.path))
            && seen.insert(PathKey::of(&other_rel))
            && let Some(step) = out
                .take_away(&current_index, version_dir, &file.path, !file.disabled)
                .await?
        {
            replaced = true;
            removals.push(step);
        }
        let entry = restored_index.get(&PathKey::of(&file.path)).copied();
        if replaced {
            history.updated(&file.path, entry);
        } else {
            out.pack.added.push(file.path.clone());
            history.added(&file.path, entry);
        }
        touched.push(file.path.clone());
    }

    for added in &pack.added {
        check_path(version_dir, pack, added)?;
        let Some(entry) = current_index.get(&PathKey::of(added)).copied() else {
            // 账本里已经没有它（续做时两次核对都对不上、移出了账本）：不是整合包的了，不碰。
            continue;
        };
        let mut moved = false;
        for disabled in [false, true] {
            if !seen.insert(PathKey::of(&on_disk(added, disabled))) {
                continue;
            }
            if let Some(step) = out
                .take_away(&current_index, version_dir, added, disabled)
                .await?
            {
                moved = true;
                removals.push(step);
            }
        }
        if moved {
            if let Some(known) = mod_default_key(added) {
                outgoing_mod_defaults.insert(known);
            }
            history.removed(added, Some(entry));
            touched.push(added.clone());
        }
    }

    let mut steps = removals;
    steps.append(&mut restores);
    if let Some(blob) = &pack.instance_json_blob {
        let source = blob_path(version_dir, pack, blob)?;
        let after = mark_file(&source)
            .await?
            .ok_or(SyncError::NoRollbackTarget)?;
        let live = version_dir.join(format!("{instance_name}.json"));
        let current = mark_file(&live).await?;
        if current.as_ref() != Some(&after) {
            let stash = current.as_ref().map(|_| out.take_instance_json());
            steps.push(JournalStep {
                target: INSTANCE_JSON_TARGET.to_owned(),
                before: current,
                after: Some(after),
                stash,
                staged: Some(meta_relative(version_dir, pack, blob)?),
                extra: Default::default(),
            });
        }
    }

    let mut refreshed_mod_defaults: Vec<String> = Vec::new();
    for path in &touched {
        if MOD_DEFAULT_OPTIONS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(path))
            && !refreshed_mod_defaults
                .iter()
                .any(|seen| seen.eq_ignore_ascii_case(path))
        {
            refreshed_mod_defaults.push(path.clone());
        }
    }

    let outgoing_filled_lines = snapshot_filled_lines(version_dir, &outgoing_mod_defaults).await?;
    let player_backed_up = out
        .player
        .files
        .iter()
        .map(|file| file.path.clone())
        .collect();
    let mut new_backups = Vec::new();
    if !out.pack.files.is_empty() || out.pack.instance_json_blob.is_some() {
        out.pack.ledger_before = Some(current_ledger.clone());
        out.pack.modpack_before = current_modpack.cloned();
        out.pack.filled_lines_before = outgoing_filled_lines;
        new_backups.push(out.pack);
    }
    if !out.player.files.is_empty() {
        new_backups.push(out.player);
    }
    let backup_ids: Vec<String> = new_backups
        .iter()
        .map(|record| record.backup_id.clone())
        .collect();

    let entry = HistoryEntry {
        id: update_id.to_owned(),
        at: now,
        kind: Lenient::Known(HistoryKind::Rollback),
        from: current_ledger.pack.version.clone(),
        to: target.version.clone(),
        minecraft_from: Some(current_ledger.pack.minecraft.clone()),
        minecraft_to: Some(ledger_after.pack.minecraft.clone()),
        loader_from: current_ledger.pack.loader.clone(),
        loader_to: ledger_after.pack.loader.clone(),
        added: history.added,
        updated: history.updated,
        removed: history.removed,
        bundled_changed: Vec::new(),
        scripts_changed: 0,
        player_backed_up,
        soft_kept: Vec::new(),
        not_placed: Vec::new(),
        unlinked: Vec::new(),
        disabled_maybe_reenabled: Vec::new(),
        backup_ids: backup_ids.clone(),
        update_notes: None,
        extra: Default::default(),
    };
    let mut extra = BTreeMap::new();
    if is_signed {
        extra.insert(JOURNAL_SIGNED_KEY.to_owned(), serde_json::Value::Bool(true));
    }
    let journal = ApplyJournal {
        format: SYNC_JOURNAL_FORMAT,
        update_id: update_id.to_owned(),
        task_id: task_id.to_owned(),
        kind: Lenient::Known(JournalKind::Rollback),
        created_at: now,
        from_version: current_ledger.pack.version.clone(),
        to_version: target.version.clone(),
        steps,
        ledger_before: Some(current_ledger.clone()),
        ledger_after,
        modpack_before: journal_modpack_before,
        modpack_after: journal_modpack_after,
        history: entry,
        backup_ids,
        refreshed_mod_defaults,
        restored_mod_defaults,
        extra,
    };
    Ok((journal, new_backups))
}

fn signed_pack_placeholder(pack: &PackRecord, instance_name: &str, now: u64) -> InstanceModpack {
    InstanceModpack {
        schema: MODPACK_INFO_SCHEMA,
        format: PackFormat::Modrinth,
        platform: None,
        project_id: None,
        version_id: pack.version.as_ref().map(|v| v.version_id.clone()),
        name: pack
            .version
            .as_ref()
            .and_then(|v| v.name.clone())
            .unwrap_or_else(|| instance_name.to_owned()),
        version: pack.version.as_ref().and_then(|v| v.version_number.clone()),
        minecraft: pack.minecraft.clone(),
        loader: pack.loader.clone(),
        remote_files: 0,
        override_files: 0,
        installed_at: now,
        recommended_ram_mb: None,
        source_format: None,
    }
}

/// 回到上一版换下来的文件写进的两份新备份。
struct Outgoing {
    pack: BackupRecord,
    player: BackupRecord,
    next_pack_blob: usize,
    next_player_blob: usize,
}

impl Outgoing {
    fn new(update_id: &str, now: u64, current: Option<VersionRef>, target_version: &str) -> Self {
        let record = |class: BackupClass, suffix: &str| BackupRecord {
            format: SYNC_BACKUP_FORMAT,
            backup_id: format!("{update_id}-{suffix}"),
            update_id: update_id.to_owned(),
            class: Lenient::Known(class),
            origin: Lenient::Known(BackupOrigin::Rollback),
            created_at: now,
            version: current.clone(),
            replaced_by: Some(target_version.to_owned()),
            files: Vec::new(),
            added: Vec::new(),
            ledger_before: None,
            modpack_before: None,
            instance_json_blob: None,
            filled_lines_before: BTreeMap::new(),
            extra: Default::default(),
        };
        Self {
            pack: record(BackupClass::Pack, "pack"),
            player: record(BackupClass::Player, "player"),
            next_pack_blob: 0,
            next_player_blob: 0,
        }
    }

    /// 把盘上 `path`（停用名看 `disabled`）此刻的那份排进备份，返回它在应用日志里的 stash 写法。
    async fn take(
        &mut self,
        ledger: &HashMap<PathKey, &LedgerFile>,
        version_dir: &Path,
        path: &str,
        disabled: bool,
        mark: &FileMark,
    ) -> Result<String> {
        let on_disk_path = instance_path(version_dir, &on_disk(path, disabled));
        let ours = ledger_owns(ledger, path, &on_disk_path, mark).await?;
        let (record, next) = if ours {
            (&mut self.pack, &mut self.next_pack_blob)
        } else {
            (&mut self.player, &mut self.next_player_blob)
        };
        let blob = format!("blobs/{next}.bak");
        *next += 1;
        let stash = format!("{SYNC_BACKUPS_DIR}/{}/{blob}", record.backup_id);
        record.files.push(BackupFile {
            path: path.to_owned(),
            blob,
            mark: mark.clone(),
            disabled,
            extra: Default::default(),
        });
        Ok(stash)
    }

    /// 盘上 `path`（停用名看 `disabled`）有文件时排成移走的一步；没有为 None。
    async fn take_away(
        &mut self,
        ledger: &HashMap<PathKey, &LedgerFile>,
        version_dir: &Path,
        path: &str,
        disabled: bool,
    ) -> Result<Option<JournalStep>> {
        let target = on_disk(path, disabled);
        let Some(mark) = mark_file(&instance_path(version_dir, &target)).await? else {
            return Ok(None);
        };
        let stash = self
            .take(ledger, version_dir, path, disabled, &mark)
            .await?;
        Ok(Some(JournalStep {
            target,
            before: Some(mark),
            after: None,
            stash: Some(stash),
            staged: None,
            extra: Default::default(),
        }))
    }

    /// 实例此刻的版本 JSON 进 pack 类。
    fn take_instance_json(&mut self) -> String {
        let blob = format!("blobs/{}.bak", self.next_pack_blob);
        self.next_pack_blob += 1;
        let stash = format!("{SYNC_BACKUPS_DIR}/{}/{blob}", self.pack.backup_id);
        self.pack.instance_json_blob = Some(blob);
        stash
    }
}

/// 盘上这份是不是账本记着的那份（大小与 written 都相同）。算法认不出的当不是：宁可进留得久的 player 类。
async fn ledger_owns(
    ledger: &HashMap<PathKey, &LedgerFile>,
    path: &str,
    on_disk_path: &Path,
    mark: &FileMark,
) -> Result<bool> {
    let Some(entry) = ledger.get(&PathKey::of(path)) else {
        return Ok(false);
    };
    if entry.size != mark.size {
        return Ok(false);
    }
    Ok(match entry.written.algo() {
        Some(ChecksumAlgo::Sha1) => Checksum::sha1(&mark.sha1) == entry.written,
        Some(algo) => checksum_file(on_disk_path, algo).await? == entry.written,
        None => false,
    })
}

#[derive(Default)]
struct HistoryLists {
    added: Vec<HistoryMod>,
    updated: Vec<HistoryMod>,
    removed: Vec<HistoryMod>,
}

impl HistoryLists {
    fn added(&mut self, path: &str, entry: Option<&LedgerFile>) {
        push_mod(&mut self.added, path, entry);
    }

    fn updated(&mut self, path: &str, entry: Option<&LedgerFile>) {
        push_mod(&mut self.updated, path, entry);
    }

    fn removed(&mut self, path: &str, entry: Option<&LedgerFile>) {
        push_mod(&mut self.removed, path, entry);
    }
}

/// 只记 mods/ 顶层的 Mod，与更新记录的口径一致。账本里没有这一条（那次更新从玩家手里收编的文件）时来源未知。
fn push_mod(list: &mut Vec<HistoryMod>, path: &str, entry: Option<&LedgerFile>) {
    if !is_mod_path(path) {
        return;
    }
    list.push(HistoryMod {
        path: path.to_owned(),
        project_id: entry.and_then(|entry| entry.project_id.clone()),
        title: None,
        provenance: match entry {
            Some(entry) => entry.provenance.clone(),
            None => Lenient::Known(Provenance::Unknown),
        },
        extra: Default::default(),
    });
}

/// pack 类备份换下来的文件属于哪个版本。更新与回到上一版写的 pack 类都有这一项，没有就是记录坏了。
fn pack_version<'r>(version_dir: &Path, record: &'r BackupRecord) -> Result<&'r VersionRef> {
    record
        .version
        .as_ref()
        .ok_or_else(|| broken_record(version_dir, record, "pack 类备份缺少 version".to_owned()))
}

/// 记录里每个 blob（换下来的文件与版本 JSON）此刻在不在。换下来的文件要大小与记录相符才算在。
async fn blob_presence(version_dir: &Path, record: &BackupRecord) -> Result<Vec<bool>> {
    let mut presence = Vec::with_capacity(record.files.len() + 1);
    for file in &record.files {
        let size = file_size(&blob_path(version_dir, record, &file.blob)?).await?;
        presence.push(size == Some(file.mark.size));
    }
    if let Some(blob) = &record.instance_json_blob {
        presence.push(
            file_size(&blob_path(version_dir, record, blob)?)
                .await?
                .is_some(),
        );
    }
    Ok(presence)
}

async fn blobs_intact(version_dir: &Path, record: &BackupRecord) -> Result<bool> {
    Ok(blob_presence(version_dir, record)
        .await?
        .into_iter()
        .all(|present| present))
}

/// 普通文件的大小；不在（或不是普通文件）为 None。
async fn file_size(path: &Path) -> Result<Option<u64>> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) if meta.is_file() => Ok(Some(meta.len())),
        Ok(_) => Ok(None),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(petalfall_base::Error::Io {
            path: path.to_owned(),
            source,
        }
        .into()),
    }
}

/// 一份备份 `blobs/` 下的文件合计字节。
async fn stored_bytes(version_dir: &Path, backup_id: &str) -> Result<u64> {
    let dir = backup_dir(version_dir, backup_id).join("blobs");
    let mut entries = match tokio::fs::read_dir(&dir).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(source) => return Err(petalfall_base::Error::Io { path: dir, source }.into()),
    };
    let mut total = 0;
    loop {
        let entry = match entries.next_entry().await {
            Ok(Some(entry)) => entry,
            Ok(None) => break,
            Err(source) => return Err(petalfall_base::Error::Io { path: dir, source }.into()),
        };
        let meta = entry
            .metadata()
            .await
            .map_err(|source| petalfall_base::Error::Io {
                path: entry.path(),
                source,
            })?;
        if meta.is_file() {
            total += meta.len();
        }
    }
    Ok(total)
}

/// 按记录的先后删掉选中的备份，返回删掉的 id。
async fn remove_in_order(
    version_dir: &Path,
    records: &[BackupRecord],
    chosen: impl Fn(&BackupRecord) -> bool,
) -> Result<Vec<String>> {
    let mut removed = Vec::new();
    for record in records.iter().filter(|record| chosen(record)) {
        remove_backup(version_dir, &record.backup_id).await?;
        removed.push(record.backup_id.clone());
    }
    Ok(removed)
}

/// 记录里一个 blob 在盘上的位置。写法过不了路径校验的记录是坏的，照实报，不拿它拼出备份目录以外的路径。
fn blob_path(version_dir: &Path, record: &BackupRecord, blob: &str) -> Result<PathBuf> {
    let blob = SafeRelativePath::new(blob).map_err(|err| {
        broken_record(
            version_dir,
            record,
            format!("blob {blob} 不是安全的相对路径：{err}"),
        )
    })?;
    Ok(join_segments(
        backup_dir(version_dir, &record.backup_id),
        blob.as_str(),
    ))
}

/// blob 在应用日志里的写法（相对 .petalfall）。
fn meta_relative(version_dir: &Path, record: &BackupRecord, blob: &str) -> Result<String> {
    blob_path(version_dir, record, blob)?;
    Ok(format!("{SYNC_BACKUPS_DIR}/{}/{blob}", record.backup_id))
}

/// 记录里的落点要成为日志里的目标，先过路径校验：坏记录在日志写下之前就报出来。
fn check_path(version_dir: &Path, record: &BackupRecord, path: &str) -> Result<()> {
    SafeRelativePath::new(path).map(|_| ()).map_err(|err| {
        broken_record(
            version_dir,
            record,
            format!("落点 {path} 不是安全的相对路径：{err}"),
        )
    })
}

fn broken_record(version_dir: &Path, record: &BackupRecord, reason: String) -> CoreError {
    CoreError::JsonFileInvalid {
        path: backup_dir(version_dir, &record.backup_id).join(BACKUP_RECORD_FILE),
        source: <serde_json::Error as serde::de::Error>::custom(reason),
    }
}

/// 账本写法加上停用状态，得到盘上的写法。
fn on_disk(path: &str, disabled: bool) -> String {
    if disabled {
        format!("{path}{DISABLED_SUFFIX}")
    } else {
        path.to_owned()
    }
}

fn instance_path(version_dir: &Path, relative: &str) -> PathBuf {
    join_segments(version_dir.to_path_buf(), relative)
}

fn join_segments(base: PathBuf, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(base, |path, segment| path.join(segment))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use petalfall_modpack::{PackFormat, PackLoader, PackLoaderKind};
    use petalfall_modplatform::Platform;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::pack_sync::hash::{checksum_bytes, mark_bytes};
    use crate::pack_sync::policy::FilePolicy;
    use crate::pack_sync::steps::{StepContext, backward, forward};
    use crate::pack_sync::store::{
        Established, FileOrigin, HashSource, PackRecord, SYNC_STATE_FORMAT,
    };

    const DAY_MS: u64 = 24 * 60 * 60 * 1000;

    struct Fixture {
        _temp: tempfile::TempDir,
        dir: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path().join("versions").join("Pack");
            std::fs::create_dir_all(&dir).unwrap();
            Self { _temp: temp, dir }
        }

        fn write(&self, relative: &str, bytes: &[u8]) {
            let path = instance_path(&self.dir, relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }

        fn blob(&self, backup_id: &str, blob: &str) -> PathBuf {
            join_segments(backup_dir(&self.dir, backup_id), blob)
        }

        /// 把 bytes 写成这份备份的下一个 blob，记进 files。
        fn put(&self, record: &mut BackupRecord, path: &str, bytes: &[u8], disabled: bool) {
            let blob = format!("blobs/{}.bak", record.files.len() + 10);
            let at = self.blob(&record.backup_id, &blob);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, bytes).unwrap();
            record.files.push(BackupFile {
                path: path.into(),
                blob,
                mark: mark_bytes(bytes),
                disabled,
                extra: BTreeMap::new(),
            });
        }

        /// 实例目录下 .petalfall 以外的全部文件。
        fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
            fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
                for entry in std::fs::read_dir(dir).unwrap() {
                    let entry = entry.unwrap();
                    let path = entry.path();
                    let relative = path
                        .strip_prefix(root)
                        .unwrap()
                        .components()
                        .map(|part| part.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/");
                    if relative == ".petalfall" {
                        continue;
                    }
                    if entry.file_type().unwrap().is_dir() {
                        walk(root, &path, out);
                    } else {
                        out.insert(relative, std::fs::read(&path).unwrap());
                    }
                }
            }
            let mut out = BTreeMap::new();
            walk(&self.dir, &self.dir, &mut out);
            out
        }

        fn backup_ids(&self) -> Vec<String> {
            let root = meta_dir(&self.dir).join(SYNC_BACKUPS_DIR);
            let Ok(entries) = std::fs::read_dir(root) else {
                return Vec::new();
            };
            let mut ids: Vec<String> = entries
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            ids.sort();
            ids
        }
    }

    fn vref(id: &str) -> VersionRef {
        VersionRef {
            version_id: id.into(),
            version_number: Some(format!("{id}.0")),
            name: None,
            published_at: None,
        }
    }

    fn record(
        id: &str,
        update_id: &str,
        class: BackupClass,
        origin: BackupOrigin,
        created_at: u64,
        replaced_by: &str,
    ) -> BackupRecord {
        BackupRecord {
            format: SYNC_BACKUP_FORMAT,
            backup_id: id.into(),
            update_id: update_id.into(),
            class: Lenient::Known(class),
            origin: Lenient::Known(origin),
            created_at,
            version: Some(vref("v1")),
            replaced_by: Some(replaced_by.into()),
            files: Vec::new(),
            added: Vec::new(),
            ledger_before: None,
            modpack_before: None,
            instance_json_blob: None,
            filled_lines_before: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }

    fn pack_record(id: &str, created_at: u64, replaced_by: &str) -> BackupRecord {
        let update_id = id.trim_end_matches("-pack");
        record(
            id,
            update_id,
            BackupClass::Pack,
            BackupOrigin::Update,
            created_at,
            replaced_by,
        )
    }

    fn player_record(id: &str, created_at: u64) -> BackupRecord {
        let update_id = id.trim_end_matches("-player");
        record(
            id,
            update_id,
            BackupClass::Player,
            BackupOrigin::Update,
            created_at,
            "v2",
        )
    }

    async fn save(fx: &Fixture, record: &BackupRecord) {
        save_backup_record(&fx.dir, record).await.unwrap();
    }

    fn ledger_file(
        path: &str,
        bytes: &[u8],
        algo: ChecksumAlgo,
        project: Option<&str>,
    ) -> LedgerFile {
        let sum = checksum_bytes(bytes, algo);
        LedgerFile {
            path: path.into(),
            origin: Lenient::Known(FileOrigin::Remote),
            policy: Lenient::Known(FilePolicy::Managed),
            pack: sum.clone(),
            pack_size: bytes.len() as u64,
            written: sum,
            size: bytes.len() as u64,
            mtime_ms: None,
            sha512: None,
            sha1: None,
            provenance: Lenient::Known(Provenance::Platform),
            project_id: project.map(str::to_owned),
            version_id: None,
            from_version: None,
            kept_away: false,
            extra: BTreeMap::new(),
        }
    }

    fn ledger(version: &str, minecraft: &str, loader: &str, files: Vec<LedgerFile>) -> SyncState {
        SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1,
            pack: PackRecord {
                platform: Some(Platform::Modrinth),
                project_id: Some("proj".into()),
                version: Some(vref(version)),
                sha512: Some(format!("{version}-sha512")),
                size: Some(100),
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: minecraft.into(),
                loader: Some(PackLoader {
                    kind: PackLoaderKind::Fabric,
                    version: loader.into(),
                }),
                extra: BTreeMap::new(),
            },
            files,
            extra: BTreeMap::new(),
        }
    }

    fn modpack(version: &str, loader: &str) -> InstanceModpack {
        InstanceModpack {
            schema: 1,
            format: PackFormat::Modrinth,
            platform: Some(Platform::Modrinth),
            project_id: Some("proj".into()),
            version_id: Some(version.into()),
            name: "Pack".into(),
            version: Some(format!("{version}.0")),
            minecraft: "1.21.1".into(),
            loader: Some(PackLoader {
                kind: PackLoaderKind::Fabric,
                version: loader.into(),
            }),
            remote_files: 3,
            override_files: 2,
            installed_at: 1,
            recommended_ram_mb: None,
            source_format: None,
        }
    }

    #[tokio::test]
    async fn usage_lists_pack_backups_and_totals_the_rest() {
        let fx = Fixture::new();
        let mut u1 = pack_record("u1-pack", 1, "v2");
        fx.put(&mut u1, "mods/a.jar", b"aaa", false);
        fx.put(&mut u1, "mods/b.jar", b"bbbbb", true);
        u1.instance_json_blob = Some("blobs/0.bak".into());
        std::fs::write(fx.blob("u1-pack", "blobs/0.bak"), b"{}").unwrap();
        save(&fx, &u1).await;
        let mut u1_player = player_record("u1-player", 1);
        fx.put(&mut u1_player, "config/c.toml", b"ccccccc", false);
        save(&fx, &u1_player).await;
        let mut u2 = pack_record("u2-pack", 2, "v3");
        u2.version = Some(vref("v2"));
        fx.put(&mut u2, "mods/a.jar", b"dddd", false);
        save(&fx, &u2).await;
        let mut future = pack_record("x-future", 3, "v4");
        future.class = Lenient::Unknown("shared".into());
        fx.put(&mut future, "mods/x.jar", b"xxxxxx", false);
        save(&fx, &future).await;

        let usage = backup_usage(&fx.dir).await.unwrap();
        assert_eq!(
            usage,
            BackupUsage {
                pack: vec![
                    PackBackupInfo {
                        backup_id: "u1-pack".into(),
                        version: vref("v1"),
                        bytes: 10,
                        created_at: 1,
                    },
                    PackBackupInfo {
                        backup_id: "u2-pack".into(),
                        version: vref("v2"),
                        bytes: 4,
                        created_at: 2,
                    },
                ],
                player_bytes: 7,
                total_bytes: 27,
            }
        );
    }

    #[tokio::test]
    async fn a_pack_backup_without_its_version_is_reported() {
        let fx = Fixture::new();
        let mut u1 = pack_record("u1-pack", 1, "v2");
        u1.version = None;
        save(&fx, &u1).await;
        let err = backup_usage(&fx.dir).await.unwrap_err();
        assert!(matches!(
            err,
            CoreError::JsonFileInvalid { ref path, .. }
                if *path == backup_dir(&fx.dir, "u1-pack").join(BACKUP_RECORD_FILE)
        ));
    }

    #[tokio::test]
    async fn rotation_keeps_two_pack_backups_and_ninety_days_of_player_files() {
        let fx = Fixture::new();
        let now = 200 * DAY_MS;
        let mut u1 = pack_record("u1-pack", 1, "v2");
        fx.put(&mut u1, "mods/a.jar", b"a1", false);
        save(&fx, &u1).await;
        let mut u2 = pack_record("u2-pack", 2, "v3");
        fx.put(&mut u2, "mods/a.jar", b"a2", false);
        save(&fx, &u2).await;
        // 回到上一版换下来的那份也算一份。
        let mut r3 = record(
            "r3-pack",
            "r3",
            BackupClass::Pack,
            BackupOrigin::Rollback,
            3,
            "v2",
        );
        fx.put(&mut r3, "mods/a.jar", b"a3", false);
        save(&fx, &r3).await;
        let mut old = player_record("old-player", now - 90 * DAY_MS);
        fx.put(&mut old, "config/c.toml", b"c", false);
        save(&fx, &old).await;
        let mut young = player_record("young-player", now - 90 * DAY_MS + 1);
        fx.put(&mut young, "config/c.toml", b"c", false);
        save(&fx, &young).await;

        let removed = rotate_backups(&fx.dir, now).await.unwrap();
        assert_eq!(removed, vec!["u1-pack".to_owned(), "old-player".to_owned()]);
        assert_eq!(fx.backup_ids(), vec!["r3-pack", "u2-pack", "young-player"]);
        assert!(rotate_backups(&fx.dir, now).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn rotation_drops_backups_whose_blobs_went_back_into_the_instance() {
        let fx = Fixture::new();
        let now = 100;
        let mut kept = pack_record("b-pack", 20, "v2");
        fx.put(&mut kept, "mods/a.jar", b"a", false);
        save(&fx, &kept).await;
        let mut used = pack_record("e-pack", 50, "v3");
        fx.put(&mut used, "mods/a.jar", b"a", false);
        fx.put(&mut used, "mods/b.jar", b"b", false);
        save(&fx, &used).await;
        let mut used_player = player_record("e-player", 55);
        fx.put(&mut used_player, "config/c.toml", b"c", false);
        save(&fx, &used_player).await;
        // 只新放了文件的那次更新：没有 blob，认不出用没用过，照份数轮换。
        let empty = pack_record("f-pack", 60, "v4");
        save(&fx, &empty).await;
        for (id, blob) in [
            ("e-pack", "blobs/10.bak"),
            ("e-pack", "blobs/11.bak"),
            ("e-player", "blobs/10.bak"),
        ] {
            std::fs::remove_file(fx.blob(id, blob)).unwrap();
        }

        let removed = rotate_backups(&fx.dir, now).await.unwrap();
        assert_eq!(removed, vec!["e-pack".to_owned(), "e-player".to_owned()]);
        assert_eq!(fx.backup_ids(), vec!["b-pack", "f-pack"]);
    }

    #[tokio::test]
    async fn rotation_folds_signed_realigns_into_the_update_they_follow() {
        let fx = Fixture::new();
        let mut older = pack_record("u1-pack", 1, "v2");
        fx.put(&mut older, "mods/a.jar", b"a1", false);
        save(&fx, &older).await;
        let mut update = pack_record("u2-pack", 2, "v3");
        update.version = Some(vref("v2"));
        fx.put(&mut update, "mods/a.jar", b"a2", false);
        update.added = vec!["mods/helper.jar".into()];
        update.ledger_before = Some(ledger(
            "v2",
            "1.21.1",
            "0.16.0",
            vec![ledger_file(
                "shaderpacks/glow.zip",
                b"glow",
                ChecksumAlgo::Sha256,
                None,
            )],
        ));
        save(&fx, &update).await;
        // 更新之后取消光影、选上音效，再把光影选回来。
        let mut swapped = pack_record("u3-pack", 3, "v3");
        swapped.version = Some(vref("v3"));
        fx.put(&mut swapped, "shaderpacks/glow.zip", b"glow", false);
        swapped.added = vec!["resourcepacks/audio.zip".into()];
        save(&fx, &swapped).await;
        let mut back = pack_record("u4-pack", 4, "v3");
        back.version = Some(vref("v3"));
        back.added = vec!["shaderpacks/glow.zip".into()];
        save(&fx, &back).await;

        let removed = rotate_backups(&fx.dir, 100).await.unwrap();
        assert_eq!(removed, vec!["u3-pack".to_owned(), "u4-pack".to_owned()]);
        assert_eq!(fx.backup_ids(), vec!["u1-pack", "u2-pack"]);
        let kept = list_backups(&fx.dir).await.unwrap();
        assert_eq!(
            kept[1].added,
            vec!["mods/helper.jar", "resourcepacks/audio.zip"]
        );
        let target = rollback_target(&fx.dir, "v3").await.unwrap().unwrap();
        assert_eq!(target.version, vref("v2"));

        // 平台整合包同一版本 id 换了包内容的那份照常算一版。
        let mut replaced = pack_record("u5-pack", 5, "v3");
        replaced.version = Some(vref("v3"));
        replaced.modpack_before = Some(modpack("v3", "0.16.0"));
        fx.put(&mut replaced, "mods/a.jar", b"a3", false);
        save(&fx, &replaced).await;
        assert_eq!(
            rotate_backups(&fx.dir, 100).await.unwrap(),
            vec!["u1-pack".to_owned()]
        );
        assert_eq!(fx.backup_ids(), vec!["u2-pack", "u5-pack"]);
    }

    #[tokio::test]
    async fn ensure_space_frees_old_pack_backups_down_to_one() {
        let fx = Fixture::new();
        for (id, at) in [("p1-pack", 1), ("p2-pack", 2), ("p3-pack", 3)] {
            let mut pack = pack_record(id, at, "v2");
            fx.put(&mut pack, "mods/a.jar", b"a", false);
            save(&fx, &pack).await;
        }
        let mut player = player_record("p1-player", 1);
        fx.put(&mut player, "config/c.toml", b"c", false);
        save(&fx, &player).await;
        // 每删掉一份 pack 类备份腾出 100 字节。
        let base = SPACE_MARGIN + 50;
        let space = |dir: &Path| -> Result<u64> {
            let packs = std::fs::read_dir(meta_dir(dir).join(SYNC_BACKUPS_DIR))
                .unwrap()
                .filter(|entry| {
                    entry
                        .as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .ends_with("-pack")
                })
                .count() as u64;
            Ok(base + (3 - packs) * 100)
        };

        assert!(
            ensure_space_with(&fx.dir, 50, space)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(fx.backup_ids().len(), 4);

        assert_eq!(
            ensure_space_with(&fx.dir, 100, space).await.unwrap(),
            vec!["p1-pack".to_owned()]
        );
        assert_eq!(fx.backup_ids(), vec!["p1-player", "p2-pack", "p3-pack"]);

        let err = ensure_space_with(&fx.dir, 1000, space).await.unwrap_err();
        assert!(matches!(
            err,
            CoreError::PackSync(SyncError::DiskSpace { needed, available })
                if needed == 1000 + SPACE_MARGIN && available == base + 200
        ));
        assert_eq!(fx.backup_ids(), vec!["p1-player", "p3-pack"]);
    }

    #[tokio::test]
    async fn clearing_one_class_or_everything() {
        let fx = Fixture::new();
        let mut pack = pack_record("u1-pack", 1, "v2");
        fx.put(&mut pack, "mods/a.jar", b"aaa", false);
        save(&fx, &pack).await;
        let mut player = player_record("u1-player", 1);
        fx.put(&mut player, "config/c.toml", b"cc", false);
        save(&fx, &player).await;
        let mut future = pack_record("x-future", 2, "v3");
        future.class = Lenient::Unknown("shared".into());
        fx.put(&mut future, "mods/x.jar", b"x", false);
        save(&fx, &future).await;
        // 记录还没写下时中断留下的目录。
        std::fs::create_dir_all(backup_dir(&fx.dir, "y-pack").join("blobs")).unwrap();

        let usage = clear_backups(&fx.dir, BackupClear::Pack).await.unwrap();
        assert!(usage.pack.is_empty());
        assert_eq!((usage.player_bytes, usage.total_bytes), (2, 3));
        let usage = clear_backups(&fx.dir, BackupClear::Player).await.unwrap();
        assert_eq!((usage.player_bytes, usage.total_bytes), (0, 1));
        assert_eq!(fx.backup_ids(), vec!["x-future", "y-pack"]);

        let usage = clear_backups(&fx.dir, BackupClear::All).await.unwrap();
        assert_eq!(usage, BackupUsage::default());
        assert!(!meta_dir(&fx.dir).join(SYNC_BACKUPS_DIR).exists());
        clear_backups(&fx.dir, BackupClear::All).await.unwrap();
    }

    #[tokio::test]
    async fn the_rollback_target_is_the_newest_complete_update_backup() {
        let fx = Fixture::new();
        let mut u1 = pack_record("u1-pack", 1, "v2");
        fx.put(&mut u1, "mods/a.jar", b"a1", false);
        save(&fx, &u1).await;
        let mut u1_player = player_record("u1-player", 1);
        fx.put(&mut u1_player, "config/c.toml", b"c", false);
        save(&fx, &u1_player).await;
        // 更新的一份，blob 已被移走（大小对不上也算缺）。
        let mut u2 = pack_record("u2-pack", 5, "v2");
        fx.put(&mut u2, "mods/a.jar", b"a2", false);
        save(&fx, &u2).await;
        std::fs::write(fx.blob("u2-pack", "blobs/10.bak"), b"a2-and-more").unwrap();
        // 回到上一版换下来的不是目标。
        let mut r3 = record(
            "r3-pack",
            "r3",
            BackupClass::Pack,
            BackupOrigin::Rollback,
            9,
            "v2",
        );
        fx.put(&mut r3, "mods/a.jar", b"a3", false);
        save(&fx, &r3).await;
        let mut u4 = pack_record("u4-pack", 12, "v3");
        u4.version = Some(vref("v2"));
        save(&fx, &u4).await;

        assert_eq!(
            rollback_target(&fx.dir, "v2").await.unwrap(),
            Some(RollbackTarget {
                pack_backup: "u1-pack".into(),
                player_backup: Some("u1-player".into()),
                adopted_backups: Vec::new(),
                version: vref("v1"),
            })
        );
        assert_eq!(
            rollback_target(&fx.dir, "v3").await.unwrap(),
            Some(RollbackTarget {
                pack_backup: "u4-pack".into(),
                player_backup: None,
                adopted_backups: Vec::new(),
                version: vref("v2"),
            })
        );
        assert_eq!(rollback_target(&fx.dir, "v9").await.unwrap(), None);

        // 玩家那份缺了，还原不全，不给。
        std::fs::remove_file(fx.blob("u1-player", "blobs/10.bak")).unwrap();
        assert_eq!(rollback_target(&fx.dir, "v2").await.unwrap(), None);
        let target = RollbackTarget {
            pack_backup: "u1-pack".into(),
            player_backup: Some("u1-player".into()),
            adopted_backups: Vec::new(),
            version: vref("v1"),
        };
        let current = ledger("v2", "1.21.1", "0.16.0", Vec::new());
        let err = rollback_journal(
            &fx.dir,
            "Pack",
            &target,
            &current,
            Some(&modpack("v2", "0.16.0")),
            "r9",
            "task",
            10,
        )
        .await
        .unwrap_err();
        assert!(matches!(
            err,
            CoreError::PackSync(SyncError::NoRollbackTarget)
        ));
    }

    fn version_body(project: &str, status: Option<&str>) -> serde_json::Value {
        let mut body = serde_json::json!({
            "id": "x",
            "project_id": project,
            "name": "1.0",
            "version_number": "1.0",
            "version_type": "release",
            "date_published": "2026-01-01T00:00:00Z",
            "files": [],
        });
        if let Some(status) = status {
            body["status"] = serde_json::json!(status);
        }
        body
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_target_is_visible_only_when_listed_under_the_bound_project() {
        let server = MockServer::start().await;
        for (id, project, status) in [
            ("listed", "proj", Some("listed")),
            ("other", "elsewhere", Some("listed")),
            ("unlisted", "proj", Some("unlisted")),
            ("archived", "proj", Some("archived")),
            ("bare", "proj", None),
        ] {
            Mock::given(method("GET"))
                .and(path(format!("/version/{id}")))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(version_body(project, status)),
                )
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path("/version/gone"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/version/broken"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let client = ModrinthClient::new(petalfall_base::http::build_client().unwrap())
            .with_base_url(server.uri())
            .with_retry(petalfall_base::retry::RetryPolicy {
                max_attempts: 1,
                initial_delay: std::time::Duration::from_millis(1),
                max_delay: std::time::Duration::from_millis(1),
                multiplier: 1.0,
                jitter: false,
            });
        let binding = Binding {
            platform: Platform::Modrinth,
            project_id: "proj".into(),
        };

        assert!(
            target_visible_modrinth(&client, &binding, "listed")
                .await
                .unwrap()
        );
        for id in ["other", "unlisted", "archived", "bare", "gone"] {
            assert!(
                !target_visible_modrinth(&client, &binding, id)
                    .await
                    .unwrap(),
                "{id}"
            );
        }
        let err = target_visible_modrinth(&client, &binding, "broken")
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::ModPlatform(petalfall_modplatform::Error::Status { status: 500, .. })
        ));

        let temp = tempfile::tempdir().unwrap();
        let petalfall = Petalfall::for_test(
            crate::config::PetalfallConfig::default(),
            temp.path().to_path_buf(),
            temp.path().to_path_buf(),
        )
        .with_modrinth_base(server.uri());
        assert!(
            target_visible(&petalfall, &binding, "listed")
                .await
                .unwrap()
        );
    }

    fn curseforge_file_body(
        file_id: u32,
        mod_id: u32,
        status: Option<u8>,
        is_available: Option<bool>,
    ) -> serde_json::Value {
        let mut body = serde_json::json!({
            "id": file_id,
            "modId": mod_id,
            "displayName": format!("Pack {file_id}"),
            "fileName": format!("pack-{file_id}.zip"),
            "releaseType": 1,
            "hashes": [],
            "fileDate": "2026-01-01T00:00:00Z",
            "fileLength": 100,
            "downloadCount": 1,
            "gameVersions": ["1.20.1"],
            "dependencies": [],
            "fileFingerprint": 1
        });
        if let Some(status) = status {
            body["fileStatus"] = serde_json::json!(status);
        }
        if let Some(is_available) = is_available {
            body["isAvailable"] = serde_json::json!(is_available);
        }
        serde_json::json!({ "data": body })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_curseforge_target_is_visible_only_when_usable_under_the_bound_project() {
        use petalfall_modplatform::file_status;

        let server = MockServer::start().await;
        for (file_id, mod_id, status, avail) in [
            (101, 12345, Some(file_status::APPROVED), Some(true)),
            (102, 12345, Some(file_status::RELEASED), Some(true)),
            (103, 99999, Some(file_status::APPROVED), Some(true)),
            (104, 12345, Some(file_status::ARCHIVED), Some(false)),
            (105, 12345, Some(file_status::DELETED), Some(false)),
            (106, 12345, Some(file_status::MALWARE_DETECTED), Some(true)),
            (107, 12345, Some(file_status::APPROVED), Some(false)),
            (108, 12345, Some(file_status::APPROVED), None),
            (109, 12345, None, Some(true)),
        ] {
            Mock::given(method("GET"))
                .and(path(format!("/v1/mods/12345/files/{file_id}")))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(curseforge_file_body(file_id, mod_id, status, avail)),
                )
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path("/v1/mods/12345/files/404"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/12345/files/500"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = CurseForgeClient::new(petalfall_base::http::build_client().unwrap(), "k")
            .with_base_url(server.uri())
            .with_retry(petalfall_base::retry::RetryPolicy {
                max_attempts: 1,
                initial_delay: std::time::Duration::from_millis(1),
                max_delay: std::time::Duration::from_millis(1),
                multiplier: 1.0,
                jitter: false,
            });
        let binding = Binding {
            platform: Platform::CurseForge,
            project_id: "12345".into(),
        };

        assert!(
            target_visible_curseforge_with(&client, &binding, "101")
                .await
                .unwrap()
        );
        assert!(
            target_visible_curseforge_with(&client, &binding, "102")
                .await
                .unwrap()
        );
        for id in ["103", "104", "105", "106", "107", "108", "109", "404"] {
            assert!(
                !target_visible_curseforge_with(&client, &binding, id)
                    .await
                    .unwrap(),
                "file_id={id}"
            );
        }
        let err = target_visible_curseforge_with(&client, &binding, "500")
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::ModPlatform(petalfall_modplatform::Error::Status { status: 500, .. })
        ));
        assert!(matches!(
            target_visible_curseforge_with(&client, &binding, "not-a-number").await,
            Err(CoreError::InvalidProjectId {
                platform: "CurseForge",
                ..
            })
        ));

        let temp = tempfile::tempdir().unwrap();
        let petalfall = Petalfall::for_test(
            crate::config::PetalfallConfig::default(),
            temp.path().to_path_buf(),
            temp.path().to_path_buf(),
        )
        .with_curseforge_base(server.uri())
        .with_curseforge_key("k");
        assert!(target_visible(&petalfall, &binding, "101").await.unwrap());
        assert!(!target_visible(&petalfall, &binding, "104").await.unwrap());
    }

    /// 照应用的写法把一次更新落到盘上：暂存区放新文件、两份备份记录先写下，再逐步改名。
    async fn apply_update(fx: &Fixture, steps: &[JournalStep], records: &[BackupRecord]) {
        for record in records {
            save(fx, record).await;
        }
        let cx = StepContext {
            version_dir: &fx.dir,
            instance_name: "Pack",
        };
        for step in steps {
            forward(&cx, step).await.unwrap();
        }
    }

    fn step(
        target: &str,
        before: Option<&[u8]>,
        after: Option<&[u8]>,
        stash: Option<String>,
        staged: Option<String>,
    ) -> JournalStep {
        JournalStep {
            target: target.into(),
            before: before.map(mark_bytes),
            after: after.map(mark_bytes),
            stash,
            staged,
            extra: BTreeMap::new(),
        }
    }

    #[tokio::test]
    async fn rolling_back_an_update_restores_every_byte() {
        let fx = Fixture::new();
        // 更新之前（v1）：config/c.toml 是玩家改过的受管文件，mods/own.jar 是玩家自己放的。
        let v1_files: [(&str, &[u8]); 8] = [
            ("mods/a.jar", b"a-v1"),
            ("mods/b.jar.disabled", b"b-v1"),
            ("mods/gone.jar", b"gone-v1"),
            ("config/yosbr/options.txt", b"yosbr-v1"),
            ("config/c.toml", b"c-player"),
            ("config/keep.toml", b"keep"),
            ("mods/own.jar", b"own"),
            ("Pack.json", b"{\"id\":\"v1\"}"),
        ];
        for (relative, bytes) in v1_files {
            fx.write(relative, bytes);
        }
        let before_update = fx.snapshot();
        let l1 = ledger(
            "v1",
            "1.21.1",
            "0.15.0",
            vec![
                ledger_file("mods/a.jar", b"a-v1", ChecksumAlgo::Sha1, Some("pa")),
                ledger_file("mods/b.jar", b"b-v1", ChecksumAlgo::Sha1, Some("pb")),
                ledger_file("mods/gone.jar", b"gone-v1", ChecksumAlgo::Sha1, Some("pg")),
                ledger_file(
                    "config/yosbr/options.txt",
                    b"yosbr-v1",
                    ChecksumAlgo::Crc32,
                    None,
                ),
                ledger_file("config/c.toml", b"c-v1", ChecksumAlgo::Crc32, None),
                ledger_file("config/keep.toml", b"keep", ChecksumAlgo::Crc32, None),
            ],
        );
        let l2 = ledger(
            "v2",
            "1.21.1",
            "0.16.0",
            vec![
                ledger_file("mods/a.jar", b"a-v2", ChecksumAlgo::Sha1, Some("pa")),
                ledger_file("mods/b.jar", b"b-v2", ChecksumAlgo::Sha1, Some("pb")),
                ledger_file(
                    "config/yosbr/options.txt",
                    b"yosbr-v2",
                    ChecksumAlgo::Crc32,
                    None,
                ),
                ledger_file("config/c.toml", b"c-v2", ChecksumAlgo::Crc32, None),
                ledger_file("config/keep.toml", b"keep", ChecksumAlgo::Crc32, None),
                ledger_file("mods/new.jar", b"new-v2", ChecksumAlgo::Sha1, Some("pn")),
            ],
        );
        let (m1, m2) = (modpack("v1", "0.15.0"), modpack("v2", "0.16.0"));

        // 更新到 v2。
        let staged = |n: usize, bytes: &[u8]| {
            let relative = format!("sync-staging/v2-abcdef12/files/{n}.bin");
            fx.write(&format!(".petalfall/{relative}"), bytes);
            Some(relative)
        };
        let pack_blob = |n: usize| Some(format!("sync-backups/u1-pack/blobs/{n}.bak"));
        let update_steps = vec![
            step(
                "mods/a.jar",
                Some(b"a-v1"),
                Some(b"a-v2"),
                pack_blob(0),
                staged(0, b"a-v2"),
            ),
            step(
                "mods/b.jar.disabled",
                Some(b"b-v1"),
                Some(b"b-v2"),
                pack_blob(1),
                staged(1, b"b-v2"),
            ),
            step("mods/gone.jar", Some(b"gone-v1"), None, pack_blob(2), None),
            step(
                "config/yosbr/options.txt",
                Some(b"yosbr-v1"),
                Some(b"yosbr-v2"),
                pack_blob(3),
                staged(2, b"yosbr-v2"),
            ),
            step(
                "config/c.toml",
                Some(b"c-player"),
                Some(b"c-v2"),
                Some("sync-backups/u1-player/blobs/0.bak".into()),
                staged(3, b"c-v2"),
            ),
            step(
                "mods/new.jar",
                None,
                Some(b"new-v2"),
                None,
                staged(4, b"new-v2"),
            ),
            step(
                INSTANCE_JSON_TARGET,
                Some(b"{\"id\":\"v1\"}"),
                Some(b"{\"id\":\"v2\"}"),
                pack_blob(4),
                staged(5, b"{\"id\":\"v2\"}"),
            ),
        ];
        let backup_file = |path: &str, n: usize, bytes: &[u8], disabled: bool| BackupFile {
            path: path.into(),
            blob: format!("blobs/{n}.bak"),
            mark: mark_bytes(bytes),
            disabled,
            extra: BTreeMap::new(),
        };
        let mut u1_pack = pack_record("u1-pack", 1_000, "v2");
        u1_pack.files = vec![
            backup_file("mods/a.jar", 0, b"a-v1", false),
            backup_file("mods/b.jar", 1, b"b-v1", true),
            backup_file("mods/gone.jar", 2, b"gone-v1", false),
            backup_file("config/yosbr/options.txt", 3, b"yosbr-v1", false),
        ];
        u1_pack.added = vec!["mods/new.jar".into()];
        u1_pack.ledger_before = Some(l1.clone());
        u1_pack.modpack_before = Some(m1.clone());
        u1_pack.instance_json_blob = Some("blobs/4.bak".into());
        let mut u1_player = player_record("u1-player", 1_000);
        u1_player.files = vec![backup_file("config/c.toml", 0, b"c-player", false)];
        apply_update(&fx, &update_steps, &[u1_pack, u1_player]).await;

        // 更新之后玩家启用了 b，改了 new.jar。
        std::fs::rename(
            fx.dir.join("mods").join("b.jar.disabled"),
            fx.dir.join("mods").join("b.jar"),
        )
        .unwrap();
        fx.write("mods/new.jar", b"new-edited");
        let after_update = fx.snapshot();

        let target = rollback_target(&fx.dir, "v2").await.unwrap().unwrap();
        assert_eq!(
            target,
            RollbackTarget {
                pack_backup: "u1-pack".into(),
                player_backup: Some("u1-player".into()),
                adopted_backups: Vec::new(),
                version: vref("v1"),
            }
        );
        let (journal, records) = rollback_journal(
            &fx.dir,
            "Pack",
            &target,
            &l2,
            Some(&m2),
            "r2",
            "task-r",
            2_000,
        )
        .await
        .unwrap();

        assert_eq!(journal.kind, Lenient::Known(JournalKind::Rollback));
        assert_eq!(
            (journal.update_id.as_str(), journal.task_id.as_str()),
            ("r2", "task-r")
        );
        assert_eq!(journal.from_version, Some(vref("v2")));
        assert_eq!(journal.to_version, vref("v1"));
        assert_eq!(journal.ledger_before, Some(l2.clone()));
        assert_eq!(journal.ledger_after, l1);
        assert_eq!(
            (&journal.modpack_before, &journal.modpack_after),
            (&m2, &m1)
        );
        assert_eq!(
            journal.backup_ids,
            vec!["r2-pack".to_owned(), "r2-player".to_owned()]
        );
        assert_eq!(
            journal.refreshed_mod_defaults,
            vec!["config/yosbr/options.txt".to_owned()]
        );
        let targets: Vec<&str> = journal.steps.iter().map(|s| s.target.as_str()).collect();
        assert_eq!(
            targets,
            vec![
                "mods/b.jar",
                "mods/new.jar",
                "mods/a.jar",
                "mods/b.jar.disabled",
                "mods/gone.jar",
                "config/yosbr/options.txt",
                "config/c.toml",
                INSTANCE_JSON_TARGET,
            ]
        );

        let history = &journal.history;
        assert_eq!(history.kind, Lenient::Known(HistoryKind::Rollback));
        assert_eq!(
            (history.from.clone(), history.to.clone()),
            (Some(vref("v2")), vref("v1"))
        );
        assert_eq!(
            history.loader_from.as_ref().map(|l| l.version.as_str()),
            Some("0.16.0")
        );
        assert_eq!(
            history.loader_to.as_ref().map(|l| l.version.as_str()),
            Some("0.15.0")
        );
        let mods = |list: &[HistoryMod]| -> Vec<(String, Option<String>)> {
            list.iter()
                .map(|m| (m.path.clone(), m.project_id.clone()))
                .collect()
        };
        assert_eq!(
            mods(&history.updated),
            vec![
                ("mods/a.jar".into(), Some("pa".into())),
                ("mods/b.jar".into(), Some("pb".into()))
            ]
        );
        assert_eq!(
            mods(&history.added),
            vec![("mods/gone.jar".into(), Some("pg".into()))]
        );
        assert_eq!(
            mods(&history.removed),
            vec![("mods/new.jar".into(), Some("pn".into()))]
        );
        assert_eq!(history.player_backed_up, vec!["mods/new.jar".to_owned()]);
        assert_eq!(history.backup_ids, journal.backup_ids);

        // 与账本相同的进 pack 类；玩家改过的 new.jar 进 player 类。
        let [r2_pack, r2_player] = records.as_slice() else {
            panic!("应有两份新备份：{records:?}");
        };
        let files = |record: &BackupRecord| -> Vec<(String, bool, FileMark)> {
            record
                .files
                .iter()
                .map(|f| (f.path.clone(), f.disabled, f.mark.clone()))
                .collect()
        };
        assert_eq!(r2_pack.backup_id, "r2-pack");
        assert_eq!(r2_pack.origin, Lenient::Known(BackupOrigin::Rollback));
        assert_eq!(r2_pack.version, Some(vref("v2")));
        assert_eq!(r2_pack.replaced_by.as_deref(), Some("v1"));
        assert_eq!(
            files(r2_pack),
            vec![
                ("mods/a.jar".into(), false, mark_bytes(b"a-v2")),
                ("mods/b.jar".into(), false, mark_bytes(b"b-v2")),
                (
                    "config/yosbr/options.txt".into(),
                    false,
                    mark_bytes(b"yosbr-v2")
                ),
                ("config/c.toml".into(), false, mark_bytes(b"c-v2")),
            ]
        );
        assert_eq!(r2_pack.added, vec!["mods/gone.jar".to_owned()]);
        assert_eq!(r2_pack.ledger_before, Some(l2.clone()));
        assert_eq!(r2_pack.modpack_before, Some(m2.clone()));
        assert!(r2_pack.instance_json_blob.is_some());
        assert_eq!(r2_player.class, Lenient::Known(BackupClass::Player));
        assert_eq!(
            files(r2_player),
            vec![("mods/new.jar".into(), false, mark_bytes(b"new-edited"))]
        );

        // 照应用的写法落地：实例回到更新之前的每个字节。
        apply_update(&fx, &journal.steps, &records).await;
        assert_eq!(fx.snapshot(), before_update);

        // 倒着撤回：回到回滚之前，被用掉的备份也原样回来。
        let cx = StepContext {
            version_dir: &fx.dir,
            instance_name: "Pack",
        };
        for step in journal.steps.iter().rev() {
            backward(&cx, step).await.unwrap();
        }
        assert_eq!(fx.snapshot(), after_update);
        assert_eq!(rollback_target(&fx.dir, "v2").await.unwrap(), Some(target));

        // 再做一遍并轮换：blob 已移回实例的那次更新的两份删掉，回到上一版换下来的两份留着。
        for step in &journal.steps {
            forward(&cx, step).await.unwrap();
        }
        assert_eq!(fx.snapshot(), before_update);
        assert_eq!(
            rotate_backups(&fx.dir, 3_000).await.unwrap(),
            vec!["u1-pack".to_owned(), "u1-player".to_owned()]
        );
        assert_eq!(fx.backup_ids(), vec!["r2-pack", "r2-player"]);
        assert_eq!(rollback_target(&fx.dir, "v1").await.unwrap(), None);
    }

    #[tokio::test]
    async fn files_already_back_in_place_get_no_step() {
        let fx = Fixture::new();
        fx.write("mods/a.jar", b"a-v1");
        let mut u1 = pack_record("u1-pack", 1, "v2");
        fx.put(&mut u1, "mods/a.jar", b"a-v1", false);
        u1.ledger_before = Some(ledger("v1", "1.21.1", "0.15.0", Vec::new()));
        u1.modpack_before = Some(modpack("v1", "0.15.0"));
        save(&fx, &u1).await;
        let target = rollback_target(&fx.dir, "v2").await.unwrap().unwrap();
        let current = ledger("v2", "1.21.1", "0.16.0", Vec::new());
        let (journal, records) = rollback_journal(
            &fx.dir,
            "Pack",
            &target,
            &current,
            Some(&modpack("v2", "0.16.0")),
            "r2",
            "t",
            5,
        )
        .await
        .unwrap();
        assert!(journal.steps.is_empty());
        assert!(records.is_empty());
        assert!(journal.backup_ids.is_empty());
    }

    #[tokio::test]
    async fn a_backup_missing_the_ledger_before_it_is_reported() {
        let fx = Fixture::new();
        let mut u1 = pack_record("u1-pack", 1, "v2");
        fx.put(&mut u1, "mods/a.jar", b"a-v1", false);
        save(&fx, &u1).await;
        let target = rollback_target(&fx.dir, "v2").await.unwrap().unwrap();
        let current = ledger("v2", "1.21.1", "0.16.0", Vec::new());
        let err = rollback_journal(
            &fx.dir,
            "Pack",
            &target,
            &current,
            Some(&modpack("v2", "0.16.0")),
            "r2",
            "t",
            5,
        )
        .await
        .unwrap_err();
        assert!(matches!(
            err,
            CoreError::JsonFileInvalid { ref path, .. }
                if *path == backup_dir(&fx.dir, "u1-pack").join(BACKUP_RECORD_FILE)
        ));
    }

    #[tokio::test]
    async fn rollback_restores_filled_lines_so_restored_mod_defaults_stay_unmodified() {
        use crate::game_lang::{read_filled_lines, record_filled_lines};
        use crate::pack_sync::apply::{JournalInputs, build_journal, run_journal};
        use crate::pack_sync::disk::{ledger_request, snapshot};
        use crate::pack_sync::model::{
            Action, DesiredState, LineChange, PackFile, Plan, PlanItem, StagedFile, StagedSet,
            StagingDir, StashClass,
        };

        let fx = Fixture::new();
        let yosbr = "config/yosbr/options.txt";
        let v1_pack = b"fov:0.6\n";
        let v1_filled = b"fov:0.6\nlang:zh_cn\nonboardAccessibility:false\n";
        let v2_pack = b"fov:0.8\n";

        // 1. 首次启动在 config/yosbr/options.txt 末尾补了两行，并记进 filled-options.json。
        fx.write(yosbr, v1_filled);
        record_filled_lines(
            &fx.dir,
            &[(
                yosbr,
                vec![
                    "lang:zh_cn".to_owned(),
                    "onboardAccessibility:false".to_owned(),
                ],
            )],
        )
        .await
        .unwrap();

        let v1_entry = ledger_file(yosbr, v1_pack, ChecksumAlgo::Crc32, None);
        let l1 = ledger("v1", "1.21.1", "0.15.0", vec![v1_entry.clone()]);
        let m1 = modpack("v1", "0.15.0");
        let v2_entry = ledger_file(yosbr, v2_pack, ChecksumAlgo::Crc32, None);
        let l2 = ledger("v2", "1.21.1", "0.15.0", vec![v2_entry]);

        let desired = DesiredState {
            binding: Some(Binding {
                platform: Platform::Modrinth,
                project_id: "Sakura01".into(),
            }),
            signed: None,
            version: vref("v2"),
            pack: PackFile {
                url: "https://cdn.modrinth.com/pack.mrpack".into(),
                file_name: "pack.mrpack".into(),
                sha1: None,
                sha512: Some("abcdef12".repeat(16)),
                size: 100,
                send_cdn_credential: false,
            },
            name: "Pack".into(),
            minecraft: "1.21.1".into(),
            loader: Some(PackLoader {
                kind: PackLoaderKind::Fabric,
                version: "0.15.0".into(),
            }),
            recommended_ram_mb: None,
            source_format: None,
            files: Vec::new(),
            remote_files: 0,
            override_files: 1,
        };
        let staging = StagingDir::for_target(&fx.dir, &desired);
        let blob = staging.blob_path(&PathKey::of(yosbr));
        std::fs::create_dir_all(blob.parent().unwrap()).unwrap();
        std::fs::write(&blob, v2_pack).unwrap();
        let mut staged = StagedSet::default();
        staged.files.insert(
            PathKey::of(yosbr),
            StagedFile {
                blob,
                mark: mark_bytes(v2_pack),
                written: checksum_bytes(v2_pack, ChecksumAlgo::Crc32),
                sha1: None,
            },
        );
        let plan = Plan {
            from: Some(vref("v1")),
            target: vref("v2"),
            target_key: desired.key(),
            line_change: LineChange::Same,
            items: vec![PlanItem {
                key: PathKey::of(yosbr),
                path: yosbr.into(),
                action: Action::Replace {
                    stash: StashClass::Pack,
                },
                policy: FilePolicy::Soft,
                origin: FileOrigin::Override,
                provenance: Provenance::Bundled,
                project_id: None,
                title: None,
                as_disabled: false,
                expect: Some(checksum_bytes(v2_pack, ChecksumAlgo::Crc32)),
                size: v2_pack.len() as u64,
                notes: Vec::new(),
            }],
            unchanged: 0,
            tracked_before: 1,
            download_bytes: 0,
            ledger_after: l2.clone(),
            backfill: None,
        };
        let history = HistoryEntry {
            id: "u1".into(),
            at: 1_000,
            kind: Lenient::Known(HistoryKind::Update),
            from: Some(vref("v1")),
            to: vref("v2"),
            minecraft_from: Some("1.21.1".into()),
            minecraft_to: Some("1.21.1".into()),
            loader_from: m1.loader.clone(),
            loader_to: m1.loader.clone(),
            added: Vec::new(),
            updated: Vec::new(),
            removed: Vec::new(),
            bundled_changed: vec![yosbr.into()],
            scripts_changed: 0,
            player_backed_up: Vec::new(),
            soft_kept: Vec::new(),
            not_placed: Vec::new(),
            unlinked: Vec::new(),
            disabled_maybe_reenabled: Vec::new(),
            backup_ids: Vec::new(),
            update_notes: None,
            extra: BTreeMap::new(),
        };

        // 2. 更新 v1 -> v2：换上新版，并清掉 filled-options.json；pack 备份留住了更新前的补行记账。
        let (update_journal, update_backups) = build_journal(
            &fx.dir,
            "Pack",
            JournalInputs {
                update_id: "u1",
                task_id: "t1",
                kind: JournalKind::Update,
                plan: &plan,
                staged: &staged,
                staged_pack: None,
                staging: &staging,
                loader: None,
                ledger_before: Some(&l1),
                modpack_before: Some(&m1),
                desired: &desired,
                history,
                now: 1_000,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            update_backups[0].filled_lines_before.get(yosbr),
            Some(&vec![
                "lang:zh_cn".to_owned(),
                "onboardAccessibility:false".to_owned(),
            ])
        );
        run_journal(&fx.dir, "Pack", update_journal, update_backups)
            .await
            .unwrap();
        assert_eq!(
            read_filled_lines(&fx.dir).await.unwrap().lines_for(yosbr),
            None
        );

        // 模拟 v2 期间另补过别的行：回滚应先清掉 v2 的行，再恢复 v1 的行。
        record_filled_lines(&fx.dir, &[(yosbr, vec!["lang:en_gb".to_owned()])])
            .await
            .unwrap();

        // 3. 回到上一版 v2 -> v1：旧文件（带补行）回到原处，filled-options.json 也随之恢复。
        let current_ledger = crate::pack_sync::store::load_state(&fx.dir)
            .await
            .unwrap()
            .unwrap();
        let current_modpack = crate::modpack::read_instance_modpack(&fx.dir)
            .await
            .unwrap()
            .unwrap();
        let target = rollback_target(&fx.dir, "v2").await.unwrap().unwrap();
        let (rb_journal, rb_backups) = rollback_journal(
            &fx.dir,
            "Pack",
            &target,
            &current_ledger,
            Some(&current_modpack),
            "r2",
            "t2",
            2_000,
        )
        .await
        .unwrap();
        run_journal(&fx.dir, "Pack", rb_journal, rb_backups)
            .await
            .unwrap();

        assert_eq!(std::fs::read(fx.dir.join(yosbr)).unwrap(), v1_filled);
        assert_eq!(
            read_filled_lines(&fx.dir).await.unwrap().lines_for(yosbr),
            Some(
                &[
                    "lang:zh_cn".to_owned(),
                    "onboardAccessibility:false".to_owned(),
                ][..]
            )
        );

        // 4. 之后再对盘：去掉恢复回来的补行后与 ledger_before.written 一致，不会被误判成玩家改过。
        let restored_ledger = crate::pack_sync::store::load_state(&fx.dir)
            .await
            .unwrap()
            .unwrap();
        let req = ledger_request(&restored_ledger.files[0]);
        let disk = snapshot(&fx.dir, &[req], Some(&restored_ledger))
            .await
            .unwrap();
        let found = &disk.files[&PathKey::of(yosbr)];
        assert_eq!(found.checksum, v1_entry.written);
        assert_eq!(found.size, v1_entry.size);
    }
}
