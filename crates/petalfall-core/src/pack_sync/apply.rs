//! 应用：按计划排出应用日志的步骤与备份记录，先写记录与日志，再逐步落地，最后写账本、`modpack.json` 与更新记录。
//!
//! 落地后的账本在排日志时就补齐：放进来的文件的 written、大小与 sha1 取自暂存区那一份，修改时刻取暂存文件的。同卷
//! 改名既不改内容也不改修改时刻，落地后盘上就是这些值；日志因此自带完整的 `ledger_after`，中断后续做完成时照写即可，
//! 不必再读盘。没放进来的文件（采纳、保留、未变的）不碰它们在账本里的记录：玩家改过而保留的文件，账本里记的是整合包
//! 的基线，拿盘上的大小与修改时刻去盖，会让之后的对盘把改动当成没改过。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use petalfall_modpack::{PackFormat, SafeRelativePath};

use super::disk::mtime_ms;
use super::error::SyncError;
use super::hash::{Checksum, FileMark, mark_file};
use super::model::{
    Action, DesiredState, LoaderPrep, PathKey, Plan, PlanItem, StagedFile, StagedSet, StagingDir,
    StashClass, SyncOutcome,
};
use super::policy::DISABLED_SUFFIX;
use super::staging::StagedPack;
use super::steps::{INSTANCE_JSON_TARGET, StepContext, forward};
use super::store::{
    ApplyJournal, BackupClass, BackupFile, BackupOrigin, BackupRecord, HashSource, HistoryEntry,
    JOURNAL_SIGNED_KEY, JOURNAL_SIGNED_SETTLE_KEY, JournalKind, JournalStep, Lenient,
    SYNC_BACKUP_FORMAT, SYNC_BACKUPS_DIR, SYNC_JOURNAL_FORMAT, SignedSettlePayload, SyncState,
    append_history_once, remove_journal, save_backup_record, save_journal, save_state,
};
use crate::error::Result;
use crate::game_lang::{
    MOD_DEFAULT_OPTIONS, forget_filled_lines, read_filled_lines, record_filled_lines,
};
use crate::link_guard::first_link_level;
use crate::modpack::{InstanceModpack, MODPACK_INFO_SCHEMA, write_instance_modpack};

/// 备份目录里存放被换下文件的子目录。
const BLOBS_DIR: &str = "blobs";

pub struct JournalInputs<'a> {
    pub update_id: &'a str,
    pub task_id: &'a str,
    pub kind: JournalKind,
    pub plan: &'a Plan,
    pub staged: &'a StagedSet,
    pub staged_pack: Option<&'a StagedPack>,
    pub staging: &'a StagingDir,
    pub loader: Option<&'a LoaderPrep>,
    pub ledger_before: Option<&'a SyncState>,
    /// 平台整合包为 `Some`；自托管签名档无 `modpack.json`，传 `None`。
    pub modpack_before: Option<&'a InstanceModpack>,
    pub desired: &'a DesiredState,
    pub history: HistoryEntry,
    pub now: u64,
}

/// 改写版本 id、版本号、游戏版本、加载器、两个计数、推荐内存与包本身的格式；导入时刻、整合包名与来源保持原值。
/// 包本身的格式照新版本的写：作者把 MCBBS 包改成普通 CurseForge 格式发布后，诊断包不再说它是 MCBBS 格式。
pub fn modpack_after(before: &InstanceModpack, desired: &DesiredState) -> InstanceModpack {
    InstanceModpack {
        version_id: Some(desired.version.version_id.clone()),
        version: desired.version.version_number.clone(),
        minecraft: desired.minecraft.clone(),
        loader: desired.loader.clone(),
        remote_files: desired.remote_files,
        override_files: desired.override_files,
        recommended_ram_mb: desired.recommended_ram_mb,
        source_format: desired.source_format,
        ..before.clone()
    }
}

/// 按计划排步骤：先把要删的旧文件移进备份，再换文件，再放新文件，实例版本 JSON 一步排在最后。删在前，整合包把
/// 某个文件换成同名目录时，目录才建得出来。
///
/// 换下来的文件按类别进 `sync-backups/<update_id>-pack` 或 `-player`：要删的与整合包换新的进前者，玩家改过的进
/// 后者。整合包那份总会生成：它带着更新之前的账本、`modpack.json` 与版本 JSON，回到上一版靠它，哪怕这次只加了
/// 文件。玩家那份没有文件就不生成。改用整合包的配置（`JournalKind::Adopt`）不换版本，只写玩家那份。
///
/// 计划之后盘上又有了变化时照此刻的样子记：要删的文件已经不在就不排这一步；要放新文件的位置上此刻有文件，就照样
/// 先移进备份（计划里没料到的那一份进玩家备份），不留下被直接盖掉的文件。
pub async fn build_journal(
    version_dir: &Path,
    instance_name: &str,
    inputs: JournalInputs<'_>,
) -> Result<(ApplyJournal, Vec<BackupRecord>)> {
    let plan = inputs.plan;
    let mut pack = BackupDraft::new(inputs.update_id, BackupClass::Pack);
    let mut player = BackupDraft::new(inputs.update_id, BackupClass::Player);
    let mut steps = Vec::new();
    let mut added = Vec::new();
    let mut landed: HashMap<PathKey, Landed> = HashMap::new();
    let mut refreshed_mod_defaults = Vec::new();
    let mut stashed_mod_defaults: BTreeSet<&'static str> = BTreeSet::new();

    for item in plan
        .items
        .iter()
        .filter(|item| item.action == Action::Remove)
    {
        let target = landing(item);
        let Some(before) = mark_file(&resolve(version_dir, &target)?).await? else {
            continue;
        };
        let stash = pack.stash(item, before.clone());
        steps.push(step(target, Some(before), None, Some(stash), None));
        if let Some(known) = mod_default_key(&item.path) {
            stashed_mod_defaults.insert(known);
            push_unique_ascii_case(&mut refreshed_mod_defaults, &item.path);
        }
    }

    let placements = plan
        .items
        .iter()
        .filter(|item| matches!(item.action, Action::Replace { .. }))
        .chain(plan.items.iter().filter(|item| item.action == Action::Add));
    for item in placements {
        let target = landing(item);
        let staged = staged_for(inputs.staged, inputs.staging, &item.key)?;
        let before = mark_file(&resolve(version_dir, &target)?).await?;
        let stash = match &before {
            Some(mark) => {
                let draft = match item.action {
                    Action::Replace {
                        stash: StashClass::Pack,
                    } => &mut pack,
                    _ => &mut player,
                };
                Some(draft.stash(item, mark.clone()))
            }
            None => {
                // 记账本写法（不带 .disabled）：回到上一版按它在账本里找到这一条，原名与停用名都移走，
                // 玩家之后改了启用状态也找得到。
                added.push(item.path.clone());
                None
            }
        };
        steps.push(step(
            target,
            before.clone(),
            Some(staged.mark.clone()),
            stash,
            Some(inputs.staging.meta_relative(&staged.blob)),
        ));
        landed.insert(item.key.clone(), Landed::of(staged).await?);
        if let Some(known) = mod_default_key(&item.path) {
            if before.is_some() {
                stashed_mod_defaults.insert(known);
            }
            push_unique_ascii_case(&mut refreshed_mod_defaults, &item.path);
        }
    }

    let has_prev_version = plan.from.is_some();
    let mut instance_json_blob = None;
    if let Some(loader) = inputs.loader {
        let current = version_dir.join(format!("{instance_name}.json"));
        let before = mark_file(&current).await?;
        let stash = before.as_ref().map(|_| {
            let draft = if has_prev_version {
                &mut pack
            } else {
                &mut player
            };
            let blob = draft.reserve();
            let stash = draft.stash_path(&blob);
            instance_json_blob = Some(blob);
            stash
        });
        steps.push(step(
            INSTANCE_JSON_TARGET.to_owned(),
            before,
            Some(loader.mark.clone()),
            stash,
            Some(inputs.staging.meta_relative(&loader.staged_instance_json)),
        ));
    }

    let mut ledger_after = plan.ledger_after.clone();
    if let Some(staged_pack) = inputs.staged_pack {
        // 平台未提供包文件 SHA-512（如 CurseForge）时回填暂存阶段本地算出的值，确保账本非空。
        if ledger_after
            .pack
            .sha512
            .as_deref()
            .is_none_or(str::is_empty)
        {
            ledger_after.pack.sha512 = Some(staged_pack.sha512.clone());
        }
        ledger_after.pack.size = Some(staged_pack.size);
        ledger_after.pack.hash_source = Lenient::Known(HashSource::Computed);
    }
    for file in &mut ledger_after.files {
        if let Some(landed) = landed.get(&PathKey::of(&file.path)) {
            file.written = landed.written.clone();
            file.size = landed.size;
            file.sha1 = landed.sha1.clone();
            file.mtime_ms = landed.mtime_ms;
        }
    }

    let mut filled_lines_before = snapshot_filled_lines(version_dir, &stashed_mod_defaults).await?;
    // 改用整合包的配置不换版本：没有整合包那份备份，换下的玩家文件连同补行记账都记在玩家那份上。
    let adopting = inputs.kind == JournalKind::Adopt;
    let origin = match inputs.kind {
        JournalKind::Update => BackupOrigin::Update,
        JournalKind::Rollback => BackupOrigin::Rollback,
        JournalKind::Adopt => BackupOrigin::Adopt,
    };
    let record = |draft: BackupDraft| BackupRecord {
        format: SYNC_BACKUP_FORMAT,
        backup_id: draft.id,
        update_id: inputs.update_id.to_owned(),
        class: Lenient::Known(draft.class),
        origin: Lenient::Known(origin),
        created_at: inputs.now,
        version: plan.from.clone(),
        replaced_by: Some(plan.target.version_id.clone()),
        files: draft.files,
        added: Vec::new(),
        ledger_before: None,
        modpack_before: None,
        instance_json_blob: None,
        filled_lines_before: BTreeMap::new(),
        extra: Default::default(),
    };
    let is_signed = inputs.modpack_before.is_none();
    // 首次对齐尚无上一版（`plan.from == None`），不写 pack 类备份，避免写出缺少 `version` 的不可回退记录。
    let mut records = Vec::new();
    if has_prev_version && !adopting {
        records.push(BackupRecord {
            added,
            ledger_before: inputs.ledger_before.cloned(),
            modpack_before: inputs.modpack_before.cloned(),
            instance_json_blob: instance_json_blob.take(),
            filled_lines_before: std::mem::take(&mut filled_lines_before),
            ..record(pack)
        });
    }
    if !player.files.is_empty() || instance_json_blob.is_some() {
        records.push(BackupRecord {
            instance_json_blob,
            filled_lines_before: if adopting {
                filled_lines_before
            } else {
                BTreeMap::new()
            },
            ..record(player)
        });
    }
    let backup_ids: Vec<String> = records
        .iter()
        .map(|record| record.backup_id.clone())
        .collect();

    let journal_modpack_before = match inputs.modpack_before {
        Some(before) => before.clone(),
        None => signed_journal_placeholder(
            inputs.ledger_before.map(|l| &l.pack),
            inputs.desired,
            inputs.now,
        ),
    };
    let journal_modpack_after = if adopting {
        journal_modpack_before.clone()
    } else {
        modpack_after(&journal_modpack_before, inputs.desired)
    };
    let mut extra = BTreeMap::new();
    if is_signed {
        extra.insert(JOURNAL_SIGNED_KEY.to_owned(), serde_json::Value::Bool(true));
        // 改用配置不换版本，续做完成时不该再结算一遍绑定。
        if let Some(meta) = inputs.desired.signed.as_ref().filter(|_| !adopting) {
            let payload = SignedSettlePayload {
                stamp: meta.stamp.clone(),
                moved_to: meta.moved_to.clone(),
                confirmed_hosts_add: meta.confirmed_hosts_add.clone(),
                recommended_memory_mb: inputs.desired.recommended_ram_mb,
                java_major: meta.java_major,
                new_known_groups: meta.new_known_groups.clone(),
                new_selected_groups: meta.new_selected_groups.clone(),
            };
            if let Ok(value) = serde_json::to_value(payload) {
                extra.insert(JOURNAL_SIGNED_SETTLE_KEY.to_owned(), value);
            }
        }
    }

    let mut history = inputs.history;
    history.backup_ids = backup_ids.clone();
    history.update_notes = inputs
        .desired
        .signed
        .as_ref()
        .and_then(|signed| signed.update_notes.clone());
    let journal = ApplyJournal {
        format: SYNC_JOURNAL_FORMAT,
        update_id: inputs.update_id.to_owned(),
        task_id: inputs.task_id.to_owned(),
        kind: Lenient::Known(inputs.kind),
        created_at: inputs.now,
        from_version: plan.from.clone(),
        to_version: plan.target.clone(),
        steps,
        ledger_before: inputs.ledger_before.cloned(),
        ledger_after,
        modpack_before: journal_modpack_before,
        modpack_after: journal_modpack_after,
        history,
        backup_ids,
        refreshed_mod_defaults,
        restored_mod_defaults: BTreeMap::new(),
        extra,
    };
    Ok((journal, records))
}

/// 自托管签名整合包不落盘 `modpack.json`，在日志中以占位结构携带游戏版本与加载器供恢复阶段计算基底目录。
pub(crate) fn signed_journal_placeholder(
    pack_before: Option<&super::store::PackRecord>,
    desired: &DesiredState,
    now: u64,
) -> InstanceModpack {
    InstanceModpack {
        schema: MODPACK_INFO_SCHEMA,
        format: PackFormat::Modrinth,
        platform: None,
        project_id: None,
        version_id: pack_before
            .and_then(|pack| pack.version.as_ref())
            .map(|v| v.version_id.clone()),
        name: desired.name.clone(),
        version: pack_before
            .and_then(|pack| pack.version.as_ref())
            .and_then(|v| v.version_number.clone()),
        minecraft: pack_before
            .map(|pack| pack.minecraft.clone())
            .unwrap_or_else(|| desired.minecraft.clone()),
        loader: pack_before
            .map(|pack| pack.loader.clone())
            .unwrap_or_else(|| desired.loader.clone()),
        remote_files: desired.remote_files,
        override_files: desired.override_files,
        installed_at: now,
        recommended_ram_mb: desired.recommended_ram_mb,
        source_format: None,
    }
}

/// 先查全部目标的路径上有没有联接或链接（有就整次不动），再写备份记录、写日志，然后逐步落地，最后收尾。
/// 日志写下之后出错时日志留着，实例进入「未完成」，由续做收拾；这之后不看取消。
pub async fn run_journal(
    version_dir: &Path,
    instance_name: &str,
    journal: ApplyJournal,
    backups: Vec<BackupRecord>,
) -> Result<SyncOutcome> {
    run_journal_with(version_dir, instance_name, journal, backups, || {}).await
}

/// 同 [`run_journal`]，在应用日志写盘后立即调用 `on_committed`，让外层单调记住这次改动已越过不可取消点。
pub(crate) async fn run_journal_with(
    version_dir: &Path,
    instance_name: &str,
    journal: ApplyJournal,
    backups: Vec<BackupRecord>,
    on_committed: impl FnOnce(),
) -> Result<SyncOutcome> {
    for step in &journal.steps {
        guard_target(version_dir, step).await?;
    }
    for record in &backups {
        save_backup_record(version_dir, record).await?;
    }
    save_journal(version_dir, &journal).await?;
    on_committed();

    let cx = StepContext {
        version_dir,
        instance_name,
    };
    for step in &journal.steps {
        forward(&cx, step).await?;
    }
    settle_journal(version_dir, &journal).await?;

    Ok(SyncOutcome {
        version: journal.history.to.clone(),
        history_id: journal.history.id.clone(),
        loader_changed: journal
            .steps
            .iter()
            .any(|step| step.target == INSTANCE_JSON_TARGET),
        backup_ids: journal.backup_ids.clone(),
        unlinked: Vec::new(),
        missing_assets: 0,
    })
}

/// 日志里的步骤都落了地之后的收尾：写 `sync-state.json`（`ledger_after`）与 `modpack.json`（`modpack_after`），
/// 去掉被换掉的模组默认设置名下的补行记录，追加日志里的那条更新记录，最后删日志。续做完成时改好 `ledger_after`
/// 与记录之后也走这里。
///
/// 删日志排在最后：在它之前断掉，日志还在，续做会把这几步再走一遍，账本与 `modpack.json` 照样写成同样的内容，
/// 记录按 id 认出已经记过，不再追加。
pub async fn settle_journal(version_dir: &Path, journal: &ApplyJournal) -> Result<()> {
    save_state(version_dir, &journal.ledger_after).await?;
    if !journal.is_signed() {
        write_instance_modpack(version_dir, &journal.modpack_after).await?;
    }
    // 就地更新只在实例隔离着、工作目录就是实例目录时进行，补行记录就在实例目录下。
    for relative in &journal.refreshed_mod_defaults {
        forget_filled_lines(version_dir, relative).await?;
    }
    if !journal.restored_mod_defaults.is_empty() {
        let restored: Vec<(&str, Vec<String>)> = journal
            .restored_mod_defaults
            .iter()
            .map(|(relative, lines)| (relative.as_str(), lines.clone()))
            .collect();
        record_filled_lines(version_dir, &restored).await?;
    }
    append_history_once(version_dir, journal.history.clone()).await?;
    remove_journal(version_dir).await
}

/// 若路径命中三份模组默认设置之一（不分大小写），返回其在 `filled-options.json` 里的规范键。
pub(crate) fn mod_default_key(relative: &str) -> Option<&'static str> {
    MOD_DEFAULT_OPTIONS
        .into_iter()
        .find(|known| known.eq_ignore_ascii_case(relative))
}

/// 取出这批被换下或删掉的模组默认设置此刻在 `filled-options.json` 里的补行记账。
pub(crate) async fn snapshot_filled_lines(
    version_dir: &Path,
    keys: &BTreeSet<&'static str>,
) -> Result<BTreeMap<String, Vec<String>>> {
    if keys.is_empty() {
        return Ok(BTreeMap::new());
    }
    let filled = read_filled_lines(version_dir).await?;
    let mut snapshot = BTreeMap::new();
    for &known in keys {
        if let Some(lines) = filled.lines_for(known)
            && !lines.is_empty()
        {
            snapshot.insert(known.to_owned(), lines.to_vec());
        }
    }
    Ok(snapshot)
}

fn push_unique_ascii_case(list: &mut Vec<String>, path: &str) {
    if !list.iter().any(|seen| seen.eq_ignore_ascii_case(path)) {
        list.push(path.to_owned());
    }
}

/// 盘上的落点：停用着的带 `.disabled`。
fn landing(item: &PlanItem) -> String {
    if item.as_disabled {
        format!("{}{DISABLED_SUFFIX}", item.path)
    } else {
        item.path.clone()
    }
}

fn safe_target(target: &str) -> Result<SafeRelativePath> {
    SafeRelativePath::new(target).map_err(|source| {
        petalfall_modpack::Error::UnsafePath {
            path: target.to_owned(),
            source,
        }
        .into()
    })
}

fn resolve(version_dir: &Path, target: &str) -> Result<PathBuf> {
    Ok(safe_target(target)?.resolve_under(version_dir))
}

/// 目标路径上（实例目录之下、含目标自己）有联接或链接时报 AliasInPath：改名会穿过它动到实例以外的文件。
async fn guard_target(version_dir: &Path, step: &JournalStep) -> Result<()> {
    if step.target == INSTANCE_JSON_TARGET {
        // 版本 JSON 直接在实例目录里，之下没有别的层级。
        return Ok(());
    }
    let target = safe_target(&step.target)?;
    match first_link_level(version_dir, &target).await? {
        Some(level) => Err(SyncError::AliasInPath {
            path: level
                .split('/')
                .fold(version_dir.to_path_buf(), |path, part| path.join(part)),
        }
        .into()),
        None => Ok(()),
    }
}

fn staged_for<'s>(
    staged: &'s StagedSet,
    staging: &StagingDir,
    key: &PathKey,
) -> Result<&'s StagedFile> {
    staged.files.get(key).ok_or_else(|| {
        petalfall_base::Error::Io {
            path: staging.blob_path(key),
            source: std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "计划要放入的文件不在暂存区里",
            ),
        }
        .into()
    })
}

fn step(
    target: String,
    before: Option<FileMark>,
    after: Option<FileMark>,
    stash: Option<String>,
    staged: Option<String>,
) -> JournalStep {
    JournalStep {
        target,
        before,
        after,
        stash,
        staged,
        extra: Default::default(),
    }
}

/// 一份备份在排日志时的样子：备份 id、按顺序分配的 blob 序号与换下来的文件。
struct BackupDraft {
    id: String,
    class: BackupClass,
    next_blob: usize,
    files: Vec<BackupFile>,
}

impl BackupDraft {
    fn new(update_id: &str, class: BackupClass) -> Self {
        let suffix = match class {
            BackupClass::Pack => "pack",
            BackupClass::Player => "player",
        };
        Self {
            id: format!("{update_id}-{suffix}"),
            class,
            next_blob: 0,
            files: Vec::new(),
        }
    }

    /// 下一个 blob，相对备份目录（`blobs/<n>.bak`）。改名存放、不以 .jar 结尾，加载器与资源包扫描读不到。
    fn reserve(&mut self) -> String {
        let blob = format!("{BLOBS_DIR}/{}.bak", self.next_blob);
        self.next_blob += 1;
        blob
    }

    /// 应用日志里 stash 的写法，相对 `.petalfall`。
    fn stash_path(&self, blob: &str) -> String {
        format!("{SYNC_BACKUPS_DIR}/{}/{blob}", self.id)
    }

    /// 为这个计划条目此刻在盘上的文件分配位置并记进这份备份，返回日志里的 stash。
    fn stash(&mut self, item: &PlanItem, mark: FileMark) -> String {
        let blob = self.reserve();
        let stash = self.stash_path(&blob);
        self.files.push(BackupFile {
            path: item.path.clone(),
            blob,
            mark,
            disabled: item.as_disabled,
            extra: Default::default(),
        });
        stash
    }
}

/// 放进实例的文件落地后在账本里记的值，取自暂存区那一份。
struct Landed {
    written: Checksum,
    size: u64,
    sha1: Option<String>,
    mtime_ms: Option<i64>,
}

impl Landed {
    async fn of(staged: &StagedFile) -> Result<Self> {
        let meta = tokio::fs::metadata(&staged.blob).await.map_err(|source| {
            petalfall_base::Error::Io {
                path: staged.blob.clone(),
                source,
            }
        })?;
        Ok(Self {
            written: staged.written.clone(),
            size: staged.mark.size,
            sha1: staged.sha1.clone(),
            mtime_ms: mtime_ms(&meta),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    use petalfall_modpack::{PackFormat, PackLoader, PackLoaderKind, SourceFormat};
    use petalfall_modplatform::Platform;

    use crate::error::CoreError;
    use crate::game_lang::{read_filled_lines, record_filled_lines};
    use crate::modpack::read_instance_modpack;
    use crate::pack_sync::hash::{ChecksumAlgo, checksum_bytes, checksum_file, mark_bytes};
    use crate::pack_sync::model::{Binding, LineChange, PackFile, VersionRef};
    use crate::pack_sync::policy::policy_for;
    use crate::pack_sync::store::{
        Established, FileOrigin, HashSource, HistoryKind, LedgerFile, PackRecord, Provenance,
        SYNC_STAGING_DIR, SYNC_STATE_FORMAT, list_backups, load_history, load_journal, load_state,
        meta_dir,
    };

    const NOW: u64 = 1_767_229_200_000;
    /// 暂存文件的修改时刻：落地后账本里应记着它。
    const STAGED_MTIME_MS: u64 = 1_767_225_600_123;
    const OLD_JSON: &[u8] = b"{\"id\":\"Pack\",\"loader\":\"0.15.11\"}";
    const NEW_JSON: &[u8] = b"{\"id\":\"Pack\",\"loader\":\"0.16.10\"}";

    fn version(id: &str, number: &str) -> VersionRef {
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

    fn algo_of(origin: FileOrigin) -> ChecksumAlgo {
        match origin {
            FileOrigin::Remote => ChecksumAlgo::Sha1,
            FileOrigin::Override => ChecksumAlgo::Crc32,
        }
    }

    /// 账本里的一条：整合包写下的就是 `bytes`。
    fn ledger_file(path: &str, bytes: &[u8], origin: FileOrigin) -> LedgerFile {
        let checksum = checksum_bytes(bytes, algo_of(origin));
        LedgerFile {
            path: path.into(),
            origin: Lenient::Known(origin),
            policy: Lenient::Known(policy_for(path)),
            pack: checksum.clone(),
            pack_size: bytes.len() as u64,
            written: checksum,
            size: bytes.len() as u64,
            mtime_ms: Some(1_700_000_000_000),
            sha512: None,
            sha1: None,
            provenance: Lenient::Known(Provenance::Unknown),
            project_id: None,
            version_id: None,
            from_version: Some("v1".into()),
            kept_away: false,
            extra: Default::default(),
        }
    }

    fn sync_state(files: Vec<LedgerFile>, version: VersionRef, loader: &str) -> SyncState {
        SyncState {
            format: SYNC_STATE_FORMAT,
            established: Lenient::Known(Established::Import),
            established_at: 1_767_225_600_000,
            pack: PackRecord {
                platform: Some(Platform::Modrinth),
                project_id: Some("Sakura01".into()),
                version: Some(version),
                sha512: Some("ab".repeat(64)),
                size: Some(4096),
                hash_source: Lenient::Known(HashSource::Computed),
                minecraft: "1.21.1".into(),
                loader: fabric(loader),
                extra: Default::default(),
            },
            files,
            extra: Default::default(),
        }
    }

    fn history() -> HistoryEntry {
        HistoryEntry {
            id: "h1".into(),
            at: NOW,
            kind: Lenient::Known(HistoryKind::Update),
            from: Some(version("v1", "1.0.0")),
            to: version("v2", "2.0.0"),
            minecraft_from: Some("1.21.1".into()),
            minecraft_to: Some("1.21.1".into()),
            loader_from: fabric("0.15.11"),
            loader_to: fabric("0.16.10"),
            added: Vec::new(),
            updated: Vec::new(),
            removed: Vec::new(),
            bundled_changed: Vec::new(),
            scripts_changed: 0,
            player_backed_up: vec!["config/player.json".into()],
            soft_kept: Vec::new(),
            not_placed: Vec::new(),
            unlinked: Vec::new(),
            disabled_maybe_reenabled: Vec::new(),
            backup_ids: Vec::new(),
            update_notes: None,
            extra: Default::default(),
        }
    }

    fn modpack_before() -> InstanceModpack {
        InstanceModpack {
            schema: 1,
            format: PackFormat::Modrinth,
            platform: Some(Platform::Modrinth),
            project_id: Some("Sakura01".into()),
            version_id: Some("v1".into()),
            name: "樱花整合包".into(),
            version: Some("1.0.0".into()),
            minecraft: "1.21.1".into(),
            loader: fabric("0.15.11"),
            remote_files: 2,
            override_files: 3,
            installed_at: 1_767_225_600,
            recommended_ram_mb: Some(6144),
            source_format: None,
        }
    }

    fn desired() -> DesiredState {
        DesiredState {
            binding: Some(Binding {
                platform: Platform::Modrinth,
                project_id: "Sakura01".into(),
            }),
            signed: None,
            version: version("v2", "2.0.0"),
            pack: PackFile {
                url: "https://cdn.modrinth.com/data/Sakura01/versions/v2/pack.mrpack".into(),
                file_name: "pack.mrpack".into(),
                sha1: None,
                sha512: Some("abcdef12".repeat(16)),
                size: 4096,
                send_cdn_credential: false,
            },
            name: "樱花整合包（新名）".into(),
            minecraft: "1.21.4".into(),
            loader: fabric("0.16.10"),
            recommended_ram_mb: None,
            source_format: None,
            files: Vec::new(),
            remote_files: 5,
            override_files: 7,
        }
    }

    struct Fixture {
        _temp: tempfile::TempDir,
        version_dir: PathBuf,
        staging: StagingDir,
        items: Vec<PlanItem>,
        staged: StagedSet,
        loader: Option<LoaderPrep>,
        ledger_before: Vec<LedgerFile>,
        ledger_after: Vec<LedgerFile>,
    }

    impl Fixture {
        async fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let version_dir = temp.path().join("versions").join("Pack");
            std::fs::create_dir_all(&version_dir).unwrap();
            write_instance_modpack(&version_dir, &modpack_before())
                .await
                .unwrap();
            let staging = StagingDir::for_target(&version_dir, &desired());
            Self {
                _temp: temp,
                version_dir,
                staging,
                items: Vec::new(),
                staged: StagedSet::default(),
                loader: None,
                ledger_before: Vec::new(),
                ledger_after: Vec::new(),
            }
        }

        fn disk(&self, relative: &str) -> PathBuf {
            SafeRelativePath::new(relative)
                .unwrap()
                .resolve_under(&self.version_dir)
        }

        fn put(&self, relative: &str, bytes: &[u8]) {
            let path = self.disk(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }

        fn read(&self, relative: &str) -> Option<Vec<u8>> {
            std::fs::read(self.disk(relative)).ok()
        }

        fn read_meta(&self, relative: &str) -> Option<Vec<u8>> {
            std::fs::read(
                SafeRelativePath::new(relative)
                    .unwrap()
                    .resolve_under(&meta_dir(&self.version_dir)),
            )
            .ok()
        }

        /// 把 `bytes` 放进暂存区作为 `path` 的新版本，修改时刻定在 STAGED_MTIME_MS。
        fn stage(&mut self, path: &str, bytes: &[u8], origin: FileOrigin) {
            let key = PathKey::of(path);
            let blob = self.staging.blob_path(&key);
            std::fs::create_dir_all(blob.parent().unwrap()).unwrap();
            std::fs::write(&blob, bytes).unwrap();
            set_mtime(&blob);
            let sha1 = (origin == FileOrigin::Remote).then(|| mark_bytes(bytes).sha1);
            self.staged.files.insert(
                key,
                StagedFile {
                    blob,
                    mark: mark_bytes(bytes),
                    written: checksum_bytes(bytes, algo_of(origin)),
                    sha1,
                },
            );
        }

        fn item(&mut self, path: &str, action: Action, as_disabled: bool) {
            self.items.push(PlanItem {
                key: PathKey::of(path),
                path: path.into(),
                action,
                policy: policy_for(path),
                origin: FileOrigin::Override,
                provenance: Provenance::Unknown,
                project_id: None,
                title: None,
                as_disabled,
                expect: None,
                size: 0,
                notes: Vec::new(),
            });
        }

        /// 新版本的实例版本 JSON 放进暂存区，并换上盘上的旧版本 JSON。
        fn stage_loader(&mut self) {
            self.put("Pack.json", OLD_JSON);
            let staged = self.staging.root.join("instance.json");
            std::fs::create_dir_all(&self.staging.root).unwrap();
            std::fs::write(&staged, NEW_JSON).unwrap();
            self.loader = Some(LoaderPrep {
                natural_versions: vec!["1.21.4".into(), "fabric-loader-0.16.10-1.21.4".into()],
                staged_instance_json: staged,
                mark: mark_bytes(NEW_JSON),
                missing_assets: 0,
            });
        }

        fn plan(&self) -> Plan {
            let mut items = self.items.clone();
            items.sort_by(|a, b| a.key.cmp(&b.key));
            Plan {
                from: Some(version("v1", "1.0.0")),
                target: version("v2", "2.0.0"),
                target_key: desired().key(),
                line_change: LineChange::LoaderVersion {
                    from: "0.15.11".into(),
                    to: "0.16.10".into(),
                },
                items,
                unchanged: 0,
                tracked_before: self.ledger_before.len(),
                download_bytes: 0,
                ledger_after: sync_state(
                    self.ledger_after.clone(),
                    version("v2", "2.0.0"),
                    "0.16.10",
                ),
                backfill: None,
            }
        }

        fn ledger_before(&self) -> SyncState {
            sync_state(
                self.ledger_before.clone(),
                version("v1", "1.0.0"),
                "0.15.11",
            )
        }

        async fn build(&self) -> Result<(ApplyJournal, Vec<BackupRecord>)> {
            let plan = self.plan();
            let ledger_before = self.ledger_before();
            build_journal(
                &self.version_dir,
                "Pack",
                JournalInputs {
                    update_id: "u1",
                    task_id: "t1",
                    kind: JournalKind::Update,
                    plan: &plan,
                    staged: &self.staged,
                    staged_pack: None,
                    staging: &self.staging,
                    loader: self.loader.as_ref(),
                    ledger_before: Some(&ledger_before),
                    modpack_before: Some(&modpack_before()),
                    desired: &desired(),
                    history: history(),
                    now: NOW,
                },
            )
            .await
        }

        fn staged_relative(&self, path: &str) -> String {
            self.staging
                .meta_relative(&self.staging.blob_path(&PathKey::of(path)))
        }

        /// 一次典型的更新：删一个、整合包换新两个（其中一个停用着）、玩家改过的配置进玩家备份后换回、加一个脚本、
        /// 换加载器；另有账本里不动的、账本外的各一个文件。
        async fn typical() -> Self {
            let mut fx = Self::new().await;
            fx.put("mods/old.jar", b"old mod");
            fx.put("mods/keep.jar", b"keep");
            fx.put("mods/a.jar.disabled", b"a 1");
            fx.put("config/player.json", b"player edit");
            fx.put("config/yosbr/options.txt", b"lang:en_us\n");
            fx.put("mods/mine.jar", b"mine");

            let keep = ledger_file("mods/keep.jar", b"keep", FileOrigin::Remote);
            fx.ledger_before = vec![
                ledger_file("mods/old.jar", b"old mod", FileOrigin::Remote),
                keep.clone(),
                ledger_file("mods/a.jar", b"a 1", FileOrigin::Remote),
                ledger_file("config/player.json", b"pack config 1", FileOrigin::Override),
                ledger_file(
                    "config/yosbr/options.txt",
                    b"lang:en_us\n",
                    FileOrigin::Override,
                ),
            ];
            // 计划给出的落地后账本：放进来的那几条的 written、大小、修改时刻还是旧的，等应用补齐。
            let mut after_a = fx.ledger_before[2].clone();
            after_a.pack = checksum_bytes(b"a 2", ChecksumAlgo::Sha1);
            let mut after_new = ledger_file("kubejs/new.js", b"", FileOrigin::Override);
            after_new.mtime_ms = None;
            fx.ledger_after = vec![
                keep,
                after_a,
                fx.ledger_before[3].clone(),
                fx.ledger_before[4].clone(),
                after_new,
            ];

            fx.stage("mods/a.jar", b"a 2", FileOrigin::Remote);
            fx.stage("config/player.json", b"pack config 2", FileOrigin::Override);
            fx.stage(
                "config/yosbr/options.txt",
                b"new defaults\n",
                FileOrigin::Override,
            );
            fx.stage("kubejs/new.js", b"new script", FileOrigin::Override);
            fx.stage_loader();

            fx.item("mods/old.jar", Action::Remove, false);
            fx.item(
                "mods/a.jar",
                Action::Replace {
                    stash: StashClass::Pack,
                },
                true,
            );
            fx.item(
                "config/player.json",
                Action::Replace {
                    stash: StashClass::Player,
                },
                false,
            );
            fx.item(
                "config/yosbr/options.txt",
                Action::Replace {
                    stash: StashClass::Pack,
                },
                false,
            );
            fx.item("kubejs/new.js", Action::Add, false);
            fx.item("mods/keep.jar", Action::Keep, false);
            save_state(&fx.version_dir, &fx.ledger_before())
                .await
                .unwrap();
            fx
        }
    }

    fn set_mtime(path: &Path) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_millis(STAGED_MTIME_MS))
            .unwrap();
    }

    fn expected_step(
        target: &str,
        before: Option<&[u8]>,
        after: Option<&[u8]>,
        stash: Option<&str>,
        staged: Option<String>,
    ) -> JournalStep {
        step(
            target.into(),
            before.map(mark_bytes),
            after.map(mark_bytes),
            stash.map(str::to_owned),
            staged,
        )
    }

    fn backup_file(path: &str, blob: &str, bytes: &[u8], disabled: bool) -> BackupFile {
        BackupFile {
            path: path.into(),
            blob: blob.into(),
            mark: mark_bytes(bytes),
            disabled,
            extra: Default::default(),
        }
    }

    #[test]
    fn modpack_after_rewrites_only_the_version_fields() {
        let after = modpack_after(&modpack_before(), &desired());
        assert_eq!(
            after,
            InstanceModpack {
                version_id: Some("v2".into()),
                version: Some("2.0.0".into()),
                minecraft: "1.21.4".into(),
                loader: fabric("0.16.10"),
                remote_files: 5,
                override_files: 7,
                recommended_ram_mb: None,
                ..modpack_before()
            }
        );
        // 整合包名、来源与导入时刻都还是原来的。
        assert_eq!(after.name, "樱花整合包");
        assert_eq!(after.installed_at, 1_767_225_600);
        assert_eq!(after.project_id.as_deref(), Some("Sakura01"));
    }

    /// 包本身的格式照新版本写：导入时认出 CurseForge 来源的 MCBBS 包，新版本换成普通 CurseForge 格式发布后
    /// 不再记 MCBBS；新版本仍是 MCBBS 包时照记。
    #[test]
    fn modpack_after_takes_the_source_format_of_the_new_version() {
        let mcbbs = InstanceModpack {
            format: PackFormat::CurseForge,
            platform: Some(Platform::CurseForge),
            source_format: Some(SourceFormat::Mcbbs),
            ..modpack_before()
        };

        let plain = modpack_after(&mcbbs, &desired());
        assert_eq!(plain.source_format, None);
        assert_eq!(plain.format, PackFormat::CurseForge);

        let still_mcbbs = DesiredState {
            source_format: Some(SourceFormat::Mcbbs),
            ..desired()
        };
        assert_eq!(
            modpack_after(&mcbbs, &still_mcbbs).source_format,
            Some(SourceFormat::Mcbbs)
        );
    }

    #[tokio::test]
    async fn the_journal_removes_first_then_replaces_then_adds_and_swaps_the_version_json_last() {
        let fx = Fixture::typical().await;
        let (journal, records) = fx.build().await.unwrap();

        assert_eq!(
            journal.steps,
            vec![
                expected_step(
                    "mods/old.jar",
                    Some(b"old mod"),
                    None,
                    Some("sync-backups/u1-pack/blobs/0.bak"),
                    None,
                ),
                expected_step(
                    "config/player.json",
                    Some(b"player edit"),
                    Some(b"pack config 2"),
                    Some("sync-backups/u1-player/blobs/0.bak"),
                    Some(fx.staged_relative("config/player.json")),
                ),
                expected_step(
                    "config/yosbr/options.txt",
                    Some(b"lang:en_us\n"),
                    Some(b"new defaults\n"),
                    Some("sync-backups/u1-pack/blobs/1.bak"),
                    Some(fx.staged_relative("config/yosbr/options.txt")),
                ),
                expected_step(
                    "mods/a.jar.disabled",
                    Some(b"a 1"),
                    Some(b"a 2"),
                    Some("sync-backups/u1-pack/blobs/2.bak"),
                    Some(fx.staged_relative("mods/a.jar")),
                ),
                expected_step(
                    "kubejs/new.js",
                    None,
                    Some(b"new script"),
                    None,
                    Some(fx.staged_relative("kubejs/new.js")),
                ),
                expected_step(
                    INSTANCE_JSON_TARGET,
                    Some(OLD_JSON),
                    Some(NEW_JSON),
                    Some("sync-backups/u1-pack/blobs/3.bak"),
                    Some(format!("{SYNC_STAGING_DIR}/v2-abcdef12/instance.json")),
                ),
            ]
        );

        assert_eq!(
            records,
            vec![
                BackupRecord {
                    format: SYNC_BACKUP_FORMAT,
                    backup_id: "u1-pack".into(),
                    update_id: "u1".into(),
                    class: Lenient::Known(BackupClass::Pack),
                    origin: Lenient::Known(BackupOrigin::Update),
                    created_at: NOW,
                    version: Some(version("v1", "1.0.0")),
                    replaced_by: Some("v2".into()),
                    files: vec![
                        backup_file("mods/old.jar", "blobs/0.bak", b"old mod", false),
                        backup_file(
                            "config/yosbr/options.txt",
                            "blobs/1.bak",
                            b"lang:en_us\n",
                            false
                        ),
                        backup_file("mods/a.jar", "blobs/2.bak", b"a 1", true),
                    ],
                    added: vec!["kubejs/new.js".into()],
                    ledger_before: Some(fx.ledger_before()),
                    modpack_before: Some(modpack_before()),
                    instance_json_blob: Some("blobs/3.bak".into()),
                    filled_lines_before: BTreeMap::new(),
                    extra: Default::default(),
                },
                BackupRecord {
                    format: SYNC_BACKUP_FORMAT,
                    backup_id: "u1-player".into(),
                    update_id: "u1".into(),
                    class: Lenient::Known(BackupClass::Player),
                    origin: Lenient::Known(BackupOrigin::Update),
                    created_at: NOW,
                    version: Some(version("v1", "1.0.0")),
                    replaced_by: Some("v2".into()),
                    files: vec![backup_file(
                        "config/player.json",
                        "blobs/0.bak",
                        b"player edit",
                        false
                    )],
                    added: Vec::new(),
                    ledger_before: None,
                    modpack_before: None,
                    instance_json_blob: None,
                    filled_lines_before: BTreeMap::new(),
                    extra: Default::default(),
                },
            ]
        );

        assert_eq!(journal.format, SYNC_JOURNAL_FORMAT);
        assert_eq!(
            (journal.update_id.as_str(), journal.task_id.as_str()),
            ("u1", "t1")
        );
        assert_eq!(journal.kind, Lenient::Known(JournalKind::Update));
        assert_eq!(journal.created_at, NOW);
        assert_eq!(journal.from_version, Some(version("v1", "1.0.0")));
        assert_eq!(journal.to_version, version("v2", "2.0.0"));
        assert_eq!(journal.ledger_before, Some(fx.ledger_before()));
        assert_eq!(journal.modpack_before, modpack_before());
        assert_eq!(
            journal.modpack_after,
            modpack_after(&modpack_before(), &desired())
        );
        assert_eq!(journal.backup_ids, vec!["u1-pack", "u1-player"]);
        assert_eq!(journal.history.backup_ids, journal.backup_ids);
        assert_eq!(
            journal.history,
            HistoryEntry {
                backup_ids: journal.backup_ids.clone(),
                ..history()
            }
        );
        assert_eq!(
            journal.refreshed_mod_defaults,
            vec!["config/yosbr/options.txt"]
        );

        // 放进来的四份按暂存区那一份补齐，其余照计划原样。
        let index = journal.ledger_after.index();
        for (path, bytes, origin) in [
            ("mods/a.jar", &b"a 2"[..], FileOrigin::Remote),
            ("config/player.json", b"pack config 2", FileOrigin::Override),
            (
                "config/yosbr/options.txt",
                b"new defaults\n",
                FileOrigin::Override,
            ),
            ("kubejs/new.js", b"new script", FileOrigin::Override),
        ] {
            let file = index[&PathKey::of(path)];
            assert_eq!(
                file.written,
                checksum_bytes(bytes, algo_of(origin)),
                "{path}"
            );
            assert_eq!(file.size, bytes.len() as u64, "{path}");
            assert_eq!(file.mtime_ms, Some(STAGED_MTIME_MS as i64), "{path}");
            let sha1 = (origin == FileOrigin::Remote).then(|| mark_bytes(bytes).sha1);
            assert_eq!(file.sha1, sha1, "{path}");
        }
        assert_eq!(
            *index[&PathKey::of("mods/keep.jar")],
            ledger_file("mods/keep.jar", b"keep", FileOrigin::Remote)
        );
        assert_eq!(journal.ledger_after.pack, fx.plan().ledger_after.pack);

        // 排日志不动盘。
        assert_eq!(fx.read("mods/old.jar").as_deref(), Some(&b"old mod"[..]));
        assert!(!meta_dir(&fx.version_dir).join("sync-backups").exists());
    }

    #[tokio::test]
    async fn applying_lands_every_step_and_leaves_ledger_and_disk_in_agreement() {
        let fx = Fixture::typical().await;
        record_filled_lines(
            &fx.version_dir,
            &[
                ("config/yosbr/options.txt", vec!["lang:zh_cn".into()]),
                (
                    "config/defaultoptions/options.txt",
                    vec!["lang:zh_cn".into()],
                ),
            ],
        )
        .await
        .unwrap();
        let (journal, records) = fx.build().await.unwrap();

        let outcome = run_journal(&fx.version_dir, "Pack", journal.clone(), records.clone())
            .await
            .unwrap();
        assert_eq!(
            outcome,
            SyncOutcome {
                version: version("v2", "2.0.0"),
                history_id: "h1".into(),
                loader_changed: true,
                backup_ids: vec!["u1-pack".into(), "u1-player".into()],
                unlinked: Vec::new(),
                missing_assets: 0,
            }
        );

        // 实例里：删的不在了，换的与加的是新内容，停用的照停用名落地。
        assert_eq!(fx.read("mods/old.jar"), None);
        assert_eq!(fx.read("mods/a.jar"), None);
        assert_eq!(fx.read("mods/a.jar.disabled").as_deref(), Some(&b"a 2"[..]));
        assert_eq!(
            fx.read("config/player.json").as_deref(),
            Some(&b"pack config 2"[..])
        );
        assert_eq!(
            fx.read("config/yosbr/options.txt").as_deref(),
            Some(&b"new defaults\n"[..])
        );
        assert_eq!(
            fx.read("kubejs/new.js").as_deref(),
            Some(&b"new script"[..])
        );
        assert_eq!(fx.read("Pack.json").as_deref(), Some(NEW_JSON));
        // 账本里不动的与账本外的一个字节没变。
        assert_eq!(fx.read("mods/keep.jar").as_deref(), Some(&b"keep"[..]));
        assert_eq!(fx.read("mods/mine.jar").as_deref(), Some(&b"mine"[..]));

        // 换下来的旧文件按记录进了两份备份。
        for (blob, bytes) in [
            ("sync-backups/u1-pack/blobs/0.bak", &b"old mod"[..]),
            ("sync-backups/u1-pack/blobs/1.bak", b"lang:en_us\n"),
            ("sync-backups/u1-pack/blobs/2.bak", b"a 1"),
            ("sync-backups/u1-pack/blobs/3.bak", OLD_JSON),
            ("sync-backups/u1-player/blobs/0.bak", b"player edit"),
        ] {
            assert_eq!(fx.read_meta(blob).as_deref(), Some(bytes), "{blob}");
        }
        assert_eq!(list_backups(&fx.version_dir).await.unwrap(), records);
        // 暂存区里的那几份已经改名进了实例。
        assert!(!fx.staging.blob_path(&PathKey::of("mods/a.jar")).exists());

        // 账本、modpack.json、更新记录照日志写下，日志删掉。
        assert_eq!(
            load_state(&fx.version_dir).await.unwrap(),
            Some(journal.ledger_after.clone())
        );
        assert_eq!(
            read_instance_modpack(&fx.version_dir).await.unwrap(),
            Some(journal.modpack_after.clone())
        );
        assert_eq!(
            load_history(&fx.version_dir).await.unwrap().entries,
            vec![journal.history.clone()]
        );
        assert_eq!(load_journal(&fx.version_dir).await.unwrap(), None);

        // 账本与盘一致：放进来的每一份按账本的算法重算都对得上，大小与修改时刻也是盘上的。
        for file in &journal.ledger_after.files {
            if file.path == "mods/keep.jar" {
                continue;
            }
            let disabled = file.path == "mods/a.jar";
            let landed = fx.disk(&if disabled {
                format!("{}.disabled", file.path)
            } else {
                file.path.clone()
            });
            let algo = file.written.algo().unwrap();
            assert_eq!(
                checksum_file(&landed, algo).await.unwrap(),
                file.written,
                "{}",
                file.path
            );
            let meta = std::fs::metadata(&landed).unwrap();
            assert_eq!(meta.len(), file.size, "{}", file.path);
            assert_eq!(mtime_ms(&meta), file.mtime_ms, "{}", file.path);
        }

        // 换掉的那份模组默认设置的补行记录去掉了，没换的那份还在。
        let filled = read_filled_lines(&fx.version_dir).await.unwrap();
        assert_eq!(
            filled.files.keys().collect::<Vec<_>>(),
            vec!["config/defaultoptions/options.txt"]
        );
    }

    #[tokio::test]
    async fn an_update_that_only_adds_still_keeps_a_pack_backup_and_no_player_backup() {
        let mut fx = Fixture::new().await;
        fx.stage("kubejs/new.js", b"new script", FileOrigin::Override);
        fx.item("kubejs/new.js", Action::Add, false);
        // 计划之后已经不在的文件不排这一步，也不进备份。
        fx.item("mods/gone.jar", Action::Remove, false);
        fx.ledger_after = vec![ledger_file("kubejs/new.js", b"", FileOrigin::Override)];

        let (journal, records) = fx.build().await.unwrap();
        assert_eq!(
            journal.steps,
            vec![expected_step(
                "kubejs/new.js",
                None,
                Some(b"new script"),
                None,
                Some(fx.staged_relative("kubejs/new.js")),
            )]
        );
        assert_eq!(records.len(), 1);
        let pack = &records[0];
        assert_eq!(pack.backup_id, "u1-pack");
        assert!(pack.files.is_empty());
        assert_eq!(pack.added, vec!["kubejs/new.js"]);
        assert_eq!(pack.instance_json_blob, None);
        assert_eq!(pack.modpack_before, Some(modpack_before()));
        assert_eq!(journal.backup_ids, vec!["u1-pack"]);
        assert!(journal.refreshed_mod_defaults.is_empty());

        let outcome = run_journal(&fx.version_dir, "Pack", journal, records)
            .await
            .unwrap();
        assert!(!outcome.loader_changed);
        assert_eq!(
            fx.read("kubejs/new.js").as_deref(),
            Some(&b"new script"[..])
        );
    }

    /// 停用着落地的新文件，added 记的是账本写法：回到上一版按账本找这一条，找不到就不会移走它。
    #[tokio::test]
    async fn a_new_file_landing_disabled_is_recorded_as_added_under_its_ledger_path() {
        let mut fx = Fixture::new().await;
        fx.stage("mods/new.jar", b"new mod", FileOrigin::Remote);
        fx.item("mods/new.jar", Action::Add, true);
        fx.ledger_after = vec![ledger_file("mods/new.jar", b"", FileOrigin::Remote)];

        let (journal, records) = fx.build().await.unwrap();
        assert_eq!(journal.steps[0].target, "mods/new.jar.disabled");
        assert_eq!(records[0].added, vec!["mods/new.jar"]);

        run_journal(&fx.version_dir, "Pack", journal, records)
            .await
            .unwrap();
        assert_eq!(
            fx.read("mods/new.jar.disabled").as_deref(),
            Some(&b"new mod"[..])
        );
        assert_eq!(fx.read("mods/new.jar"), None);
    }

    #[tokio::test]
    async fn a_file_that_appeared_where_a_new_one_lands_goes_to_the_player_backup() {
        let mut fx = Fixture::new().await;
        fx.stage("config/new.json", b"pack", FileOrigin::Override);
        fx.item("config/new.json", Action::Add, false);
        fx.ledger_after = vec![ledger_file("config/new.json", b"", FileOrigin::Override)];
        // 计划时这里还没有文件，排日志时有了。
        fx.put("config/new.json", b"appeared");

        let (journal, records) = fx.build().await.unwrap();
        assert_eq!(
            journal.steps,
            vec![expected_step(
                "config/new.json",
                Some(b"appeared"),
                Some(b"pack"),
                Some("sync-backups/u1-player/blobs/0.bak"),
                Some(fx.staged_relative("config/new.json")),
            )]
        );
        assert!(records[0].added.is_empty());
        assert_eq!(
            records[1].files,
            vec![backup_file(
                "config/new.json",
                "blobs/0.bak",
                b"appeared",
                false
            )]
        );

        run_journal(&fx.version_dir, "Pack", journal, records)
            .await
            .unwrap();
        assert_eq!(fx.read("config/new.json").as_deref(), Some(&b"pack"[..]));
        assert_eq!(
            fx.read_meta("sync-backups/u1-player/blobs/0.bak")
                .as_deref(),
            Some(&b"appeared"[..])
        );
    }

    #[tokio::test]
    async fn a_planned_file_missing_from_staging_fails_before_anything_is_written() {
        let mut fx = Fixture::new().await;
        fx.item("kubejs/new.js", Action::Add, false);
        let err = fx.build().await.unwrap_err();
        assert!(matches!(
            err,
            CoreError::Base(petalfall_base::Error::Io { ref path, .. })
                if *path == fx.staging.blob_path(&PathKey::of("kubejs/new.js"))
        ));
        assert!(!meta_dir(&fx.version_dir).join("sync-backups").exists());
    }

    /// 别的进程独占着打开的文件改不了名：应用中途某一步失败的真实样子（游戏或杀毒软件开着文件）。
    #[cfg(windows)]
    fn hold_exclusively(path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .unwrap()
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_failure_at_any_step_leaves_the_journal_and_touches_nothing_outside_the_ledger() {
        use crate::pack_sync::steps::{StepState, step_state};
        use crate::pack_sync::store::SYNC_STATE_FILE;

        let step_count = Fixture::typical()
            .await
            .build()
            .await
            .unwrap()
            .0
            .steps
            .len();
        for k in 0..step_count {
            let fx = Fixture::typical().await;
            let state_before = fx.read_meta(SYNC_STATE_FILE).unwrap();
            let modpack_before = fx.read_meta("modpack.json").unwrap();
            let (journal, records) = fx.build().await.unwrap();
            let cx = StepContext {
                version_dir: &fx.version_dir,
                instance_name: "Pack",
            };
            // 第 k 步先要改名的那个文件：有旧文件的是目标，只放新文件的是暂存那份。
            let failing = &journal.steps[k];
            let held = match &failing.before {
                Some(_) => cx.target_path(failing),
                None => cx.meta_path(failing.staged.as_deref().unwrap()),
            };
            let lock = hold_exclusively(&held);
            let err = run_journal(&fx.version_dir, "Pack", journal.clone(), records)
                .await
                .unwrap_err();
            drop(lock);
            assert!(
                matches!(err, CoreError::Base(petalfall_base::Error::Io { .. })),
                "step {k}: {err:?}"
            );

            assert_eq!(
                load_journal(&fx.version_dir).await.unwrap(),
                Some(journal.clone()),
                "step {k}"
            );
            assert_eq!(
                fx.read_meta(SYNC_STATE_FILE),
                Some(state_before),
                "step {k}"
            );
            assert_eq!(
                fx.read_meta("modpack.json"),
                Some(modpack_before),
                "step {k}"
            );
            assert!(
                load_history(&fx.version_dir)
                    .await
                    .unwrap()
                    .entries
                    .is_empty(),
                "step {k}"
            );
            assert_eq!(
                fx.read("mods/mine.jar").as_deref(),
                Some(&b"mine"[..]),
                "step {k}"
            );
            assert_eq!(
                fx.read("mods/keep.jar").as_deref(),
                Some(&b"keep"[..]),
                "step {k}"
            );
            for (i, step) in journal.steps.iter().enumerate() {
                let expected = if i < k {
                    StepState::Done
                } else {
                    StepState::NotStarted
                };
                assert_eq!(
                    step_state(&cx, step).await.unwrap(),
                    expected,
                    "failed at {k}, step {i}"
                );
            }
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_junction_on_any_target_path_stops_before_anything_is_written() {
        let fx = Fixture::typical().await;
        let (journal, records) = fx.build().await.unwrap();
        let elsewhere = fx._temp.path().join("shared-scripts");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(fx.version_dir.join("kubejs"))
            .arg(&elsewhere)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");

        let err = run_journal(&fx.version_dir, "Pack", journal, records)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::PackSync(SyncError::AliasInPath { ref path })
                if *path == fx.version_dir.join("kubejs")
        ));
        assert_eq!(load_journal(&fx.version_dir).await.unwrap(), None);
        assert!(!meta_dir(&fx.version_dir).join("sync-backups").exists());
        assert_eq!(fx.read("mods/old.jar").as_deref(), Some(&b"old mod"[..]));
        assert_eq!(fx.read("mods/a.jar.disabled").as_deref(), Some(&b"a 1"[..]));
        assert_eq!(fx.read("Pack.json").as_deref(), Some(OLD_JSON));
        assert!(fx.staging.blob_path(&PathKey::of("kubejs/new.js")).exists());
        assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
    }
}
