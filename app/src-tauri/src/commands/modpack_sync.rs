//! 整合包就地更新：整合包卡要的状态、版本表与更新记录，取更新计划，更新、回到上一版与处理中断的更新三个长任务，
//! 清备份与跟随级别。对齐引擎在 core 的 `pack_sync`；这里只做入参解析、实例占用、任务登记与 DTO 转换。
//!
//! 三个长任务都以「安装」占住实例，连同它继承链上的基底与这次要换上的原版、加载器版本目录：期间启动、改名、删除、
//! 补全与改 Mod 都报 `instance_busy`。更新与回到上一版在应用日志写下之前可以取消，写下之后不再看取消、做完为止；
//! 处理中断的更新从一开始就有日志，全程不看取消。

use std::future::Future;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use petalfall_core::data_format::GuardMode;
use petalfall_core::modpack::strip_minecraft_prefix;
use petalfall_core::pack_sync::model::{
    BackfillReport, ConfirmReason, LineChange, PackBackupInfo, PackLine, PlanCounts, PlanMod,
    RollbackTarget, VersionKey, VersionRef,
};
use petalfall_core::pack_sync::store::{
    self, DelistKind, DelistSignal, Established, HistoryKind, HistoryMod, JournalKind, Lenient,
    PackRecord, PauseReason, Provenance,
};
use petalfall_core::{
    BackupClear, BackupUsage, EventSink, FinishMode, FollowLevel, HistoryEntry, ManagedMod,
    ModpackVersionBrief, OriginLookup, PackLoader, PendingApply, Petalfall, PlanChoices,
    PlannedUpdate, Platform, SyncOutcome, SyncStatus, UpdateRequest, VersionChoice,
};
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, State};

use crate::commands::instances::{InstanceActivity, InstanceLocks};
use crate::commands::pack_gate::{
    active_revocations_and_switches, ensure_apply_allowed, ensure_signed_not_revoked,
    ensure_source_allowed, ensure_target_not_revoked, instance_platform_binding,
};
use crate::commands::tasks::ensure_game_dir;
use crate::commands::CommandError;
use crate::events::CoreEventForwarder;
use crate::facade::Facade;
use crate::revocation::RevocationState;
use crate::tasks::{TaskHandle, TaskRegistry, CANCEL_GRACE};

// ---------------------------------------------------------------- DTO

/// 落盘的取值这一版认不出（更新的版本写的）时对外报的值。
const UNKNOWN: &str = "unknown";

#[derive(Debug, Serialize)]
pub struct PackVersionRefDto {
    pub version_id: String,
    pub version_number: Option<String>,
    pub name: Option<String>,
    pub published_at: Option<String>,
}

impl From<VersionRef> for PackVersionRefDto {
    fn from(version: VersionRef) -> Self {
        Self {
            version_id: version.version_id,
            version_number: version.version_number,
            name: version.name,
            published_at: version.published_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DelistSignalDto {
    /// version | project | unknown
    pub kind: &'static str,
    pub version_id: String,
    pub seen_at: u64,
}

impl From<DelistSignal> for DelistSignalDto {
    fn from(signal: DelistSignal) -> Self {
        Self {
            kind: lenient(&signal.kind, delist_label),
            version_id: signal.version_id,
            seen_at: signal.seen_at,
        }
    }
}

/// 没做完的那次更新或回滚：两端都是带称呼的版本。
#[derive(Debug, Serialize)]
pub struct PendingApplyDto {
    /// update | rollback | unknown
    pub kind: &'static str,
    pub from: Option<PackVersionRefDto>,
    pub to: PackVersionRefDto,
    pub created_at: u64,
}

impl From<PendingApply> for PendingApplyDto {
    fn from(pending: PendingApply) -> Self {
        Self {
            kind: lenient(&pending.kind, journal_label),
            from: pending.from.map(Into::into),
            to: pending.to.into(),
            created_at: pending.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PackBackupDto {
    pub backup_id: String,
    pub version: PackVersionRefDto,
    pub bytes: u64,
    pub created_at: u64,
}

impl From<PackBackupInfo> for PackBackupDto {
    fn from(backup: PackBackupInfo) -> Self {
        Self {
            backup_id: backup.backup_id,
            version: backup.version.into(),
            bytes: backup.bytes,
            created_at: backup.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ModpackBackupUsageDto {
    pub pack: Vec<PackBackupDto>,
    pub player_bytes: u64,
    pub total_bytes: u64,
}

impl From<BackupUsage> for ModpackBackupUsageDto {
    fn from(usage: BackupUsage) -> Self {
        Self {
            pack: usage.pack.into_iter().map(Into::into).collect(),
            player_bytes: usage.player_bytes,
            total_bytes: usage.total_bytes,
        }
    }
}

/// `backup_id` 是整合包旧文件那份备份的 id，原样交回 rollback_modpack。
#[derive(Debug, Serialize)]
pub struct RollbackTargetDto {
    pub backup_id: String,
    pub version: PackVersionRefDto,
}

impl From<RollbackTarget> for RollbackTargetDto {
    fn from(target: RollbackTarget) -> Self {
        Self {
            backup_id: target.pack_backup,
            version: target.version.into(),
        }
    }
}

/// 整合包记录里、落在 mods/ 顶层的 Mod。`path` 与 `file_name` 都是启用态写法（不含 .disabled）。
#[derive(Debug, Serialize)]
pub struct ManagedModDto {
    pub path: String,
    pub file_name: String,
    pub disabled: bool,
    pub modified: bool,
    pub project_id: Option<String>,
}

impl From<ManagedMod> for ManagedModDto {
    fn from(managed: ManagedMod) -> Self {
        Self {
            path: managed.path,
            file_name: managed.file_name,
            disabled: managed.disabled,
            modified: managed.modified,
            project_id: managed.project_id,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ModpackSyncStatusDto {
    /// import | backfill | unknown；还没建账为 `null`。
    pub ledger: Option<&'static str>,
    pub platform: Option<Platform>,
    pub project_id: Option<String>,
    pub current: Option<PackVersionRefDto>,
    pub minecraft: Option<String>,
    pub loader: Option<PackLoader>,
    pub pack_sha512_known: bool,
    /// none | prompt | auto
    pub level: &'static str,
    pub delay_24h: bool,
    /// rollback | downgrade | delisted | team_changed | unknown
    pub paused: Option<&'static str>,
    pub delisted: Option<DelistSignalDto>,
    pub modified_versions: Vec<String>,
    pub pending: Option<PendingApplyDto>,
    pub backups: ModpackBackupUsageDto,
    pub rollback_target: Option<RollbackTargetDto>,
    pub managed_mods: Vec<ManagedModDto>,
}

impl From<SyncStatus> for ModpackSyncStatusDto {
    fn from(status: SyncStatus) -> Self {
        let (platform, project_id) = match status.binding {
            Some(binding) => (Some(binding.platform), Some(binding.project_id)),
            None => (None, None),
        };
        Self {
            ledger: status
                .established
                .as_ref()
                .map(|established| lenient(established, established_label)),
            platform,
            project_id,
            current: status.current.map(Into::into),
            minecraft: status.minecraft,
            loader: status.loader,
            pack_sha512_known: status.pack_sha512_known,
            level: level_label(status.level),
            delay_24h: status.delay_24h,
            paused: status
                .paused
                .as_ref()
                .map(|reason| lenient(reason, pause_label)),
            delisted: status.delisted.map(Into::into),
            modified_versions: status.modified_versions,
            pending: status.pending.map(Into::into),
            backups: status.backups.into(),
            rollback_target: status.rollback_target.map(Into::into),
            managed_mods: status.managed_mods.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ModpackVersionDto {
    pub version: ModpackVersionBrief,
    pub same_line: bool,
    pub current: bool,
    pub newer: bool,
    pub modified_after_publish: bool,
}

impl From<VersionChoice> for ModpackVersionDto {
    fn from(choice: VersionChoice) -> Self {
        Self {
            version: choice.brief,
            same_line: choice.same_line,
            current: choice.current,
            newer: choice.newer,
            modified_after_publish: choice.modified_after_publish,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PlanLineDto {
    pub from: PackLine,
    pub to: PackLine,
    /// same | loader_version | line
    pub change: &'static str,
    /// 当前与目标的加载器版本；没有加载器为 `null`。三种 change 都照填。
    pub loader_from: Option<String>,
    pub loader_to: Option<String>,
}

/// 版本线的变化连同两端的加载器版本。没换线时两端的线相同，取应用后的包记录；加载器版本没变时两端都取它记的版本，
/// 与另两种变化一样去掉 MC 前缀（`1.20.1-47.2.0` 报 `47.2.0`）。
fn plan_line(change: LineChange, after: &PackRecord) -> PlanLineDto {
    let line = PackLine {
        minecraft: after.minecraft.clone(),
        loader: after.loader.as_ref().map(|loader| loader.kind),
    };
    match change {
        LineChange::Same => {
            let loader = after
                .loader
                .as_ref()
                .map(|loader| strip_minecraft_prefix(&loader.version, &after.minecraft).to_owned());
            PlanLineDto {
                from: line.clone(),
                to: line,
                change: "same",
                loader_from: loader.clone(),
                loader_to: loader,
            }
        }
        LineChange::LoaderVersion { from, to } => PlanLineDto {
            from: line.clone(),
            to: line,
            change: "loader_version",
            loader_from: Some(from),
            loader_to: Some(to),
        },
        LineChange::Line {
            from,
            to,
            loader_from,
            loader_to,
        } => PlanLineDto {
            from,
            to,
            change: "line",
            loader_from,
            loader_to,
        },
    }
}

#[derive(Debug, Serialize)]
pub struct BackfillDto {
    pub version: PackVersionRefDto,
    pub unmodified: usize,
    pub modified: Vec<String>,
    pub missing: Vec<String>,
}

impl From<BackfillReport> for BackfillDto {
    fn from(report: BackfillReport) -> Self {
        Self {
            version: report.version.into(),
            unmodified: report.unmodified,
            modified: report.modified,
            missing: report.missing,
        }
    }
}

/// 平铺成 `{ key, kind, ...载荷 }`；`key` 原样交回 update_modpack 的 `confirmed`。
#[derive(Debug, Serialize)]
pub struct ConfirmReasonDto {
    pub key: String,
    #[serde(flatten)]
    pub reason: ConfirmReason,
}

#[derive(Debug, Serialize)]
pub struct ModpackPlanDto {
    pub from: Option<PackVersionRefDto>,
    pub target: PackVersionRefDto,
    pub pack_sha512: String,
    pub pack_bytes: u64,
    pub digest: String,
    pub line: PlanLineDto,
    pub download_bytes: u64,
    pub backfill: Option<BackfillDto>,
    pub counts: PlanCounts,
    pub added: Vec<PlanMod>,
    pub updated: Vec<PlanMod>,
    pub removed: Vec<PlanMod>,
    pub older: Vec<PlanMod>,
    pub bundled_changed: Vec<String>,
    pub scripts_changed: usize,
    pub player_replaced: Vec<String>,
    pub soft_kept: Vec<String>,
    pub not_placed: Vec<String>,
    pub disabled_kept: usize,
    pub disabled_maybe_reenabled: Vec<String>,
    pub extra_mods: usize,
    pub recently_delisted: bool,
    pub reasons: Vec<ConfirmReasonDto>,
}

impl From<PlannedUpdate> for ModpackPlanDto {
    fn from(planned: PlannedUpdate) -> Self {
        let PlannedUpdate {
            plan,
            summary,
            reasons,
            digest,
            pack_bytes,
        } = planned;
        let pack_sha512 = match plan.target_key {
            VersionKey::Platform { pack_sha512, .. } => pack_sha512,
            VersionKey::Signed { .. } => String::new(),
        };
        Self {
            from: plan.from.map(Into::into),
            target: plan.target.into(),
            pack_sha512,
            pack_bytes,
            digest,
            line: plan_line(plan.line_change, &plan.ledger_after.pack),
            download_bytes: plan.download_bytes,
            backfill: plan.backfill.map(Into::into),
            counts: summary.counts,
            added: summary.added,
            updated: summary.updated,
            removed: summary.removed,
            older: summary.older,
            bundled_changed: summary.bundled_changed,
            scripts_changed: summary.scripts_changed,
            player_replaced: summary.player_replaced,
            soft_kept: summary.soft_kept,
            not_placed: summary.not_placed,
            disabled_kept: summary.disabled_kept,
            disabled_maybe_reenabled: summary.disabled_maybe_reenabled,
            extra_mods: summary.extra_mods,
            recently_delisted: summary.recently_delisted,
            reasons: reasons
                .into_iter()
                .map(|reason| ConfirmReasonDto {
                    key: reason.key(),
                    reason,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ModpackSyncOutcomeDto {
    pub instance_id: String,
    /// 实例此刻所在的版本：更新与完成为目标，回滚为上一版，撤回为中断前的版本。
    pub version: PackVersionRefDto,
    pub history_id: String,
    pub loader_changed: bool,
    pub backup_ids: Vec<String>,
    /// 两次核对都对不上、没碰并移出整合包记录的文件。
    pub unlinked: Vec<String>,
    /// 没下完、先放过的资源文件数，启动前会再补；一个都没缺时不带这个键。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_assets: Option<NonZeroUsize>,
}

fn outcome_dto(id: &str, outcome: SyncOutcome) -> ModpackSyncOutcomeDto {
    ModpackSyncOutcomeDto {
        instance_id: id.to_owned(),
        version: outcome.version.into(),
        history_id: outcome.history_id,
        loader_changed: outcome.loader_changed,
        backup_ids: outcome.backup_ids,
        unlinked: outcome.unlinked,
        missing_assets: NonZeroUsize::new(outcome.missing_assets),
    }
}

#[derive(Debug, Serialize)]
pub struct HistoryModDto {
    pub path: String,
    pub project_id: Option<String>,
    pub title: Option<String>,
    /// platform | bundled | unknown
    pub provenance: &'static str,
}

impl From<HistoryMod> for HistoryModDto {
    fn from(entry: HistoryMod) -> Self {
        Self {
            provenance: lenient(&entry.provenance, provenance_label),
            path: entry.path,
            project_id: entry.project_id,
            title: entry.title,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ModpackHistoryEntryDto {
    pub id: String,
    pub at: u64,
    /// update | rollback | finish | revert | unknown
    pub kind: &'static str,
    pub from: Option<PackVersionRefDto>,
    pub to: PackVersionRefDto,
    pub minecraft_from: Option<String>,
    pub minecraft_to: Option<String>,
    pub loader_from: Option<PackLoader>,
    pub loader_to: Option<PackLoader>,
    pub added: Vec<HistoryModDto>,
    pub updated: Vec<HistoryModDto>,
    pub removed: Vec<HistoryModDto>,
    pub bundled_changed: Vec<String>,
    pub scripts_changed: usize,
    pub player_backed_up: Vec<String>,
    pub soft_kept: Vec<String>,
    pub not_placed: Vec<String>,
    pub unlinked: Vec<String>,
    pub disabled_maybe_reenabled: Vec<String>,
    pub backup_ids: Vec<String>,
    /// 服主为这一版写的更新说明（已过滤），只有自托管签名整合包的更新才有。
    pub update_notes: Option<String>,
}

impl From<HistoryEntry> for ModpackHistoryEntryDto {
    fn from(entry: HistoryEntry) -> Self {
        let mods = |list: Vec<HistoryMod>| -> Vec<HistoryModDto> {
            list.into_iter().map(Into::into).collect()
        };
        Self {
            kind: lenient(&entry.kind, history_label),
            id: entry.id,
            at: entry.at,
            from: entry.from.map(Into::into),
            to: entry.to.into(),
            minecraft_from: entry.minecraft_from,
            minecraft_to: entry.minecraft_to,
            loader_from: entry.loader_from,
            loader_to: entry.loader_to,
            added: mods(entry.added),
            updated: mods(entry.updated),
            removed: mods(entry.removed),
            bundled_changed: entry.bundled_changed,
            scripts_changed: entry.scripts_changed,
            player_backed_up: entry.player_backed_up,
            soft_kept: entry.soft_kept,
            not_placed: entry.not_placed,
            unlinked: entry.unlinked,
            disabled_maybe_reenabled: entry.disabled_maybe_reenabled,
            backup_ids: entry.backup_ids,
            update_notes: entry.update_notes,
        }
    }
}

// ---------------------------------------------------------------- 落盘枚举的对外写法

/// 认得的按各自的写法，认不出的一律 `unknown`：前端只认这一组取值，原样转出更新的版本写的取值它会抛错。
fn lenient<T: Copy>(value: &Lenient<T>, label: fn(T) -> &'static str) -> &'static str {
    match value {
        Lenient::Known(known) => label(*known),
        Lenient::Unknown(_) => UNKNOWN,
    }
}

fn established_label(established: Established) -> &'static str {
    match established {
        Established::Import => "import",
        Established::Backfill => "backfill",
    }
}

fn level_label(level: FollowLevel) -> &'static str {
    match level {
        FollowLevel::None => "none",
        FollowLevel::Prompt => "prompt",
        FollowLevel::Auto => "auto",
    }
}

fn pause_label(reason: PauseReason) -> &'static str {
    match reason {
        PauseReason::Rollback => "rollback",
        PauseReason::Downgrade => "downgrade",
        PauseReason::Delisted => "delisted",
        PauseReason::TeamChanged => "team_changed",
    }
}

fn delist_label(kind: DelistKind) -> &'static str {
    match kind {
        DelistKind::Version => "version",
        DelistKind::Project => "project",
    }
}

fn journal_label(kind: JournalKind) -> &'static str {
    match kind {
        JournalKind::Update => "update",
        JournalKind::Rollback => "rollback",
        JournalKind::Adopt => "adopt",
    }
}

fn history_label(kind: HistoryKind) -> &'static str {
    match kind {
        HistoryKind::Update => "update",
        HistoryKind::Rollback => "rollback",
        HistoryKind::Finish => "finish",
        HistoryKind::Revert => "revert",
        HistoryKind::Adopt => "adopt",
    }
}

fn provenance_label(provenance: Provenance) -> &'static str {
    match provenance {
        Provenance::Platform => "platform",
        Provenance::Bundled => "bundled",
        Provenance::Unknown => UNKNOWN,
    }
}

// ---------------------------------------------------------------- 入参

/// 不能为空的字符串入参，去掉首尾空白。
fn required<'a>(field: &str, value: &'a str) -> Result<&'a str, CommandError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(CommandError::invalid_argument(format!("{field} 不能为空")));
    }
    Ok(trimmed)
}

/// 收字符串的取值认不出：报 invalid_argument，detail 带上是哪个入参与收到的原值。
fn unknown_value(field: &str, value: &str, allowed: &str) -> CommandError {
    CommandError::invalid_argument(format!("{field} 只能是 {allowed}，收到的是 {value}"))
        .with_detail(json!({ "field": field, "value": value }))
}

fn parse_finish_mode(raw: &str) -> Result<FinishMode, CommandError> {
    match raw {
        "complete" => Ok(FinishMode::Complete),
        "revert" => Ok(FinishMode::Revert),
        other => Err(unknown_value("mode", other, "complete 或 revert")),
    }
}

fn parse_backup_clear(raw: &str) -> Result<BackupClear, CommandError> {
    match raw {
        "pack" => Ok(BackupClear::Pack),
        "player" => Ok(BackupClear::Player),
        "all" => Ok(BackupClear::All),
        other => Err(unknown_value("which", other, "pack、player 或 all")),
    }
}

/// 认得的级别都交给 core：哪些级别这一版能设、本地文件导入的实例能设什么，由 core 一处判定。
fn parse_follow_level(raw: &str) -> Result<FollowLevel, CommandError> {
    match raw {
        "none" => Ok(FollowLevel::None),
        "prompt" => Ok(FollowLevel::Prompt),
        "auto" => Ok(FollowLevel::Auto),
        other => Err(unknown_value("level", other, "none 或 prompt")),
    }
}

/// 实例的应用日志 `<实例目录>/.petalfall/sync-journal.json`。实例名不能安全拼进路径时报 invalid_argument；
/// 调用方排在登记任务之前，名字不对的任务不占任务 id。
fn journal_path(petalfall: &Petalfall, id: &str) -> Result<PathBuf, CommandError> {
    Ok(store::meta_dir(&petalfall.instance_dir(id)?).join(store::SYNC_JOURNAL_FILE))
}

// ---------------------------------------------------------------- 取消语义

/// 更新与回到上一版的取消语义。应用日志写下之前同 [`TaskHandle::run`]：取消之后的失败一律报 `cancelled`，宽限期满
/// 还没停下就放弃主体，这时实例还没动过。日志写下之后改名已经开始，半途放弃会把实例留在两版之间，所以不再看取消、
/// 等主体做完，结果原样返回：成功照常成功，失败报失败本身，日志留给 finish_modpack_update 收尾。
///
/// 日志写没写下优先看单调标记 `committed`（日志落盘后即置为真，即使收尾阶段已经删掉日志仍保持为真），
/// 未置位时再查日志文件在不在，兜住写盘完成到置位之间的极窄窗口。
async fn run_until_applied<T>(
    task: &TaskHandle<'_>,
    journal: &Path,
    committed: &AtomicBool,
    work: impl Future<Output = Result<T, CommandError>>,
) -> Result<T, CommandError> {
    let token = task.token();
    let mut work = std::pin::pin!(work);
    let outcome = match token.run_until_cancelled(work.as_mut()).await {
        Some(outcome) => outcome,
        None => {
            if apply_committed(journal, committed).await {
                return work.await;
            }
            match tokio::time::timeout(CANCEL_GRACE, work.as_mut()).await {
                Ok(outcome) => outcome,
                Err(_) => {
                    // 宽限期里可能刚写下日志：这时同样做完为止。
                    if apply_committed(journal, committed).await {
                        return work.await;
                    }
                    tracing::warn!(
                        journal = %journal.display(),
                        "取消后任务未在宽限期内停下，应用日志还没写下，已放弃"
                    );
                    return Err(CommandError::cancelled());
                }
            }
        }
    };
    if let Err(err) = &outcome {
        if token.is_cancelled() && !err.is_cancelled() && !apply_committed(journal, committed).await
        {
            tracing::info!(
                code = err.code,
                "取消后任务在写下应用日志之前失败，按取消上报"
            );
            return Err(CommandError::cancelled());
        }
    }
    outcome
}

async fn apply_committed(journal: &Path, committed: &AtomicBool) -> bool {
    committed.load(Ordering::Acquire) || journal_written(journal).await
}

/// 应用日志在不在。判断不了（权限、磁盘出错）时按已写下处理：宁可等主体做完，也不在改名途中放弃。
async fn journal_written(journal: &Path) -> bool {
    match tokio::fs::try_exists(journal).await {
        Ok(exists) => exists,
        Err(err) => {
            tracing::warn!(journal = %journal.display(), error = %err, "查不了应用日志在不在，按已写下处理");
            true
        }
    }
}

// ---------------------------------------------------------------- 只读命令

/// 整合包卡要的状态：账本怎么来的、绑定的平台与工程、当前版本、跟随级别与暂停、下架信号、发布后被改过的版本、
/// 没做完的更新、备份占用、能回到的上一版与 Mod 页要标的整合包 Mod。只读本机，不联网，不占实例。
///
/// 实例不存在报 `version_not_installed`；没有整合包记录报 `modpack_sync_not_platform`；账本、订阅、日志或备份记录
/// 读不懂报 `json_file_invalid`（detail.path）。本地文件导入的实例照常返回，平台与工程为 `null`、级别为 `none`。
#[tauri::command]
pub async fn modpack_sync_status(
    id: String,
    facade: State<'_, Facade>,
) -> Result<ModpackSyncStatusDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall.modpack_sync_status(&id).await?.into())
}

/// 版本下拉的数据：平台上状态为 listed、有主文件的版本，发布时刻新到旧。当前版本不在里面时没有一条 `current` 为真。
/// 不看跟随级别，不占实例。远程开关停用本平台时报 `pack_updates_suspended`。
/// 平台请求失败照常报错，网络层失败带 `detail.network`。
#[tauri::command]
pub async fn list_modpack_versions(
    app: AppHandle,
    id: String,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
) -> Result<Vec<ModpackVersionDto>, CommandError> {
    list_modpack_versions_with(&facade, &revocations, &app.package_info().version, &id).await
}

async fn list_modpack_versions_with(
    facade: &Facade,
    revocations: &RevocationState,
    launcher_version: &semver::Version,
    id: &str,
) -> Result<Vec<ModpackVersionDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    let binding = instance_platform_binding(&petalfall, id).await;
    let (_list, switches) =
        active_revocations_and_switches(facade, revocations, launcher_version).await;
    ensure_source_allowed(&switches, binding.as_ref().map(|(platform, _)| *platform))?;
    Ok(petalfall
        .list_modpack_versions(id)
        .await?
        .into_iter()
        .map(Into::into)
        .collect())
}

/// 更新记录，新的在前，最多 50 条；还没有记录时为空数组。
#[tauri::command]
pub async fn modpack_update_history(
    id: String,
    facade: State<'_, Facade>,
) -> Result<Vec<ModpackHistoryEntryDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall
        .modpack_update_history(&id)
        .await?
        .into_iter()
        .map(Into::into)
        .collect())
}

/// 此刻可以改用整合包版本的配置：曾在更新时保留现有内容、玩家改过、又与整合包当前版本那份不同的文件，按路径排序，
/// 写法取盘上的。只读本机，不联网，不占实例；带着没做完的更新或还没建立整合包记录时为空数组。
#[tauri::command]
pub async fn modpack_adoptable_files(
    id: String,
    facade: State<'_, Facade>,
) -> Result<Vec<String>, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall.adoptable_pack_files(&id).await?)
}

// ---------------------------------------------------------------- 计划

/// 把实例对齐到平台上的 `version_id` 会做什么：差异摘要、要确认的理由与摘要哈希（交回 update_modpack）。
/// `choices` 省略等于三组都为空。以「改动」占住实例（游戏开着也能算），登记 `task_id` 只为能 cancel_task；
/// 只在要先把整包下到暂存区时推下载进度，不推步骤。
///
/// 实例带着没做完的更新报 `modpack_sync_pending`；关了版本隔离报 `modpack_sync_isolation_off`；平台请求没有完整
/// 成功报 `modpack_sync_unverified` 或网络错误。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn plan_modpack_update(
    app: AppHandle,
    task_id: String,
    id: String,
    version_id: String,
    choices: Option<PlanChoices>,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModpackPlanDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = plan_modpack_update_with_revocations(
        &facade,
        &revocations,
        &app.package_info().version,
        &tasks,
        &locks,
        &task_id,
        &id,
        &version_id,
        choices,
        events.sink(),
    )
    .await;
    events.finish().await;
    outcome
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
async fn plan_modpack_update_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    id: &str,
    version_id: &str,
    choices: Option<PlanChoices>,
    events: &EventSink,
) -> Result<ModpackPlanDto, CommandError> {
    let revocations = RevocationState::for_test(String::new(), vec![]);
    let version = semver::Version::new(1, 0, 0);
    plan_modpack_update_with_revocations(
        facade,
        &revocations,
        &version,
        tasks,
        locks,
        task_id,
        id,
        version_id,
        choices,
        events,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn plan_modpack_update_with_revocations(
    facade: &Facade,
    revocations: &RevocationState,
    launcher_version: &semver::Version,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    id: &str,
    version_id: &str,
    choices: Option<PlanChoices>,
    events: &EventSink,
) -> Result<ModpackPlanDto, CommandError> {
    let version_id = required("versionId", version_id)?;
    let choices = choices.unwrap_or_default();
    let snapshot = facade.snapshot().await;
    snapshot.instance_dir(id)?;
    let binding = instance_platform_binding(&snapshot, id).await;
    let (revocation_list, switches) =
        active_revocations_and_switches(facade, revocations, launcher_version).await;
    ensure_apply_allowed(&switches, binding.as_ref().map(|(platform, _)| *platform))?;
    // 无论目录是否同时存在 modpack.json，只要存在签名档绑定且签名者已吊销一律拦截。
    ensure_signed_not_revoked(&snapshot, revocation_list.as_deref(), id).await?;
    if let Some((platform, project_id)) = binding.as_ref() {
        ensure_target_not_revoked(
            revocation_list.as_deref(),
            id,
            *platform,
            project_id,
            version_id,
        )?;
    }
    let _guard = locks
        .in_dir(snapshot.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    let task = tasks.register(task_id)?;
    let petalfall = snapshot.with_cancel(task.token().clone());
    let planned = task
        .run(async {
            Ok(petalfall
                .plan_modpack_update(id, version_id, &choices, Some(events))
                .await?)
        })
        .await?;
    petalfall_core::pack_gate::ensure_ledger_files_not_revoked(
        id,
        revocation_list.as_deref(),
        &planned.plan.ledger_after,
    )?;
    Ok(planned.into())
}

// ---------------------------------------------------------------- 三个长任务

/// update_modpack 的入参，字符串还没校验。
struct UpdateArgs<'a> {
    id: &'a str,
    version_id: &'a str,
    plan_digest: &'a str,
    confirmed: Vec<String>,
    choices: Option<PlanChoices>,
}

/// 长任务：把整合包实例就地更新到平台上的 `version_id`。`plan_digest` 与 `confirmed` 取自 plan_modpack_update 的
/// `digest` 与全部 `reasons[].key`，`choices` 与取计划时传的相同。开工时按此刻的平台与盘上重算计划，摘要不同或有
/// 没确认的理由报 `modpack_sync_plan_changed`（detail.digest 为新的摘要、detail.unconfirmed），不改用此刻的最新版本。
///
/// 以「安装」占住实例，连同它继承链上的基底与目标版本要装的原版、加载器版本目录。应用日志写下之前可以取消，
/// 1 秒内以 `cancelled` 返回、实例不动，暂存区留着下次续用；写下之后不看取消，做完照常返回。中途出错而日志已经
/// 写下时实例留在未完成状态，启动报 `modpack_sync_pending`，由 finish_modpack_update 收尾。
///
/// `game_dir`（前端传 `gameDir`）是入队那一刻的游戏目录，当前目录已经不是它报 `game_dir_changed`，什么都不动。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn update_modpack(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    version_id: String,
    plan_digest: String,
    confirmed: Vec<String>,
    choices: Option<PlanChoices>,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = update_modpack_with_revocations(
        &facade,
        &revocations,
        &app.package_info().version,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        UpdateArgs {
            id: &id,
            version_id: &version_id,
            plan_digest: &plan_digest,
            confirmed,
            choices,
        },
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

#[cfg(test)]
async fn update_modpack_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    args: UpdateArgs<'_>,
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let revocations = RevocationState::for_test(String::new(), vec![]);
    let version = semver::Version::new(1, 0, 0);
    update_modpack_with_revocations(
        facade,
        &revocations,
        &version,
        tasks,
        locks,
        task_id,
        game_dir,
        args,
        events,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn update_modpack_with_revocations(
    facade: &Facade,
    revocations: &RevocationState,
    launcher_version: &semver::Version,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    args: UpdateArgs<'_>,
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let id = args.id;
    let version_id = required("versionId", args.version_id)?;
    let request = UpdateRequest {
        digest: required("planDigest", args.plan_digest)?.to_owned(),
        confirmed: args.confirmed,
        choices: args.choices.unwrap_or_default(),
    };
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let journal = journal_path(&snapshot, id)?;
    let binding = instance_platform_binding(&snapshot, id).await;
    let (revocation_list, switches) =
        active_revocations_and_switches(facade, revocations, launcher_version).await;
    ensure_apply_allowed(&switches, binding.as_ref().map(|(platform, _)| *platform))?;
    // 无论目录是否同时存在 modpack.json，只要存在签名档绑定且签名者已吊销一律拦截。
    ensure_signed_not_revoked(&snapshot, revocation_list.as_deref(), id).await?;
    if let Some((platform, project_id)) = binding.as_ref() {
        ensure_target_not_revoked(
            revocation_list.as_deref(),
            id,
            *platform,
            project_id,
            version_id,
        )?;
    }
    let task = tasks.register(task_id)?;
    let committed = Arc::new(AtomicBool::new(false));
    let mut petalfall = snapshot
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone())
        .with_apply_committed(Arc::clone(&committed));
    if let Some(list) = revocation_list.clone() {
        petalfall = petalfall.with_revocations(list);
    }
    let outcome = run_until_applied(&task, &journal, &committed, async {
        // 读继承链与整合包记录之前先过游戏目录的数据格式关卡，理由同启动。
        petalfall.guard_game_dir(GuardMode::Use).await?;
        // 取目标要问平台，放在占住实例之后：实例正被改名、删除时先报 instance_busy，而不是读整合包记录的错误。
        let mut target = None;
        let _guard = locks
            .in_dir(petalfall.game_dir())
            .acquire_with_chain(id, InstanceActivity::Installing, async {
                let begun = petalfall.begin_modpack_update(id, version_id).await?;
                let mut bases = petalfall.inheritance_chain(id).await?;
                bases.extend(begun.natural_versions.iter().cloned());
                target = Some(begun);
                Ok(bases)
            })
            .await?;
        let target = target.expect("占住实例时已取到更新目标");
        Ok(petalfall
            .update_modpack(id, target, &request, task_id, Some(events))
            .await?)
    })
    .await?;
    Ok(outcome_dto(id, outcome))
}

/// rollback_modpack 的入参，字符串还没校验。
struct RollbackArgs<'a> {
    id: &'a str,
    backup_id: &'a str,
    allow_unlisted: Option<bool>,
}

/// 长任务：回到上一版，把实例还原成那次更新之前的字节（含玩家文件的备份与版本 JSON），之后跟随暂停。`backup_id`
/// 取 modpack_sync_status 的 `rollback_target.backup_id`，不是此刻能回到的那一份报 `modpack_sync_no_backup`。
/// `allow_unlisted` 为真时不向平台核对上一版还在不在（离线也能回去）；为假或省略时核对，看不见报
/// `modpack_sync_rollback_unlisted`，请求失败照实报网络错误。实例带着没做完的更新报 `modpack_sync_pending`。
///
/// 占用、取消与 `game_dir` 同 update_modpack；连同占住的基底是还原后的版本 JSON 要继承的原版与加载器。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn rollback_modpack(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    backup_id: String,
    allow_unlisted: Option<bool>,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = rollback_modpack_with_revocations(
        &facade,
        &revocations,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        RollbackArgs {
            id: &id,
            backup_id: &backup_id,
            allow_unlisted,
        },
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

#[cfg(test)]
async fn rollback_modpack_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    args: RollbackArgs<'_>,
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let revocations = RevocationState::for_test(String::new(), vec![]);
    rollback_modpack_with_revocations(
        facade,
        &revocations,
        tasks,
        locks,
        task_id,
        game_dir,
        args,
        events,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn rollback_modpack_with_revocations(
    facade: &Facade,
    revocations: &RevocationState,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    args: RollbackArgs<'_>,
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let id = args.id;
    let backup_id = required("backupId", args.backup_id)?;
    let allow_unlisted = args.allow_unlisted.unwrap_or(false);
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let journal = journal_path(&snapshot, id)?;
    // 远程开关不拦回滚；仅当要回到的目标工程、版本、签名密钥或备份文件命中吊销列表时拒绝。
    let revocation_list = revocations.current(facade).await;
    if let Some(list) = revocation_list.as_deref() {
        ensure_signed_not_revoked(&snapshot, Some(list), id).await?;
        if let Ok(status) = snapshot.modpack_sync_status(id).await {
            if let Some(target) = status.rollback_target.as_ref() {
                if target.pack_backup == backup_id {
                    let dir = snapshot.instance_dir(id)?;
                    petalfall_core::pack_gate::ensure_backup_not_revoked(
                        &dir,
                        id,
                        status.binding.as_ref(),
                        target,
                        list,
                    )
                    .await?;
                }
            }
        }
    }
    let task = tasks.register(task_id)?;
    let committed = Arc::new(AtomicBool::new(false));
    let mut petalfall = snapshot
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone())
        .with_apply_committed(Arc::clone(&committed));
    if let Some(list) = revocation_list {
        petalfall = petalfall.with_revocations(list);
    }
    let outcome = run_until_applied(&task, &journal, &committed, async {
        petalfall.guard_game_dir(GuardMode::Use).await?;
        let _guard = locks
            .in_dir(petalfall.game_dir())
            .acquire_with_chain(id, InstanceActivity::Installing, async {
                let mut bases = petalfall.rollback_bases(id, backup_id).await?;
                bases.extend(petalfall.inheritance_chain(id).await?);
                Ok(bases)
            })
            .await?;
        Ok(petalfall
            .rollback_modpack(id, backup_id, allow_unlisted, task_id, Some(events))
            .await?)
    })
    .await?;
    Ok(outcome_dto(id, outcome))
}

/// 长任务：把 `paths` 里的配置换成整合包当前版本里的内容，版本不变：玩家那份进玩家备份，记一条 `adopt` 更新记录，
/// 回到上一版时随换成当前版本的那次更新一起放回。路径取 modpack_adoptable_files 的结果，为空报 `invalid_argument`；
/// 有一个对不上可改用的文件（清单过时）或签名整合包缓存的清单已不是当前版本时报 `modpack_sync_adopt_unavailable`，
/// 什么都不动。覆盖文件要重新下载整合包本体。
///
/// 远程开关与吊销同 update_modpack（当前版本被吊销同样拒绝）；占用、取消与 `game_dir` 同 update_modpack，连同占住的
/// 基底只是实例自己的继承链。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn adopt_modpack_files(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    paths: Vec<String>,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = adopt_modpack_files_with_revocations(
        &facade,
        &revocations,
        &app.package_info().version,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        &id,
        &paths,
        events.sink(),
    )
    .await;
    events.finish().await;
    outcome
}

#[allow(clippy::too_many_arguments)]
async fn adopt_modpack_files_with_revocations(
    facade: &Facade,
    revocations: &RevocationState,
    launcher_version: &semver::Version,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    paths: &[String],
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    if paths.is_empty() {
        return Err(CommandError::invalid_argument("paths 不能为空"));
    }
    let snapshot = facade.snapshot().await;
    ensure_game_dir(&snapshot, game_dir)?;
    let journal = journal_path(&snapshot, id)?;
    let binding = instance_platform_binding(&snapshot, id).await;
    let (revocation_list, switches) =
        active_revocations_and_switches(facade, revocations, launcher_version).await;
    ensure_apply_allowed(&switches, binding.as_ref().map(|(platform, _)| *platform))?;
    ensure_signed_not_revoked(&snapshot, revocation_list.as_deref(), id).await?;
    let task = tasks.register(task_id)?;
    let committed = Arc::new(AtomicBool::new(false));
    let mut petalfall = snapshot
        .with_cancel(task.token().clone())
        .with_pause(task.pause().clone())
        .with_apply_committed(Arc::clone(&committed));
    if let Some(list) = revocation_list {
        petalfall = petalfall.with_revocations(list);
    }
    let outcome = run_until_applied(&task, &journal, &committed, async {
        petalfall.guard_game_dir(GuardMode::Use).await?;
        let _guard = locks
            .in_dir(petalfall.game_dir())
            .acquire_with_chain(id, InstanceActivity::Installing, async {
                Ok(petalfall.inheritance_chain(id).await?)
            })
            .await?;
        Ok(petalfall
            .adopt_pack_files(id, paths, task_id, Some(events))
            .await?)
    })
    .await?;
    Ok(outcome_dto(id, outcome))
}

/// 长任务：处理上次没做完的更新或回滚。`mode` 为 `complete` 时逐步核对后做完，为 `revert` 时逐步移回中断前的版本，
/// 认不出报 `invalid_argument`（detail.field 为 `mode`）。两次核对都对不上的文件不碰、移出整合包记录，列在结果的
/// `unlinked` 里。没有没做完的更新报 `modpack_sync_nothing_pending`。
///
/// 日志从一开始就在，全程不看取消：半途放弃只会留下另一个半截状态。占用与 `game_dir` 同 update_modpack，连同占住的
/// 基底是日志前后两份整合包记录各自的原版与加载器版本目录。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn finish_modpack_update(
    app: AppHandle,
    task_id: String,
    game_dir: String,
    id: String,
    mode: String,
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
    tasks: State<'_, TaskRegistry>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let events = CoreEventForwarder::to_app(&app, Some(task_id.clone()));
    let outcome = finish_modpack_update_with_revocations(
        &facade,
        &revocations,
        &app.package_info().version,
        &tasks,
        &locks,
        &task_id,
        &game_dir,
        &id,
        &mode,
        events.sink(),
    )
    .await;
    events.finish().await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
async fn finish_modpack_update_with(
    facade: &Facade,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    mode: &str,
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let revocations = RevocationState::for_test(String::new(), vec![]);
    let version = semver::Version::new(1, 0, 0);
    finish_modpack_update_with_revocations(
        facade,
        &revocations,
        &version,
        tasks,
        locks,
        task_id,
        game_dir,
        id,
        mode,
        events,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn finish_modpack_update_with_revocations(
    facade: &Facade,
    revocations: &RevocationState,
    launcher_version: &semver::Version,
    tasks: &TaskRegistry,
    locks: &InstanceLocks,
    task_id: &str,
    game_dir: &str,
    id: &str,
    mode: &str,
    events: &EventSink,
) -> Result<ModpackSyncOutcomeDto, CommandError> {
    let mode = parse_finish_mode(mode)?;
    let mut petalfall = facade.snapshot().await;
    ensure_game_dir(&petalfall, game_dir)?;
    let dir = petalfall.instance_dir(id)?;
    // 远程开关生效时，中断续做只允许「移回」（Revert），拒绝继续做完（Complete）；目标或文件被吊销同样拒绝 Complete。
    if mode == FinishMode::Complete {
        let binding = instance_platform_binding(&petalfall, id).await;
        let (revocation_list, switches) =
            active_revocations_and_switches(facade, revocations, launcher_version).await;
        ensure_apply_allowed(&switches, binding.as_ref().map(|(platform, _)| *platform))?;
        if let Some(list) = revocation_list {
            ensure_signed_not_revoked(&petalfall, Some(list.as_ref()), id).await?;
            let binding_ref =
                binding.map(
                    |(platform, project_id)| petalfall_core::pack_sync::model::Binding {
                        platform,
                        project_id,
                    },
                );
            if let Ok(Some(journal)) = store::load_journal(&dir).await {
                petalfall_core::pack_gate::ensure_journal_not_revoked(
                    &dir,
                    id,
                    binding_ref.as_ref(),
                    &journal,
                    &list,
                )
                .await?;
            }
            petalfall = petalfall.with_revocations(list);
        }
    }
    // 登记只为任务 id 不重复、cancel_task 认得它；取消令牌不挂到快照上，也不走 TaskHandle::run。
    let _task = tasks.register(task_id)?;
    petalfall.guard_game_dir(GuardMode::Use).await?;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire_with_chain(id, InstanceActivity::Installing, async {
            let mut bases = petalfall.pending_bases(id).await?;
            bases.extend(petalfall.inheritance_chain(id).await?);
            Ok(bases)
        })
        .await?;
    let outcome = petalfall
        .finish_modpack_update(id, mode, Some(events))
        .await?;
    Ok(outcome_dto(id, outcome))
}

// ---------------------------------------------------------------- 备份与跟随级别

/// 清掉整合包更新留下的备份：`which` 为 `pack`（整合包旧文件）、`player`（玩家改过、被换回的文件）或 `all`，认不出报
/// `invalid_argument`（detail.field 为 `which`）。返回清完之后的占用。以「改动」占住实例；带着没做完的更新报
/// `modpack_sync_pending`：那次更新换下来的文件就在备份区里，清掉就移不回去了。
#[tauri::command]
pub async fn clear_modpack_backups(
    id: String,
    which: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<ModpackBackupUsageDto, CommandError> {
    clear_modpack_backups_with(&facade, &locks, &id, &which).await
}

async fn clear_modpack_backups_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    which: &str,
) -> Result<ModpackBackupUsageDto, CommandError> {
    let which = parse_backup_clear(which)?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    Ok(petalfall.clear_modpack_backups(id, which).await?.into())
}

/// 设整合包的跟随级别：这一版只收 `none` 与 `prompt`，本地文件导入的实例只收 `none`，其余报 `invalid_argument`
/// （detail.field 为 `level`）。设为 `prompt` 时同时解除暂停。没有整合包记录报 `modpack_sync_not_platform`。以「改动」占住实例。
#[tauri::command]
pub async fn set_modpack_follow_level(
    id: String,
    level: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<(), CommandError> {
    set_modpack_follow_level_with(&facade, &locks, &id, &level).await
}

async fn set_modpack_follow_level_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
    level: &str,
) -> Result<(), CommandError> {
    let level = parse_follow_level(level)?;
    let petalfall = facade.snapshot().await;
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    Ok(petalfall.set_modpack_follow_level(id, level).await?)
}

/// 从本地 `.mrpack` 导入、还不知道平台来源的整合包实例补认一次来源，整合包卡打开时调：按账本记的包 sha512 问 Modrinth，
/// 认出来就把 `modpack.json` 与归属账本改写成与从平台装来的一样；平台答复没有时记下，以后不再问。这次认出并写下了来源时返回
/// 真，前端据此重读实例列表。不用问的（来源已知、答复过没有、不是 `.mrpack`、没有账本或账本没记 sha512）不联网；没问成（断网、
/// 平台出错或超时）只记日志、不写，下次打开再问。问平台时不占实例，写之前以「改动」占住。实例不存在报 `version_not_installed`。
#[tauri::command]
pub async fn identify_modpack_origin(
    id: String,
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
) -> Result<bool, CommandError> {
    identify_modpack_origin_with(&facade, &locks, &id).await
}

async fn identify_modpack_origin_with(
    facade: &Facade,
    locks: &InstanceLocks,
    id: &str,
) -> Result<bool, CommandError> {
    let petalfall = facade.snapshot().await;
    let OriginLookup::Answered(answer) = petalfall.look_up_modpack_origin(id).await? else {
        return Ok(false);
    };
    let _guard = locks
        .in_dir(petalfall.game_dir())
        .acquire(id, InstanceActivity::Modifying)?;
    Ok(petalfall.record_modpack_origin(id, &answer).await?)
}

/// 测试用：在实例目录里放一份没做完的更新留下的应用日志（自带格式快照里的第一份）。
#[cfg(test)]
pub(crate) fn write_pending_journal(version_dir: &Path) {
    let samples: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../crates/petalfall-core/testdata/data-format/current/sync-journal.json"
    ))
    .unwrap();
    let meta = store::meta_dir(version_dir);
    std::fs::create_dir_all(&meta).unwrap();
    std::fs::write(
        meta.join(store::SYNC_JOURNAL_FILE),
        serde_json::to_vec_pretty(&samples[0]).unwrap(),
    )
    .unwrap();
}

#[cfg(test)]
mod tests {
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

        let update =
            |id: &'static str, version_id: &'static str, digest: &'static str| UpdateArgs {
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
            let err = finish_modpack_update_with(
                &facade, &registry, &locks, "f", &game_dir, id, mode, &sink,
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{err:?}");
        }
        for (id, version_id) in [("樱花", ""), ("..", "Ver67890")] {
            let err = plan_modpack_update_with(
                &facade, &registry, &locks, "p", id, version_id, None, &sink,
            )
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
        let (outcome, ()) =
            tokio::join!(run_until_applied(&task, &journal, &committed, work), cancel);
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
        let (outcome, ()) =
            tokio::join!(run_until_applied(&task, &journal, &committed, work), cancel);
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
        let (outcome, ()) =
            tokio::join!(run_until_applied(&task, &journal, &committed, work), cancel);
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
        let (outcome, ()) =
            tokio::join!(run_until_applied(&task, &journal, &committed, work), cancel);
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
        let (outcome, ()) =
            tokio::join!(run_until_applied(&task, &journal, &committed, work), cancel);
        assert_eq!(outcome.unwrap_err().code, code::IO);
    }

    /// 走 core 就地更新引擎的用例：实例要是从 Modrinth 导入的样子。
    mod with_engine {
        use super::*;
        use crate::commands::instances::rename_instance_with;
        use crate::commands::mods::set_mod_enabled_with;
        use petalfall_core::pack_sync::store::{
            BackupClass, BackupOrigin, BackupRecord, SyncState, SYNC_BACKUP_FORMAT,
            SYNC_STATE_FORMAT,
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
            let instance =
                pack_instance(Path::new(&game_dir), "樱花", &modpack("Ver12345", "1.2.0"));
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
            let pending =
                pack_instance(Path::new(&game_dir), "樱花", &modpack("Ver12345", "1.2.0"));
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
            let instance =
                pack_instance(Path::new(&game_dir), "樱花", &modpack("Ver67890", "1.3.0"));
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
            let instance =
                pack_instance(Path::new(&game_dir), "樱花", &modpack("Ver67890", "1.3.0"));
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
            let instance =
                pack_instance(Path::new(&game_dir), "樱花", &modpack("Ver67890", "1.3.0"));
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
}
